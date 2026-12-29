//! Offline target-search research using BBK V4 movement and the production neural ABI.
//!
//! Hidden treats are independent of the game's published Discovery coverage score.
//! The opponent is idle; a search decision has one unit-local observation and a
//! legal adjacent move (or End Turn when no move exists). Only inspected cells
//! and targets discovered so far enter the search observation.

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;

use anyhow::ensure;
use anyhow::Context as _;
use anyhow::Result;
use clap::Args;
use fleetworks_contracts::bbk::telemetry::{Basis, Decision, Mode};
use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::GameMode;
use fleetworks_contracts::bbk::RosterEntry;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::SimulationConfig;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::UnitKind;
use fleetworks_contracts::bbk::RULESET_V4;
use serde::Serialize;

use crate::bbk::observed_policy;
use crate::bbk::observed_policy::PrimitiveCandidate;
use crate::bbk::perspective;
use crate::bbk::perspective::UnitObservation;
use crate::bbk::Actor;
use crate::bbk::GameState;
use crate::neural_benchmark;
use crate::neural_benchmark::InferenceStats;
use crate::neural_benchmark::Variant;
use crate::neural_benchmark::Worker;
use crate::neural_benchmark::WorkerMode;

const SIZE: u8 = RULESET_V4.board_size;
const SENSOR_RADIUS: u8 = 2;
const TARGET_COUNT: usize = 12;
const TRAIN_DOMAIN: u64 = 0x8f38_729b_45a1_7c21;
const HELD_OUT_DOMAIN: u64 = 0xe85a_2c16_78d3_1fb9;
const MAX_ENGINE_STEPS: u32 = 2048;

#[derive(Args)]
pub(crate) struct TrainingArgs {
    #[arg(long, default_value_t = 96, value_parser = clap::value_parser!(u32).range(4..=512))]
    games: u32,
    #[arg(long, default_value_t = 42)]
    seed: u64,
    #[arg(long, default_value_t = 64, value_parser = clap::value_parser!(u32).range(1..=128))]
    budget: u32,
}

