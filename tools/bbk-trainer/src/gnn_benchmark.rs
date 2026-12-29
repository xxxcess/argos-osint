//! Train a BBK action readout on a seeded, frozen message-passing encoder.
//! The offline experiment consumes the same unit observations as the planner.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use anyhow::ensure;
use anyhow::Context as _;
use anyhow::Result;
use fleetworks_contracts::bbk::telemetry::Basis;
use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::GameMode;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::UnitKind;

use crate::bbk::observed_policy::PrimitiveCandidate;
use crate::bbk::perspective::UnitObservation;
use crate::graph_policy::Action;
use crate::graph_policy::ActionHead;
use crate::graph_policy::Edge;
use crate::graph_policy::Embedding;
use crate::graph_policy::Encoder;
use crate::graph_policy::MessageLayer;
use crate::graph_policy::ObservedGraph;
use crate::graph_policy::Relation;
use crate::graph_policy::ACTION_FEATURES;
use crate::graph_policy::MAX_ACTIONS;
use crate::graph_policy::NODE_FEATURES;
use crate::graph_policy::WIDTH;
use crate::matches::Random;

type NodeFeatures = [f32; NODE_FEATURES];

const ACTOR: usize = 0;
const UNIT: usize = 0;
const TILE: usize = 1;
const CONTACT: usize = 2;
const OBJECTIVE: usize = 3;
const CANDIDATE: usize = 4;

pub(crate) struct Policy {
    encoder: Encoder,
    head: ActionHead,
    updates: u64,
}

impl Policy {
    pub(crate) fn new(seed: u64) -> Self {
        let mut random = Random(seed);
        let input_scale = (6.0 / NODE_FEATURES as f32).sqrt();
        let layer_scale = (3.0 / WIDTH as f32).sqrt();
        let input =
            std::array::from_fn(|_| std::array::from_fn(|_| uniform(&mut random) * input_scale));
        let layers = std::array::from_fn(|_| MessageLayer {
            own: std::array::from_fn(|_| {
                std::array::from_fn(|_| uniform(&mut random) * layer_scale)
            }),
            incoming: std::array::from_fn(|_| {
                std::array::from_fn(|_| uniform(&mut random) * layer_scale)
            }),
            relation_scale: std::array::from_fn(|_| {
                std::array::from_fn(|_| 1.0 + uniform(&mut random) * 0.35)
            }),
            bias: [0.025; WIDTH],
        });
        Self {
            encoder: Encoder { input, layers },
            head: ActionHead {
                actor: [0.0; WIDTH],
                target: [0.0; WIDTH],
                interaction: [0.0; WIDTH],
                action: [0.0; ACTION_FEATURES],
                bias: 0.0,
            },
            updates: 0,
        }
    }

    pub(crate) fn learn(
        &mut self,
        observation: &UnitObservation,
        candidates: &[PrimitiveCandidate],
        teacher: usize,
    ) -> Result<()> {
        ensure!(
            teacher < candidates.len(),
            "teacher selected an unknown action"
        );
        if candidates.len() == 1 {
            return Ok(());
        }

        let graph = DecisionGraph::build(observation, candidates)?;
        let encoded = self.encoder.encode(&graph.observed())?;
        let logits = self.logits(&encoded, &graph.actions)?;
        let peak = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let normalizer: f32 = logits.iter().map(|logit| (logit - peak).exp()).sum();
        let rate = 0.12 / (1.0 + self.updates as f32 / 2048.0).sqrt();
        let actor = &encoded[ACTOR];

        // The actor-only score and bias are shared by every action. Softmax
        // cancels both, so only action-dependent weights receive updates.
        for (index, (action, logit)) in graph.actions.iter().zip(logits).enumerate() {
            let probability = (logit - peak).exp() / normalizer;
            let label = if index == teacher { 1.0 } else { 0.0 };
            let step = rate * (label - probability);
            let target = &encoded[action.target.expect("each action has a graph node")];
            for i in 0..WIDTH {
                self.head.target[i] += step * target[i];
                self.head.interaction[i] += step * actor[i] * target[i];
            }
            for (weight, feature) in self.head.action.iter_mut().zip(action.features) {
                *weight += step * feature;
            }
        }
        self.updates += 1;
        Ok(())
    }

    pub(crate) fn choose(
        &self,
        observation: &UnitObservation,
        candidates: &[PrimitiveCandidate],
    ) -> Result<usize> {
        ensure!(!candidates.is_empty(), "the graph policy has no actions");
        if candidates.len() == 1 {
            return Ok(0);
        }

        let graph = DecisionGraph::build(observation, candidates)?;
        let encoded = self.encoder.encode(&graph.observed())?;
        let logits = self.logits(&encoded, &graph.actions)?;
        let selected = (0..logits.len())
            .max_by(|&left, &right| {
                logits[left].total_cmp(&logits[right]).then_with(|| {
                    candidates[right]
                        .command
                        .canonical()
                        .cmp(&candidates[left].command.canonical())
                })
            })
            .context("the graph policy has no scored actions")?;
        crate::telemetry::report(crate::telemetry::comparison(
            crate::bbk::decision::mode(observation.board.mode),
            candidates,
            selected,
            Basis::Neural,
            |i| Some(f64::from(logits[i])),
        ));
        Ok(selected)
    }

