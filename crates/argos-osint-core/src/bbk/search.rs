//! Bounded Information Set Monte Carlo Tree Search for the offline policy teacher.
//! Each rollout starts from a fresh hypothetical world. Nodes share statistics
//! only when the unit about to act receives the same permitted observation.

use std::collections::HashMap;

use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::Outcome;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::UnitKind;

use super::autopilot::Candidate;
use super::autopilot::MAX_CANDIDATES;
use super::perspective;
use super::planner;
use super::rules::Actor;
use super::rules::Bomb;
use super::rules::GameState;
use super::rules::Rng;

/// Teacher budget for one board decision. The horizon counts unit turns.
#[derive(Clone, Copy, Debug)]
pub struct SearchConfig {
    pub rollouts: u16,
    pub max_turns: u8,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            rollouts: 32,
            max_turns: 3,
        }
    }
}

const MAX_ROLLOUTS: u16 = 256;
const MAX_TURNS: u8 = 12;
const TREE_MOVES: usize = 3;
const EXPLORATION: f32 = 0.7;

#[derive(Clone, Copy, Debug, Default)]
struct Visits {
    count: u16,
    total: f32,
}

impl Visits {
    fn mean(self) -> f32 {
        self.total / f32::from(self.count.max(1))
    }

    fn update(&mut self, outcome: f32) {
        self.count += 1;
        self.total += outcome;
    }
}

struct Node {
    commands: Vec<Command>,
    visits: Vec<Visits>,
}

impl Node {
    fn new(belief: &GameState, rules: &Ruleset) -> Self {
        let commands = replies(belief, rules);
        let visits = vec![Visits::default(); commands.len()];
        Self { commands, visits }
    }
}

/// Estimate each route's value on the same ranking scale. The caller supplies a
/// training seed independent of the authoritative match's random checkpoint.
#[must_use]
pub fn score_candidates(
    state: &GameState,
    candidates: &[Candidate],
    seed: u64,
    config: SearchConfig,
) -> Vec<f32> {
    let Some(unit) = state.active() else {
        return Vec::new();
    };
    let Some(rules) = Ruleset::for_version(state.ruleset) else {
        return Vec::new();
    };
    if !(1..=MAX_CANDIDATES).contains(&candidates.len()) {
        return Vec::new();
    }
    let team = unit.team;
    let belief = perspective::belief_state(state, team);
    let horizon = state
        .turn
        .saturating_add(u32::from(config.max_turns.clamp(1, MAX_TURNS)));
    let budget = usize::from(config.rollouts.clamp(1, MAX_ROLLOUTS)).max(candidates.len());
    let mut sampler = Rng::new(seed);
    let mut roots = vec![Visits::default(); candidates.len()];
    let mut tree = HashMap::<String, Node>::new();
    for _ in 0..budget {
        let index = choose(&roots, 1.0);
        let mut world = sample_world(&belief, rules, team, &mut sampler);
        play_root(&mut world, rules, &candidates[index]);
        let mut path = Vec::new();
        let value = rollout(&mut world, rules, team, horizon, &mut tree, &mut path);
        roots[index].update(value);
        for (key, action) in path {
            if let Some(node) = tree.get_mut(&key) {
                node.visits[action].update(value);
            }
        }
    }
    roots.into_iter().map(Visits::mean).collect()
}

fn choose(visits: &[Visits], sign: f32) -> usize {
    if let Some(index) = visits.iter().position(|entry| entry.count == 0) {
        return index;
    }
    let log_total = visits
        .iter()
        .map(|entry| f32::from(entry.count))
        .sum::<f32>()
        .ln();
    let priority = |entry: Visits| {
        sign * entry.mean() + EXPLORATION * (log_total / f32::from(entry.count)).sqrt()
    };
    let mut best = 0;
    for index in 1..visits.len() {
        if priority(visits[index]) > priority(visits[best]) {
            best = index;
        }
    }
    best
}

fn sample_world(belief: &GameState, rules: &Ruleset, team: Team, sampler: &mut Rng) -> GameState {
    let mut world = belief.clone();
    world.rng = Rng::new(sampler.next_u64());
    let enemy = team.other();
    let order = &belief.order[enemy.index()];
    if order.is_empty() {
        return world;
    }
    // Approximate the order of preceding opposing turns from the public cursor.
    // A bomb can only be planted by a Bomber with enough AP, and may still be
    // present for its last fuse turn. Include empty hypotheses as well as bombs.
    let ages = (1..=u32::from(rules.bomb_fuse_turns)).step_by(2);
    for (slot, age) in ages.enumerate() {
        let Some(planted_turn) = belief.turn.checked_sub(age).filter(|turn| *turn != 0) else {
            continue;
        };
        let ap = if planted_turn == 1 {
            rules.first_turn_ap
        } else {
            rules.turn_ap
        };
        if ap < rules.bomber_plant_cost || !sampler.next_u64().is_multiple_of(4) {
            continue;
        }
        let last = belief.cursor[enemy.index()] + order.len() - 1;
        let index = (last - slot % order.len()) % order.len();
        let Some(unit) = belief
            .unit(&order[index])
            .filter(|unit| unit.kind == UnitKind::Bomber)
        else {
            continue;
        };
        // Its position could have changed within the planting turn; before a fuse
        // expires a Bomber can act at most once more in the pinned rulesets.
        let plausible_range = rules.bomber_range
            + ap.saturating_sub(rules.bomber_plant_cost) / rules.move_cost.max(1)
            + if age > 2 && order.len() == 1 {
                rules.turn_ap / rules.move_cost.max(1)
            } else {
                0
            };
        let mut selected = None;
        let mut available = 0_u64;
        for x in 0..rules.board_size {
            for y in 0..rules.board_size {
                let cell = Cell::new(x, y);
                if cell == unit.cell || cell.distance(unit.cell) > plausible_range {
                    continue;
                }
                available += 1;
                if sampler.next_u64().is_multiple_of(available) {
                    selected = Some(cell);
                }
            }
        }
        if let Some(cell) = selected {
            world.bombs.push(Bomb {
                id: format!("hypothesis-{slot}"),
                team: enemy,
                planter: unit.id.clone(),
                cell,
                planted_turn,
                fuse_ends_turn: planted_turn + u32::from(rules.bomb_fuse_turns),
            });
        }
    }
    world
}