#[derive(Args)]
pub(crate) struct BenchmarkArgs {
    #[arg(long, default_value_t = 32, value_parser = clap::value_parser!(u32).range(4..=256))]
    games: u32,
    #[arg(long, default_value_t = 42)]
    seed: u64,
    #[arg(long, default_value_t = 64, value_parser = clap::value_parser!(u32).range(1..=128))]
    budget: u32,
    #[arg(long, default_value = "python3")]
    python: PathBuf,
    #[arg(long, requires = "checkpoint")]
    worker: Option<PathBuf>,
    #[arg(long, requires = "worker")]
    checkpoint: Option<PathBuf>,
    #[arg(long, value_enum, default_value_t = Variant::Fused)]
    variant: Variant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Family {
    Clustered,
    Sparse,
    Trail,
    Mixed,
}

impl Family {
    const ALL: [Self; 4] = [Self::Clustered, Self::Sparse, Self::Trail, Self::Mixed];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Policy {
    Random,
    Serpentine,
    Adaptive,
    Neural,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Termination {
    AllTargetsFound,
    Budget,
    EngineClosed,
}

#[derive(Serialize)]
struct Episode {
    game: u32,
    scenario_seed: u64,
    family: Family,
    target_count: usize,
    discovered: usize,
    actions: u32,
    unique_inspected: usize,
    traversable_cells: usize,
    moves: u32,
    revisits: u32,
    detection_steps: Vec<u32>,
    termination: Termination,
}

#[derive(Serialize)]
struct PolicyReport {
    policy: Policy,
    episodes: Vec<Episode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inference: Option<InferenceStats>,
}

#[derive(Serialize)]
pub(crate) struct BenchmarkReport {
    schema: u16,
    seed: u64,
    split: &'static str,
    action_budget: u32,
    sensor_radius: u8,
    episodes_per_policy: u32,
    policies: Vec<PolicyReport>,
}

#[derive(Clone, Copy)]
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn index(&mut self, length: usize) -> usize {
        (self.next() % length as u64) as usize
    }

    fn shuffle<T>(&mut self, values: &mut [T]) {
        for index in (1..values.len()).rev() {
            values.swap(index, self.index(index + 1));
        }
    }
}

fn scenario_seed(seed: u64, game: u32, held_out: bool) -> u64 {
    // Distinct seed namespaces, including when the caller reuses the same seed.
    let domain = if held_out {
        HELD_OUT_DOMAIN
    } else {
        TRAIN_DOMAIN
    };
    Random(seed ^ domain ^ u64::from(game).wrapping_mul(0x9e37_79b9_7f4a_7c15)).next()
}

fn cells() -> impl Iterator<Item = Cell> {
    (0..SIZE).flat_map(|y| (0..SIZE).map(move |x| Cell::new(x, y)))
}

fn cell_index(cell: Cell) -> usize {
    usize::from(cell.y) * usize::from(SIZE) + usize::from(cell.x)
}

fn contains_structure(observation: &UnitObservation, cell: Cell) -> bool {
    observation
        .board
        .structures
        .iter()
        .flatten()
        .any(|&c| c == cell)
}

/// Generate secret, unique targets over traversable cells independently of policy.
/// All placement operates on the private environment; the policy never receives it.
fn place_targets(family: Family, eligible: &[Cell], seed: u64) -> Vec<Cell> {
    let mut random = Random(seed ^ 0x7d94_126e_4c81_3f72);
    let mut shuffled = eligible.to_vec();
    random.shuffle(&mut shuffled);
    let mut targets = Vec::with_capacity(TARGET_COUNT);
    match family {
        Family::Clustered | Family::Mixed => {
            let centers = [shuffled[0], shuffled[1]];
            shuffled.sort_by_key(|&cell| centers.iter().map(|&center| center.distance(cell)).min());
            let count = if family == Family::Mixed {
                TARGET_COUNT / 2
            } else {
                TARGET_COUNT
            };
            targets.extend(shuffled.drain(..count));
        }
        Family::Trail => {
            // Follow a meandering contiguous corridor where possible. Penalize
            // departures from the current heading, but turn around obstacles.
            let mut current = shuffled.remove(0);
            targets.push(current);
            let mut previous = current;
            while targets.len() < TARGET_COUNT {
                let dx = i16::from(current.x) - i16::from(previous.x);
                let dy = i16::from(current.y) - i16::from(previous.y);
                let index = shuffled
                    .iter()
                    .enumerate()
                    .min_by_key(|&(_, &cell)| {
                        let turn = (i16::from(cell.x) - i16::from(current.x) - dx).abs()
                            + (i16::from(cell.y) - i16::from(current.y) - dy).abs();
                        (current.distance(cell), turn)
                    })
                    .map(|(index, _)| index)
                    .expect("enough eligible cells");
                previous = current;
                current = shuffled.remove(index);
                targets.push(current);
            }
        }
        Family::Sparse => {}
    }
    if matches!(family, Family::Sparse | Family::Mixed) {
        // Maximin spacing: disperse outliers rather than sampling more clusters.
        while targets.len() < TARGET_COUNT {
            let index = shuffled
                .iter()
                .enumerate()
                .max_by_key(|&(_, &cell)| {
                    targets
                        .iter()
                        .map(|&target| target.distance(cell))
                        .min()
                        .unwrap_or(0)
                })
                .map(|(index, _)| index)
                .expect("enough eligible cells");
            targets.push(shuffled.remove(index));
        }
    }
    targets
}

struct SearchMemory {
    inspected: Vec<Cell>,
    found: Vec<Cell>,
    detection_steps: Vec<u32>,
}

impl SearchMemory {
    fn new() -> Self {
        Self {
            inspected: Vec::new(),
            found: Vec::new(),
            detection_steps: Vec::new(),
        }
    }