    fn logits(&self, encoded: &[Embedding], actions: &[Action]) -> Result<Vec<f32>> {
        self.head
            .logits(encoded, ACTOR, actions)?
            .into_iter()
            .map(|score| score.context("a legal action was masked"))
            .collect()
    }
}

fn uniform(random: &mut Random) -> f32 {
    (random.next() >> 40) as f32 / 8_388_608.0 - 1.0
}

struct DecisionGraph {
    nodes: Vec<NodeFeatures>,
    edges: Vec<Edge>,
    actions: Vec<Action>,
}

impl DecisionGraph {
    fn build(observation: &UnitObservation, candidates: &[PrimitiveCandidate]) -> Result<Self> {
        ensure!(candidates.len() <= MAX_ACTIONS, "too many legal actions");
        let rules = Ruleset::for_version(observation.ruleset).context("unknown BBK ruleset")?;
        let actor = &observation.unit;
        let board = &observation.board;
        let targets: Vec<_> = candidates
            .iter()
            .map(|candidate| target_cell(observation, &candidate.command))
            .collect::<Result<_>>()?;

        let mut cells = BTreeSet::from([actor.cell]);
        cells.extend(actor.cell.neighbors(rules.board_size));
        cells.extend(board.control_zone.iter().copied());
        cells.extend(board.structures.iter().flatten().copied());
        cells.extend(observation.units.iter().map(|unit| unit.cell));
        cells.extend(board.last_seen.iter().map(|contact| contact.cell));
        cells.extend(observation.bombs.iter().map(|bomb| bomb.cell));
        cells.extend(board.last_seen_bombs.iter().map(|bomb| bomb.cell));
        for target in targets.iter().copied() {
            cells.insert(target);
            cells.extend(target.neighbors(rules.board_size));
        }

        let side = actor.team.index();
        let opposing_side = actor.team.other().index();
        let mut objective = spatial_node(OBJECTIVE, actor.cell, actor.cell);
        objective[7] = flag(board.mode == GameMode::Control);
        objective[8] =
            (f32::from(board.scores[side]) - f32::from(board.scores[opposing_side])) / 12.0;
        objective[9] = f32::from(board.hour) / 24.0;
        objective[10] = f32::from(board.sight_radius) / 8.0;
        objective[11] = (board.completed_turns as f32 / 60.0).min(1.0);
        objective[12] = flag(board.control_zone.contains(&actor.cell));

        let mut graph = Self {
            nodes: vec![unit_node(actor, actor.cell, true), objective],
            edges: Vec::new(),
            actions: Vec::with_capacity(candidates.len()),
        };
        graph.connect(ACTOR, 1, Relation::Supports);
        let visible: BTreeSet<_> = board.visible_cells.iter().copied().collect();
        let known: BTreeSet<_> = board.known_cells.iter().copied().collect();
        let tiles: BTreeMap<_, _> = cells
            .into_iter()
            .map(|cell| {
                let mut node = spatial_node(TILE, cell, actor.cell);
                node[7] = flag(visible.contains(&cell));
                node[8] = flag(known.contains(&cell));
                node[9] = flag(board.is_structure(cell));
                node[10] = flag(board.control_zone.contains(&cell));
                node[11] = distance_to_zone(observation, cell) / 26.0;
                node[12] = nearest_opponent(observation, cell).map_or(1.0, |d| f32::from(d) / 26.0);
                node[13] = flag(observation.bombs.iter().any(|bomb| bomb.cell == cell));
                node[14] = flag(board.last_seen_bombs.iter().any(|bomb| bomb.cell == cell));
                node[15] = flag(cell == actor.cell);
                (cell, graph.push(node))
            })
            .collect();

        for (&cell, &index) in &tiles {
            for neighbor in cell.neighbors(rules.board_size) {
                if let Some(&adjacent) = tiles.get(&neighbor) {
                    graph.link(index, adjacent, Relation::Adjacent);
                }
            }
        }
        graph.connect(tiles[&actor.cell], ACTOR, Relation::Contains);
        for cell in &board.control_zone {
            graph.connect(tiles[cell], 1, Relation::Contains);
        }

        let mut unit_nodes = BTreeMap::new();
        for unit in &observation.units {
            if unit.alive && unit.id != actor.id {
                let index = graph.push(unit_node(unit, actor.cell, unit.team == actor.team));
                unit_nodes.insert(unit.id.as_str(), index);
                graph.connect(tiles[&unit.cell], index, Relation::Contains);
                graph.link(index, ACTOR, Relation::Recorded);
            }
        }
        for contact in &board.last_seen {
            let mut node = spatial_node(CONTACT, contact.cell, actor.cell);
            node[7] = if contact.team == actor.team {
                1.0
            } else {
                -1.0
            };
            node[8..11].copy_from_slice(&kind_features(contact.kind));
            node[15] = (board.completed_turns.saturating_sub(contact.turn) as f32 / 12.0).min(1.0);
            let index = graph.push(node);
            graph.connect(tiles[&contact.cell], index, Relation::LastSeen);
            graph.link(index, ACTOR, Relation::LastSeen);
        }

        for (candidate, cell) in candidates.iter().zip(targets) {
            let kind = candidate.command.kind();
            let mut features = [0.0; ACTION_FEATURES];
            features[action_index(kind)] = 1.0;
            let cost = match candidate.command {
                Command::Move { .. } if actor.free_steps > 0 => 0,
                _ => rules.action_cost(kind).unwrap_or_default(),
            };
            features[7] = f32::from(cost) / f32::from(rules.turn_ap.max(1));

            let mut node = spatial_node(CANDIDATE, cell, actor.cell);
            node[7..15].copy_from_slice(&features);
            node[15] = (distance_to_zone(observation, actor.cell)
                - distance_to_zone(observation, cell))
                / 4.0;
            let index = graph.push(node);
            graph.link(ACTOR, index, Relation::Candidate);
            graph.link(tiles[&cell], index, Relation::Supports);
            if let Command::Attack { target } = &candidate.command {
                let target = unit_nodes
                    .get(target.as_str())
                    .context("the attack target is absent from the observation")?;
                graph.link(*target, index, Relation::Recorded);
            }
            graph.actions.push(Action {
                target: Some(index),
                features,
                eligible: true,
            });
        }
        Ok(graph)
    }