fn play_root(world: &mut GameState, rules: &Ruleset, candidate: &Candidate) {
    let turn = world.turn;
    for command in &candidate.plan.commands {
        let Some(step) = apply(world, rules, command) else {
            break;
        };
        *world = step.state;
        if step.interrupted || world.turn != turn {
            break;
        }
    }
}

fn rollout(
    world: &mut GameState,
    rules: &Ruleset,
    team: Team,
    horizon: u32,
    tree: &mut HashMap<String, Node>,
    path: &mut Vec<(String, usize)>,
) -> f32 {
    let mut expanded = false;
    let mut turn = world.turn;
    let mut actions = 0;
    while world.outcome.is_none() && world.turn < horizon {
        let Some(unit) = world.active() else {
            break;
        };
        if turn != world.turn {
            turn = world.turn;
            actions = 0;
        }
        let active_team = unit.team;
        let belief = perspective::belief_state(world, active_team);
        let command = if actions >= usize::from(rules.planner.max_steps) {
            Command::EndTurn
        } else if expanded {
            rollout_action(&belief, rules)
        } else {
            let key = observation(&belief);
            let node = tree
                .entry(key.clone())
                .or_insert_with(|| Node::new(&belief, rules));
            let sign = if team == active_team { 1.0 } else { -1.0 };
            let index = choose(&node.visits, sign);
            path.push((key, index));
            expanded = node.visits[index].count == 0;
            node.commands[index].clone()
        };
        let step = apply(world, rules, &command).or_else(|| apply(world, rules, &Command::EndTurn));
        let Some(step) = step else {
            break;
        };
        *world = step.state;
        actions += 1;
    }
    match world.outcome {
        Some(Outcome::Winner { team: winner }) if winner == team => 1.0,
        Some(Outcome::Winner { .. }) => -1.0,
        Some(Outcome::Draw) => 0.0,
        None => (planner::evaluate(world, team, rules, 0) as f32 / 8_000.0).clamp(-0.85, 0.85),
    }
}

fn apply(world: &GameState, rules: &Ruleset, command: &Command) -> Option<super::rules::Step> {
    let actor = Actor {
        unit: &world.active()?.id,
        expected_revision: world.revision,
        controller_epoch: world.controller_epoch,
        source: DecisionSource::Autopilot,
    };
    world.apply(rules, &actor, command).ok()
}

fn observation(belief: &GameState) -> String {
    // Revision, event IDs, private bomb numbering and RNG do not affect legal moves
    // and must not fragment information sets across determinizations.
    let bombs: Vec<_> = belief
        .bombs
        .iter()
        .map(|bomb| (bomb.team, bomb.cell, bomb.fuse_ends_turn))
        .collect();
    serde_json::to_string(&(
        belief.turn,
        &belief.active_unit,
        &belief.cursor,
        &belief.units,
        bombs,
        belief.field_shrink,
        belief.last_damage_turn,
    ))
    .expect("BBK observation is serializable")
}

fn replies(belief: &GameState, rules: &Ruleset) -> Vec<Command> {
    let mut scored = scored_actions(belief, rules);
    // Stable ties keep the engine's canonical option order from candidate_commands.
    scored.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    let mut commands: Vec<_> = scored
        .into_iter()
        .filter_map(|(command, _)| (!matches!(command, Command::EndTurn)).then_some(command))
        .take(TREE_MOVES)
        .collect();
    commands.push(Command::EndTurn);
    commands
}

fn rollout_action(belief: &GameState, rules: &Ruleset) -> Command {
    scored_actions(belief, rules)
        .into_iter()
        .max_by_key(|(_, score)| *score)
        .map_or(Command::EndTurn, |(command, _)| command)
}

fn scored_actions(belief: &GameState, rules: &Ruleset) -> Vec<(Command, i64)> {
    let Some(unit) = belief.active() else {
        return Vec::new();
    };
    let actor = Actor {
        unit: &unit.id,
        expected_revision: belief.revision,
        controller_epoch: belief.controller_epoch,
        source: DecisionSource::Autopilot,
    };
    let mut choices = planner::candidate_commands(belief, rules, true);
    choices.push(Command::EndTurn);
    choices
        .into_iter()
        .filter_map(|command| {
            let step = belief.simulate(rules, &actor, &command).ok()?;
            let score = planner::evaluate(&step.state, unit.team, rules, step.expected_frights);
            Some((command, score))
        })
        .collect()
}