    fn sense(&mut self, observation: &UnitObservation, targets: &[Cell], step: u32) {
        for cell in sensor_cells(observation) {
            if !self.inspected.contains(&cell) {
                self.inspected.push(cell);
                if targets.contains(&cell) {
                    self.found.push(cell);
                    self.detection_steps.push(step);
                }
            }
        }
    }

    fn project(&self, mut observation: UnitObservation) -> UnitObservation {
        // The existing network's objective plane stores *observed* search hits.
        // The known/visible planes record inspection, not mere long-range sight.
        observation.board.visible_cells = sensor_cells(&observation);
        observation.board.known_cells = self.inspected.clone();
        observation.board.control_zone = self.found.clone();
        observation.board.sight_radius = SENSOR_RADIUS;
        observation.board.scores = [self.found.len() as u16, 0];
        let visible = &observation.board.visible_cells;
        observation
            .units
            .retain(|unit| visible.contains(&unit.cell));
        observation.board.last_seen.clear();
        observation.board.last_seen_bombs.clear();
        observation.bombs.clear();
        observation
    }
}

fn sensor_cells(observation: &UnitObservation) -> Vec<Cell> {
    observation
        .board
        .visible_cells
        .iter()
        .copied()
        .filter(|&cell| {
            observation.unit.cell.distance(cell) <= SENSOR_RADIUS
                && !contains_structure(observation, cell)
        })
        .collect()
}

fn move_choices(observation: &UnitObservation) -> Vec<PrimitiveCandidate> {
    let mut choices = observed_policy::candidates(observation);
    if choices
        .iter()
        .any(|choice| matches!(&choice.command, Command::Move { .. }))
    {
        choices.retain(|choice| matches!(&choice.command, Command::Move { .. }));
    } else {
        choices.retain(|choice| choice.command == Command::EndTurn);
    }
    // Normalize initial ordering: a baseline cannot accidentally inherit an
    // engine coverage planner's preference when scores tie.
    choices.sort_by_cached_key(|choice| choice.command.canonical());
    choices
}

struct SearchGrid {
    blocked: Vec<bool>,
    occupied: Vec<bool>,
}

impl SearchGrid {
    fn from_observation(observation: &UnitObservation) -> Self {
        let mut grid = Self {
            blocked: vec![false; usize::from(SIZE).pow(2)],
            occupied: vec![false; usize::from(SIZE).pow(2)],
        };
        for &cell in observation.board.structures.iter().flatten() {
            grid.blocked[cell_index(cell)] = true;
        }
        for unit in &observation.units {
            if unit.alive && unit.id != observation.unit.id {
                grid.occupied[cell_index(unit.cell)] = true;
            }
        }
        grid
    }

    fn passable(&self, cell: Cell) -> bool {
        !self.blocked[cell_index(cell)] && !self.occupied[cell_index(cell)]
    }