    fn observed(&self) -> ObservedGraph<'_> {
        ObservedGraph {
            nodes: &self.nodes,
            edges: &self.edges,
        }
    }

    fn push(&mut self, features: NodeFeatures) -> usize {
        let index = self.nodes.len();
        self.nodes.push(features);
        index
    }

    fn link(&mut self, source: usize, target: usize, relation: Relation) {
        self.edges.push(Edge {
            source,
            target,
            relation,
        });
    }

    fn connect(&mut self, left: usize, right: usize, relation: Relation) {
        self.link(left, right, relation);
        self.link(right, left, relation);
    }
}

fn spatial_node(kind: usize, cell: Cell, origin: Cell) -> NodeFeatures {
    let mut features = [0.0; NODE_FEATURES];
    features[kind] = 1.0;
    features[5] = (f32::from(cell.x) - f32::from(origin.x)) / 13.0;
    features[6] = (f32::from(cell.y) - f32::from(origin.y)) / 13.0;
    features
}

fn unit_node(unit: &fleetworks_contracts::bbk::UnitView, origin: Cell, ally: bool) -> NodeFeatures {
    let mut features = spatial_node(UNIT, unit.cell, origin);
    features[7] = if ally { 1.0 } else { -1.0 };
    features[8..11].copy_from_slice(&kind_features(unit.kind));
    features[11] = f32::from(unit.health) / 10.0;
    features[12] = f32::from(unit.shield) / 5.0;
    features[13] = f32::from(unit.ap) / 5.0;
    features[14] = flag(unit.field.as_ref().is_some_and(|field| field.active));
    features[15] = if let Some(field) = &unit.field {
        field.ghosts.iter().filter(|ghost| ghost.ready).count() as f32 / 4.0
    } else {
        f32::from(unit.free_steps) / 2.0
    };
    features
}

fn kind_features(kind: UnitKind) -> [f32; 3] {
    match kind {
        UnitKind::Knight => [1.0, 0.0, 0.0],
        UnitKind::Bomber => [0.0, 1.0, 0.0],
        UnitKind::Banner => [0.0, 0.0, 1.0],
    }
}

fn flag(value: bool) -> f32 {
    if value {
        1.0
    } else {
        0.0
    }
}

fn distance_to_zone(observation: &UnitObservation, cell: Cell) -> f32 {
    observation
        .board
        .control_zone
        .iter()
        .map(|&zone| cell.distance(zone))
        .min()
        .map_or(0.0, f32::from)
}

fn nearest_opponent(observation: &UnitObservation, cell: Cell) -> Option<u8> {
    observation
        .units
        .iter()
        .filter(|unit| unit.alive && unit.team != observation.unit.team)
        .map(|unit| unit.cell.distance(cell))
        .min()
}

fn target_cell(observation: &UnitObservation, command: &Command) -> Result<Cell> {
    match command {
        Command::Move { to }
        | Command::PlantBomb { cell: to }
        | Command::ThrowBomb { cell: to } => Ok(*to),
        Command::Attack { target } => observation
            .units
            .iter()
            .find(|unit| unit.alive && unit.id == *target)
            .map(|unit| unit.cell)
            .context("the attack target is absent from the observation"),
        Command::FieldOn | Command::FieldOff | Command::EndTurn => Ok(observation.unit.cell),
    }
}

fn action_index(kind: fleetworks_contracts::bbk::ActionKind) -> usize {
    use fleetworks_contracts::bbk::ActionKind;

    match kind {
        ActionKind::Move => 0,
        ActionKind::Attack => 1,
        ActionKind::PlantBomb => 2,
        ActionKind::ThrowBomb => 3,
        ActionKind::FieldOn => 4,
        ActionKind::FieldOff => 5,
        ActionKind::EndTurn => 6,
    }
}