    fn distances(&self, start: Cell) -> Vec<u16> {
        let mut distances = vec![u16::MAX; self.blocked.len()];
        let mut queue = VecDeque::from([start]);
        distances[cell_index(start)] = 0;
        while let Some(cell) = queue.pop_front() {
            let distance = distances[cell_index(cell)] + 1;
            for neighbor in cell.neighbors(SIZE) {
                let index = cell_index(neighbor);
                if self.passable(neighbor) && distances[index] == u16::MAX {
                    distances[index] = distance;
                    queue.push_back(neighbor);
                }
            }
        }
        distances
    }
}

fn uninspected(observation: &UnitObservation, grid: &SearchGrid) -> Vec<Cell> {
    cells()
        .filter(|&cell| grid.passable(cell) && !observation.board.known_cells.contains(&cell))
        .collect()
}

fn serpentine_rank(cell: Cell) -> u16 {
    let horizontal = if cell.y.is_multiple_of(2) {
        cell.x
    } else {
        SIZE - 1 - cell.x
    };
    u16::from(cell.y) * u16::from(SIZE) + u16::from(horizontal)
}

fn choose_move(
    policy: Policy,
    observation: &UnitObservation,
    candidates: &[PrimitiveCandidate],
    random: &mut Random,
) -> usize {
    let (chosen, comparison) = ranked_move(policy, observation, candidates, random);
    crate::telemetry::report(comparison);
    chosen
}

fn ranked_move(
    policy: Policy,
    observation: &UnitObservation,
    candidates: &[PrimitiveCandidate],
    random: &mut Random,
) -> (usize, Option<Decision>) {
    if candidates.len() == 1 {
        return (0, None);
    }
    let sample = |random: &mut Random, basis| {
        let chosen = random.index(candidates.len());
        let comparison =
            crate::telemetry::comparison(Mode::DiscoveryV2, candidates, chosen, basis, |_| None);
        (chosen, comparison)
    };
    if policy == Policy::Random {
        return sample(random, Basis::Exploration);
    }
    let grid = SearchGrid::from_observation(observation);
    let unknown = uninspected(observation, &grid);
    let from_actor = grid.distances(observation.unit.cell);
    let reachable = unknown
        .iter()
        .copied()
        .filter(|&cell| from_actor[cell_index(cell)] != u16::MAX);
    let goal = if policy == Policy::Serpentine {
        // Systematic lawnmower scan. Re-plan around public obstacles and skip
        // already inspected cells rather than repeatedly walking every square.
        reachable.min_by_key(|&cell| serpentine_rank(cell))
    } else {
        // Area-restricted search around observed discoveries; otherwise favor
        // nearby high-gain frontiers (adaptive expansion with travel cost).
        reachable.max_by_key(|&cell| {
            let local_gain = unknown
                .iter()
                .filter(|&&other| cell.distance(other) <= SENSOR_RADIUS)
                .count() as u32;
            let observed_hits = observation
                .board
                .control_zone
                .iter()
                .filter(|&&hit| cell.distance(hit) <= SENSOR_RADIUS + 1)
                .count() as u32;
            let cost = u32::from(from_actor[cell_index(cell)]) + 1;
            (
                100 * local_gain * (1 + 2 * observed_hits) / cost,
                u16::MAX - serpentine_rank(cell),
            )
        })
    };
    let Some(goal) = goal else {
        return sample(random, Basis::Fallback);
    };
    // The actual route comparison uses only observed geometry, never the
    // target placement or the score from the ordinary Discovery planner.
    let toward_goal = grid.distances(goal);
    let distance = |i: usize| match &candidates[i].command {
        Command::Move { to } => toward_goal[cell_index(*to)],
        _ => u16::MAX,
    };
    let chosen = (0..candidates.len())
        .min_by_key(|&i| distance(i))
        .unwrap_or(0);
    let comparison =
        crate::telemetry::comparison(Mode::DiscoveryV2, candidates, chosen, Basis::Search, |i| {
            let steps = distance(i);
            (steps != u16::MAX).then_some(-f64::from(steps))
        });
    (chosen, comparison)
}

fn apply(state: &GameState, command: &Command) -> Result<GameState> {
    let unit = state.active().context("search game has no active actor")?;
    let actor = Actor {
        unit: &unit.id,
        expected_revision: state.revision,
        controller_epoch: state.controller_epoch,
        source: DecisionSource::Fallback,
    };
    state
        .apply(&RULESET_V4, &actor, command)
        .map(|step| step.state)
        .map_err(|reason| anyhow::anyhow!("search command rejected: {}", reason.message()))
}

fn episode(
    game: u32,
    seed: u64,
    held_out: bool,
    budget: u32,
    policy: Policy,
    mut select: impl FnMut(
        u32,
        &UnitObservation,
        &mut [PrimitiveCandidate],
        &mut Random,
    ) -> Result<usize>,
) -> Result<Episode> {
    let family = Family::ALL[game as usize % Family::ALL.len()];
    let scenario_seed = scenario_seed(seed, game, held_out);
    let mut random = Random(scenario_seed ^ 0xf85c_a05b_a163_9b34);
    let roster = [RosterEntry::new(UnitKind::Knight, true)];
    let (mut state, _) = GameState::new_with_simulation(
        &roster,
        &roster,
        scenario_seed,
        SimulationConfig {
            mode: GameMode::Discovery,
            initial_hour: (game % 12 * 2) as u8,
        },
    );
    let actor_id = state
        .units
        .iter()
        .find(|unit| unit.team == Team::P1)
        .context("no search actor")?
        .id
        .clone();
    let initial = perspective::observe(&state, &actor_id).context("no initial observation")?;
    let traversable_cells = cells()
        .filter(|&cell| !contains_structure(&initial, cell))
        .count();
    let eligible: Vec<_> = cells()
        .filter(|&cell| {
            !contains_structure(&initial, cell) && !state.units.iter().any(|unit| unit.cell == cell)
        })
        .collect();
    ensure!(
        eligible.len() >= TARGET_COUNT + 2,
        "insufficient target locations"
    );
    let mut targets = place_targets(family, &eligible, scenario_seed);
    let initially_sensed = sensor_cells(&initial);
    if targets.iter().all(|cell| initially_sensed.contains(cell)) {
        // Preserve a nontrivial task and a nonempty teacher trajectory, even
        // if a generated cluster accidentally fits in the starting footprint.
        let last = targets.last_mut().expect("target count is positive");
        let origin = *last;
        *last = eligible
            .iter()
            .copied()
            .filter(|cell| !initially_sensed.contains(cell))
            .min_by_key(|&cell| origin.distance(cell))
            .context("no unsensed eligible target location")?;
    }
    let mut memory = SearchMemory::new();
    let mut actions = 0;
    let mut moves = 0;
    let mut revisits = 0;
    let mut engine_steps = 0;
    let mut visited = vec![initial.unit.cell];
    memory.sense(&initial, &targets, actions);

    while state.status == SessionStatus::Active
        && actions < budget
        && memory.found.len() < targets.len()
        && engine_steps < MAX_ENGINE_STEPS
    {
        let active = state.active().context("no active BBK actor")?;
        if active.team != Team::P1 {
            // An idle opposing knight preserves the real turn/AP state, without
            // placing an adversarial reward in the target-search experiment.
            state = apply(&state, &Command::EndTurn)?;
            engine_steps += 1;
            continue;
        }
        let observation =
            perspective::observe(&state, &actor_id).context("no actor observation")?;
        memory.sense(&observation, &targets, actions);
        if memory.found.len() == targets.len() {
            break;
        }
        let search_observation = memory.project(observation.clone());
        let mut candidates = move_choices(&observation);
        ensure!(!candidates.is_empty(), "search has no legal candidate");
        ensure!(
            candidates.iter().all(|candidate| {
                observed_policy::observes_target(&search_observation, &candidate.command)
            }),
            "a legal search action exceeds the research observation"
        );
        let selected = if policy == Policy::Neural || policy == Policy::Adaptive {
            select(game, &search_observation, &mut candidates, &mut random)?
        } else {
            choose_move(policy, &search_observation, &candidates, &mut random)
        };
        let command = &candidates
            .get(selected)
            .context("invalid search action")?
            .command;
        let next = apply(&state, command)?;
        actions += 1;
        engine_steps += 1;
        let post = perspective::observe(&next, &actor_id).context("no post-action observation")?;
        if matches!(command, Command::Move { .. }) {
            moves += 1;
            if visited.contains(&post.unit.cell) {
                revisits += 1;
            } else {
                visited.push(post.unit.cell);
            }
        }
        memory.sense(&post, &targets, actions);
        state = next;
    }
    ensure!(
        engine_steps < MAX_ENGINE_STEPS,
        "search exceeded engine-step safety bound"
    );
    Ok(Episode {
        game,
        scenario_seed,
        family,
        target_count: targets.len(),
        discovered: memory.found.len(),
        actions,
        unique_inspected: memory.inspected.len(),
        traversable_cells,
        moves,
        revisits,
        detection_steps: memory.detection_steps,
        termination: if memory.found.len() == targets.len() {
            Termination::AllTargetsFound
        } else if actions == budget {
            Termination::Budget
        } else {
            Termination::EngineClosed
        },
    })
}

pub(crate) fn write_training(args: TrainingArgs, output: &mut dyn Write) -> Result<()> {
    for game in 0..args.games {
        episode(
            game,
            args.seed,
            false,
            args.budget,
            Policy::Adaptive,
            |game, observation, candidates, random| {
                let teacher = choose_move(Policy::Adaptive, observation, candidates, random);
                candidates.swap(0, teacher);
                neural_benchmark::write_training(
                    output,
                    game,
                    observation,
                    candidates,
                    candidates.len() == 1 && candidates[0].command == Command::EndTurn,
                )?;
                Ok(0)
            },
        )?;
    }
    output.flush()?;
    Ok(())
}

pub(crate) fn benchmark(args: BenchmarkArgs) -> Result<BenchmarkReport> {
    let mut policies = Vec::new();
    for policy in [Policy::Random, Policy::Serpentine, Policy::Adaptive] {
        let mut episodes = Vec::new();
        for game in 0..args.games {
            episodes.push(episode(
                game,
                args.seed,
                true,
                args.budget,
                policy,
                |_, observation, candidates, random| {
                    Ok(choose_move(policy, observation, candidates, random))
                },
            )?);
        }
        policies.push(PolicyReport {
            policy,
            episodes,
            inference: None,
        });
    }
    if let (Some(script), Some(checkpoint)) = (args.worker, args.checkpoint) {
        let mut worker = Worker::spawn(
            &args.python,
            &script,
            &checkpoint,
            args.variant,
            WorkerMode::DiscoveryV2,
        )?;
        let mut episodes = Vec::new();
        for game in 0..args.games {
            episodes.push(episode(
                game,
                args.seed,
                true,
                args.budget,
                Policy::Neural,
                |game, observation, candidates, _| {
                    worker.choose(
                        game,
                        observation,
                        candidates,
                        candidates.len() == 1 && candidates[0].command == Command::EndTurn,
                    )
                },
            )?);
        }
        policies.push(PolicyReport {
            policy: Policy::Neural,
            episodes,
            inference: Some(worker.finish()?),
        });
    }
    Ok(BenchmarkReport {
        schema: 1,
        seed: args.seed,
        split: "held_out",
        action_budget: args.budget,
        sensor_radius: SENSOR_RADIUS,
        episodes_per_policy: args.games,
        policies,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start() -> UnitObservation {
        let roster = [RosterEntry::new(UnitKind::Knight, true)];
        let (state, _) = GameState::new_with_simulation(
            &roster,
            &roster,
            42,
            SimulationConfig {
                mode: GameMode::Discovery,
                initial_hour: 0,
            },
        );
        perspective::observe(&state, &state.active().unwrap().id).unwrap()
    }

    #[test]
    fn target_generation_is_deterministic_unique_and_split() {
        let eligible: Vec<_> = cells().collect();
        for family in Family::ALL {
            let train = place_targets(family, &eligible, scenario_seed(42, 0, false));
            let repeat = place_targets(family, &eligible, scenario_seed(42, 0, false));
            let held_out = place_targets(family, &eligible, scenario_seed(42, 0, true));
            assert_eq!(train, repeat);
            assert_ne!(train, held_out);
            assert_eq!(train.len(), TARGET_COUNT);
            for (index, target) in train.iter().enumerate() {
                assert!(!train[..index].contains(target));
            }
        }
    }

    #[test]
    fn unsensed_target_changes_do_not_affect_neural_request_or_teacher() {
        let observation = start();
        let sensed = sensor_cells(&observation);
        let mut unseen = cells().filter(|cell| !sensed.contains(cell));
        let a = unseen.next().unwrap();
        let b = unseen.next().unwrap();
        let hit = observation.unit.cell;
        let mut first = SearchMemory::new();
        let mut second = SearchMemory::new();
        first.sense(&observation, &[hit, a], 0);
        second.sense(&observation, &[hit, b], 0);
        let first_view = first.project(observation.clone());
        let second_view = second.project(observation.clone());
        assert_eq!(first_view, second_view);
        assert_eq!(first_view.board.control_zone, vec![hit]);
        let candidates = move_choices(&observation);
        let (one, _) =
            crate::bbk::neural_input::request(0, &first_view, &candidates, false).unwrap();
        let (two, _) =
            crate::bbk::neural_input::request(0, &second_view, &candidates, false).unwrap();
        assert_eq!(one, two);
        assert_eq!(
            ranked_move(Policy::Adaptive, &first_view, &candidates, &mut Random(1)),
            ranked_move(Policy::Adaptive, &second_view, &candidates, &mut Random(1))
        );
    }

    #[test]
    fn search_reports_actual_distances_and_leaves_random_scores_absent() {
        let observation = start();
        let candidates = move_choices(&observation);
        let (_, search) = ranked_move(Policy::Adaptive, &observation, &candidates, &mut Random(1));
        let search = search.unwrap();
        assert_eq!(search.mode, Mode::DiscoveryV2);
        let scores = search.after.unwrap();
        let i = usize::from(search.winner);
        assert!(scores[i] >= scores[1 - i]);
        assert!(scores.iter().all(|score| *score <= 0.0));
        assert_eq!(search.before, None);
        let (_, sample) = ranked_move(Policy::Random, &observation, &candidates, &mut Random(1));
        let sample = sample.unwrap();
        assert_eq!(sample.basis, Basis::Exploration);
        assert_eq!(sample.after, None);
        assert!(ranked_move(
            Policy::Adaptive,
            &observation,
            &candidates[..1],
            &mut Random(1)
        )
        .1
        .is_none());
    }

    #[test]
    fn teacher_label_is_remapped_to_the_canonical_wire_order() {
        let observation = start();
        let mut memory = SearchMemory::new();
        memory.sense(&observation, &[], 0);
        let view = memory.project(observation.clone());
        let mut candidates = move_choices(&observation);
        assert!(candidates.len() > 1, "test start needs multiple moves");
        let teacher = candidates.last().unwrap().command.clone();
        let teacher_index = candidates.len() - 1;
        candidates.swap(0, teacher_index);
        let mut output = Vec::new();
        neural_benchmark::write_training(&mut output, 0, &view, &candidates, false).unwrap();
        let row: serde_json::Value = serde_json::from_slice(&output).unwrap();
        let (request, order) =
            crate::bbk::neural_input::request(0, &view, &candidates, false).unwrap();
        let selected = row["teacher"].as_u64().unwrap() as usize;
        assert_eq!(candidates[order[selected]].command, teacher);
        assert_ne!(selected, 0, "the teacher's label must not always be zero");
        assert_eq!(
            row["actions"],
            serde_json::to_value(request).unwrap()["actions"]
        );
    }

    #[test]
    fn budget_is_a_hard_bound_for_each_search_policy() {
        for policy in [Policy::Random, Policy::Serpentine, Policy::Adaptive] {
            let episode = episode(
                0,
                42,
                true,
                6,
                policy,
                |_, observation, candidates, random| {
                    Ok(choose_move(policy, observation, candidates, random))
                },
            )
            .unwrap();
            assert!(episode.actions <= 6);
            assert!(episode.discovered <= episode.target_count);
            assert!(episode
                .detection_steps
                .iter()
                .all(|&step| step <= episode.actions));
            assert!(episode.unique_inspected <= episode.traversable_cells);
        }
    }
}
