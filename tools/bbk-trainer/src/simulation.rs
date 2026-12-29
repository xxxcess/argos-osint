//! Bounded, reproducible V4 episodes recorded from each acting unit's perspective.

mod timing;
mod visibility;

use timing::{DecisionTimes, ModeTiming};

use std::io::Write;
use std::time::Instant;

use anyhow::ensure;
use anyhow::Context as _;
use anyhow::Result;
use clap::ValueEnum;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::EventRecord;
use fleetworks_contracts::bbk::GameMode;
use fleetworks_contracts::bbk::Outcome;
use fleetworks_contracts::bbk::RosterEntry;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::SimulationConfig;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::RULESET_V4;
use serde::Serialize;

use crate::bbk::observed_policy;
use crate::bbk::observed_policy::PrimitiveCandidate;
use crate::bbk::perspective;
use crate::bbk::perspective::UnitObservation;
use crate::bbk::Actor;
use crate::bbk::GameState;
use crate::gnn_benchmark::Policy;
use crate::matches;
use crate::matches::Pair;
use crate::matches::Suite;
use crate::neural_benchmark;
use crate::neural_benchmark::InferenceStats;
use crate::neural_benchmark::RolloutLog;
use crate::neural_benchmark::Variant;
use crate::neural_benchmark::Worker;

const TRANSITION_SCHEMA: u16 = 1;
const MAX_UNIT_TURNS: u32 = 300;
const START_PHASES: usize = 12;
pub(crate) const DEFAULT_GAMES: u32 = (GameMode::ALL.len() * START_PHASES) as u32;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Split {
    #[default]
    Train,
    HeldOut,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, ValueEnum)]
pub(crate) enum ModeSuite {
    #[default]
    ClassicControl,
    ClassicDiscovery,
    All,
}

impl ModeSuite {
    fn modes(self) -> &'static [GameMode] {
        match self {
            Self::ClassicControl => &GameMode::ALL,
            Self::ClassicDiscovery => &[GameMode::Classic, GameMode::Discovery],
            Self::All => &[GameMode::Classic, GameMode::Control, GameMode::Discovery],
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct MatchSchedule {
    pairs: u32,
    seed: u64,
    mode_suite: ModeSuite,
    squads: bool,
}

impl MatchSchedule {
    pub(crate) fn new(pairs: u32, seed: u64, mode_suite: ModeSuite, squads: bool) -> Result<Self> {
        let squad_cycle = 2 * mode_suite.modes().len() as u32;
        ensure!(
            !squads || pairs.is_multiple_of(squad_cycle),
            "--squads requires --pairs to be a multiple of {squad_cycle} for this mode suite"
        );
        Ok(Self {
            pairs,
            seed,
            mode_suite,
            squads,
        })
    }

    fn pools(self, split: Split) -> [Vec<Pair>; 2] {
        if self.squads {
            let equal = pair_pool(Suite::Calibration, split);
            return [2, 3].map(|size| {
                equal
                    .iter()
                    .filter(|pair| pair.a.len() == size && pair.b.len() == size)
                    .cloned()
                    .collect()
            });
        }
        [Suite::Calibration, Suite::Unequal].map(|suite| pair_pool(suite, split))
    }
}

#[derive(Debug, Eq, PartialEq, Serialize)]
struct ModeResults {
    mode: GameMode,
    episodes_by_start_phase: [u32; START_PHASES],
    wins_by_team: [u32; 2],
    draws: u32,
    truncated: u32,
    decisions: u64,
    completed_turns: u64,
    objective_scores: [u64; 2],
}

impl ModeResults {
    fn new(mode: GameMode) -> Self {
        Self {
            mode,
            episodes_by_start_phase: [0; START_PHASES],
            wins_by_team: [0; 2],
            draws: 0,
            truncated: 0,
            decisions: 0,
            completed_turns: 0,
            objective_scores: [0; 2],
        }
    }

    fn record(&mut self, config: SimulationConfig, game: PlayedGame) {
        self.episodes_by_start_phase[usize::from(config.initial_hour / 2)] += 1;
        self.decisions += game.decisions;
        self.completed_turns += u64::from(game.completed_turns);
        for team in Team::BOTH {
            self.objective_scores[team.index()] += u64::from(game.scores[team.index()]);
        }
        match game.outcome {
            Some(Outcome::Winner { team }) => self.wins_by_team[team.index()] += 1,
            Some(Outcome::Draw) => self.draws += 1,
            None => self.truncated += 1,
        }
    }
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub(crate) struct SimulationReport {
    transition_schema: u16,
    ruleset: u16,
    planner_version: u16,
    seed: u64,
    split: Split,
    games: u32,
    modes: [ModeResults; GameMode::ALL.len()],
}

#[derive(Serialize)]
struct Transition<'a> {
    schema: u16,
    planner_version: u16,
    game: u32,
    mode: GameMode,
    starting_hour: u8,
    turn: u32,
    observation: &'a UnitObservation,
    candidates: &'a [PrimitiveCandidate],
    selected: usize,
    next_observation: &'a UnitObservation,
    closed_turn: bool,
    outcome: Option<Outcome>,
    truncated: bool,
}

struct PlayedGame {
    outcome: Option<Outcome>,
    decisions: u64,
    completed_turns: u32,
    scores: [u16; 2],
    traversable_cells: u16,
    replay: Option<MatchReplay>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum MatchResult {
    GnnWin,
    PlannerWin,
    OpponentWin,
    Draw,
    Truncated,
}

#[derive(Serialize)]
struct MatchRecord {
    pair: u32,
    start_sha256: String,
    mode: GameMode,
    starting_hour: u8,
    gnn_seat: Team,
    result: MatchResult,
    #[serde(skip_serializing_if = "Option::is_none")]
    squad_size: Option<usize>,
    completed_turns: u32,
    decisions: u64,
    /// Exact Discovery coverage, indexed by team as [P1, P2].
    #[serde(skip_serializing_if = "Option::is_none")]
    objective_scores: Option<[u16; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    control_scores: Option<[u16; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    traversable_cells: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    replay: Option<MatchReplay>,
}

#[derive(Serialize)]
struct RolloutOutcome<'a> {
    event: &'static str,
    game: u32,
    mode: GameMode,
    neural_seat: Team,
    result: &'a MatchResult,
    #[serde(skip_serializing_if = "Option::is_none")]
    squad_size: Option<usize>,
}

#[derive(Serialize)]
struct MatchTotals {
    mode: GameMode,
    gnn_wins: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    planner_wins: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    opponent_wins: Option<u32>,
    draws: u32,
    truncated: u32,
}

impl MatchTotals {
    fn new(mode: GameMode, learned_opponent: bool) -> Self {
        Self {
            mode,
            gnn_wins: 0,
            planner_wins: (!learned_opponent).then_some(0),
            opponent_wins: learned_opponent.then_some(0),
            draws: 0,
            truncated: 0,
        }
    }

    fn record(&mut self, result: &MatchResult) {
        match result {
            MatchResult::GnnWin => self.gnn_wins += 1,
            MatchResult::PlannerWin => {
                *self.planner_wins.as_mut().expect("planner matchup") += 1;
            }
            MatchResult::OpponentWin => {
                *self.opponent_wins.as_mut().expect("learned matchup") += 1;
            }
            MatchResult::Draw => self.draws += 1,
            MatchResult::Truncated => self.truncated += 1,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct BenchmarkReport {
    ruleset: u16,
    planner_version: u16,
    seed: u64,
    encoder_seed: u64,
    training_games: u32,
    training_decisions: u64,
    #[serde(flatten)]
    results: PairedResults,
}

#[derive(Serialize)]
pub(crate) struct NeuralBenchmarkReport {
    variant: Variant,
    ruleset: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    planner_version: Option<u16>,
    seed: u64,
    inference: InferenceStats,
    #[serde(skip_serializing_if = "Option::is_none")]
    opponent_inference: Option<InferenceStats>,
    #[serde(flatten)]
    results: PairedResults,
}

#[derive(Serialize)]
struct PairedResults {
    held_out_pairs: u32,
    by_mode: Vec<MatchTotals>,
    matches: Vec<MatchRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    evaluation: Option<Evaluation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    classic_replay: Option<ClassicReplay>,
}

#[derive(Default, Serialize)]
struct ClassicReplay {
    matches_checked: u64,
    commands_replayed: u64,
    events_compared: u64,
    visibility_decisions: u64,
    hidden_mutations: u64,
    /// A divergence aborts the benchmark before it can emit a report.
    replay_divergences: u64,
    visibility_divergences: u64,
}

#[derive(Debug, Serialize)]
struct MatchReplay {
    commands_replayed: u64,
    events_compared: u64,
    final_state_sha256: String,
    visibility_decisions: u64,
    hidden_mutations: u64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PairedRun {
    TrainingWithCritic,
    BenchmarkNeural,
    PredictiveNeural,
    Other,
}

/// Additional evidence for a successful neural benchmark against the planner
/// or the predictive experiment. Invalid replies and rejected commands abort
/// the entire benchmark.
#[derive(Serialize)]
struct Evaluation {
    max_unit_turns: u32,
    max_actions_per_unit_turn: usize,
    strict_choices: bool,
    modes: Vec<ModeTiming>,
}

pub(crate) fn simulate(
    games: u32,
    seed: u64,
    split: Split,
    mut transitions: Option<&mut dyn Write>,
) -> Result<SimulationReport> {
    let mut report = SimulationReport {
        transition_schema: TRANSITION_SCHEMA,
        ruleset: RULESET_V4.version,
        planner_version: observed_policy::VERSION,
        seed,
        split,
        games,
        modes: GameMode::ALL.map(ModeResults::new),
    };
    let pairs = [Suite::Calibration, Suite::Unequal].map(|suite| pair_pool(suite, split));
    for game in 0..games {
        let (config, state) = match_start(game, seed, split, &pairs, ModeSuite::ClassicControl);
        let played = play(
            game,
            config,
            state,
            &mut transitions,
            None,
            DecisionChecks::default(),
            |_, _, _, _| Ok(0),
        )?;
        report.modes[game as usize % GameMode::ALL.len()].record(config, played);
    }
    Ok(report)
}

pub(crate) fn benchmark_policy(
    training_games: u32,
    held_out_pairs: u32,
    seed: u64,
) -> Result<BenchmarkReport> {
    let encoder_seed = seed ^ 0x6a09_e667_f3bc_c909;
    let mut policy = Policy::new(encoder_seed);
    let mut training_decisions = 0;
    planner_games(
        training_games,
        seed,
        ModeSuite::ClassicControl,
        |_, observation, candidates, _| {
            if candidates.len() > 1 {
                policy.learn(observation, candidates, 0)?;
                training_decisions += 1;
            }
            Ok(())
        },
    )?;
    let results = paired_games(
        MatchSchedule::new(held_out_pairs, seed, ModeSuite::ClassicControl, false)?,
        Split::HeldOut,
        None,
        None,
        PairedRun::Other,
        |_, _, observation, candidates, _, _| policy.choose(observation, candidates),
    )?;
    Ok(BenchmarkReport {
        ruleset: RULESET_V4.version,
        planner_version: observed_policy::VERSION,
        seed,
        encoder_seed,
        training_games,
        training_decisions,
        results,
    })
}

pub(crate) fn write_neural_training(
    games: u32,
    seed: u64,
    mode_suite: ModeSuite,
    output: &mut dyn Write,
) -> Result<()> {
    planner_games(
        games,
        seed,
        mode_suite,
        |game, observation, candidates, forced| {
            neural_benchmark::write_training(output, game, observation, candidates, forced)
        },
    )?;
    output.flush()?;
    Ok(())
}

pub(crate) fn benchmark_neural(
    schedule: MatchSchedule,
    variant: Variant,
    mut worker: Worker,
    mut opponent: Option<Worker>,
) -> Result<NeuralBenchmarkReport> {
    let run = if worker.is_predictive() {
        opponent
            .as_mut()
            .context("predictive benchmark requires a greedy opponent")?
            .account_work();
        PairedRun::PredictiveNeural
    } else {
        PairedRun::BenchmarkNeural
    };
    let results = paired_games(
        schedule,
        Split::HeldOut,
        None,
        opponent.as_mut(),
        run,
        |game, _, observation, candidates, forced, _| {
            worker.choose(game, observation, candidates, forced)
        },
    )?;
    let inference = worker.finish()?;
    let planner_version = opponent.is_none().then_some(observed_policy::VERSION);
    let opponent_inference = opponent.map(Worker::finish).transpose()?;
    Ok(NeuralBenchmarkReport {
        variant,
        ruleset: RULESET_V4.version,
        planner_version,
        seed: schedule.seed,
        inference,
        opponent_inference,
        results,
    })
}

pub(crate) fn write_neural_rollout(
    schedule: MatchSchedule,
    mut worker: Worker,
    mut opponent: Option<Worker>,
    centralized_critic: bool,
    output: &mut dyn Write,
) -> Result<()> {
    paired_games(
        schedule,
        Split::Train,
        Some(&mut *output),
        opponent.as_mut(),
        if centralized_critic {
            PairedRun::TrainingWithCritic
        } else {
            PairedRun::Other
        },
        |game, critic_state, observation, candidates, forced, output| {
            let rollout = RolloutLog {
                output: output.context("training rollout needs an output writer")?,
                critic_state,
            };
            worker.choose_for_rollout(game, observation, candidates, forced, rollout)
        },
    )?;
    worker.finish()?;
    if let Some(opponent) = opponent {
        opponent.finish()?;
    }
    output.flush()?;
    Ok(())
}

fn planner_games(
    training_games: u32,
    seed: u64,
    mode_suite: ModeSuite,
    mut observe: impl FnMut(u32, &UnitObservation, &[PrimitiveCandidate], bool) -> Result<()>,
) -> Result<()> {
    let training_pools =
        [Suite::Calibration, Suite::Unequal].map(|suite| pair_pool(suite, Split::Train));
    for game in 0..training_games {
        let (config, start) = match_start(game, seed, Split::Train, &training_pools, mode_suite);
        play(
            game,
            config,
            start,
            &mut None,
            None,
            DecisionChecks::default(),
            |_, observation, candidates, forced| {
                observe(game, observation, candidates, forced)?;
                Ok(0)
            },
        )?;
    }
    Ok(())
}

fn paired_games(
    schedule: MatchSchedule,
    split: Split,
    mut rollout: Option<&mut dyn Write>,
    mut opponent: Option<&mut Worker>,
    run: PairedRun,
    mut choose: impl FnMut(
        u32,
        Option<[f32; 16]>,
        &UnitObservation,
        &[PrimitiveCandidate],
        bool,
        Option<&mut dyn Write>,
    ) -> Result<usize>,
) -> Result<PairedResults> {
    let MatchSchedule {
        pairs,
        seed,
        mode_suite,
        squads,
    } = schedule;
    let modes = mode_suite.modes();
    let learned_opponent = opponent.is_some();
    let benchmark_neural = matches!(
        run,
        PairedRun::BenchmarkNeural | PairedRun::PredictiveNeural
    );
    let centralized_critic = run == PairedRun::TrainingWithCritic;
    ensure!(
        !centralized_critic || (split == Split::Train && rollout.is_some()),
        "critic features require a training rollout"
    );
    let time_decisions =
        benchmark_neural && (!learned_opponent || run == PairedRun::PredictiveNeural);
    let mut timings = time_decisions.then(|| vec![DecisionTimes::default(); modes.len()]);
    let mut report = PairedResults {
        evaluation: None,
        classic_replay: benchmark_neural.then(ClassicReplay::default),
        held_out_pairs: pairs,
        by_mode: modes
            .iter()
            .map(|&mode| MatchTotals::new(mode, learned_opponent))
            .collect(),
        matches: Vec::with_capacity(2 * pairs as usize),
    };
    let pools = schedule.pools(split);
    ensure!(
        pools.iter().all(|pool| !pool.is_empty()),
        "the selected split has an empty roster pool"
    );
    for pair in 0..pairs {
        let setup = match_setup(pair, seed, split, &pools, mode_suite);
        let (start, initial_events) = setup.start();
        let config = setup.config;
        let start_sha256 = start.canonical_hash();
        let squad_size = squads.then(|| start.order[0].len());
        for gnn_seat in Team::BOTH {
            let game_index = 2 * pair + gnn_seat.index() as u32;
            let game = play(
                game_index,
                config,
                start.clone(),
                &mut None,
                timings
                    .as_mut()
                    .map(|times| (&mut times[pair as usize % modes.len()], gnn_seat)),
                DecisionChecks {
                    replay: (benchmark_neural && config.mode == GameMode::Classic)
                        .then(|| ReplayTranscript::new(&setup, &start, &initial_events)),
                    critic_for: centralized_critic.then_some(gnn_seat),
                    ranked_elsewhere: Team::BOTH.map(|team| team == gnn_seat || learned_opponent),
                },
                |critic, observation, candidates, forced| {
                    if observation.unit.team == gnn_seat {
                        let output = rollout
                            .as_mut()
                            .map(|writer| &mut **writer as &mut dyn Write);
                        choose(game_index, critic, observation, candidates, forced, output)
                    } else if let Some(opponent) = opponent.as_deref_mut() {
                        opponent.choose(game_index, observation, candidates, forced)
                    } else {
                        Ok(0)
                    }
                },
            )?;
            let result = match game.outcome {
                Some(Outcome::Winner { team }) if team == gnn_seat => MatchResult::GnnWin,
                Some(Outcome::Winner { .. }) if learned_opponent => MatchResult::OpponentWin,
                Some(Outcome::Winner { .. }) => MatchResult::PlannerWin,
                Some(Outcome::Draw) => MatchResult::Draw,
                None => MatchResult::Truncated,
            };
            if let Some(output) = rollout.as_mut() {
                neural_benchmark::write_message(
                    &mut **output,
                    &RolloutOutcome {
                        event: "outcome",
                        game: game_index,
                        mode: config.mode,
                        neural_seat: gnn_seat,
                        result: &result,
                        squad_size,
                    },
                )?;
            }
            report.by_mode[pair as usize % modes.len()].record(&result);
            if let (Some(total), Some(replay)) = (&mut report.classic_replay, &game.replay) {
                total.matches_checked += 1;
                total.commands_replayed += replay.commands_replayed;
                total.events_compared += replay.events_compared;
                total.visibility_decisions += replay.visibility_decisions;
                total.hidden_mutations += replay.hidden_mutations;
            }
            report.matches.push(MatchRecord {
                pair,
                start_sha256: start_sha256.clone(),
                mode: config.mode,
                starting_hour: config.initial_hour,
                gnn_seat,
                result,
                squad_size,
                completed_turns: game.completed_turns,
                decisions: game.decisions,
                objective_scores: (config.mode == GameMode::Discovery).then_some(game.scores),
                control_scores: (time_decisions && config.mode == GameMode::Control)
                    .then_some(game.scores),
                traversable_cells: (time_decisions && config.mode == GameMode::Discovery)
                    .then_some(game.traversable_cells),
                replay: game.replay,
            });
        }
    }
    report.evaluation = timings.map(|times| Evaluation {
        max_unit_turns: MAX_UNIT_TURNS,
        max_actions_per_unit_turn: observed_policy::MAX_ACTIONS_PER_TURN,
        strict_choices: true,
        modes: times
            .into_iter()
            .zip(modes)
            .map(|(times, &mode)| times.summarize(mode))
            .collect(),
    });
    Ok(report)
}

/// Each team's eight scalars are living units, health, shields, zone occupants,
/// ready ghosts, planted bombs, objective score, and mean advance from spawn.
/// The acting team comes first. Only the offline critic consumes this vector.
fn critic_state(state: &GameState, observation: &UnitObservation) -> [f32; 16] {
    let board = &observation.board;
    let acting_team = observation.unit.team;
    let mut features = [0.0; 16];
    let max_units = f32::from(RULESET_V4.max_units);
    let last_row = RULESET_V4.board_size - 1;
    let board_cells = f32::from(RULESET_V4.board_size).powi(2);
    for (team, team_features) in [acting_team, acting_team.other()]
        .into_iter()
        .zip(features.chunks_exact_mut(8))
    {
        let (mut alive, mut health, mut shield, mut occupying, mut ghosts, mut advance) =
            (0.0_f32, 0.0, 0.0, 0.0, 0.0, 0.0);
        for unit in state
            .units
            .iter()
            .filter(|unit| unit.team == team && unit.alive)
        {
            alive += 1.0;
            health += f32::from(unit.health);
            shield += f32::from(unit.shield);
            occupying += f32::from(u8::from(board.control_zone.contains(&unit.cell)));
            ghosts += unit
                .ghosts
                .iter()
                .filter(|ghost| ghost.ready && !ghost.pending)
                .count() as f32;
            advance += f32::from(if team == Team::P1 {
                last_row - unit.cell.y
            } else {
                unit.cell.y
            });
        }
        let bombs = state.bombs.iter().filter(|bomb| bomb.team == team).count() as f32;
        // Ghosts and bombs may outnumber the team, so preserve that signal.
        team_features.copy_from_slice(&[
            alive / max_units,
            health / (max_units * f32::from(RULESET_V4.start_health)),
            shield / (max_units * f32::from(RULESET_V4.knight_max_shield)),
            occupying / max_units,
            ghosts / (ghosts + max_units),
            bombs / (bombs + max_units),
            f32::from(board.scores[team.index()]) / board_cells,
            advance / (f32::from(last_row) * alive.max(1.0)),
        ]);
    }
    features
}

fn match_start(
    game: u32,
    seed: u64,
    split: Split,
    pairs: &[Vec<Pair>; 2],
    mode_suite: ModeSuite,
) -> (SimulationConfig, GameState) {
    let setup = match_setup(game, seed, split, pairs, mode_suite);
    (setup.config, setup.start().0)
}

struct MatchSetup {
    config: SimulationConfig,
    seed: u64,
    rosters: [Vec<RosterEntry>; 2],
}

impl MatchSetup {
    fn start(&self) -> (GameState, Vec<EventRecord>) {
        let [p1, p2] = &self.rosters;
        GameState::new_with_simulation(p1, p2, self.seed, self.config)
    }
}

fn match_setup(
    game: u32,
    seed: u64,
    split: Split,
    pairs: &[Vec<Pair>; 2],
    mode_suite: ModeSuite,
) -> MatchSetup {
    let modes = mode_suite.modes();
    let mode_index = game as usize % modes.len();
    let round = game as usize / modes.len();
    let sweep = round / START_PHASES;
    let config = SimulationConfig {
        mode: modes[mode_index],
        initial_hour: (round % START_PHASES * 2) as u8,
    };
    // Preserve existing two-mode starts. Both scoring modes share a scenario so
    // a change of objective does not also change terrain, roster, or initiative.
    let slot = if config.mode == GameMode::Classic {
        0
    } else {
        1
    };
    let scenario = 2 * round as u64 + slot;
    let game_seed = matches::game_seed(seed, scenario, split == Split::HeldOut);
    let mut random = matches::Random(game_seed);
    // Rotate matchup pools and seat order for each mode across clock-phase sweeps.
    let pool = &pairs[(round + sweep) % pairs.len()];
    let pair = &pool[random.index(pool.len())];
    let swap_seats = !(round / pairs.len() + sweep / 2).is_multiple_of(2);
    MatchSetup {
        config,
        seed: game_seed,
        rosters: rosters(pair, swap_seats, &mut random),
    }
}

fn pair_pool(suite: Suite, split: Split) -> Vec<Pair> {
    matches::pairs(suite)
        .into_iter()
        .enumerate()
        .filter(|(index, pair)| pair.is_held_out(*index) == (split == Split::HeldOut))
        .map(|(_, pair)| pair)
        .collect()
}

fn rosters(pair: &Pair, swap_seats: bool, random: &mut matches::Random) -> [Vec<RosterEntry>; 2] {
    let mut rosters = [&pair.a, &pair.b].map(|roster| {
        let mut entries: Vec<_> = roster
            .iter()
            .map(|&kind| RosterEntry::new(kind, true))
            .collect();
        let rotate = random.index(entries.len());
        entries.rotate_left(rotate);
        entries
    });
    if swap_seats {
        rosters.swap(0, 1);
    }
    rosters
}

struct RecordedCommand {
    unit: String,
    expected_revision: u64,
    controller_epoch: u64,
    source: DecisionSource,
    command: Command,
    events: Vec<EventRecord>,
}

struct ReplayTranscript<'a> {
    setup: &'a MatchSetup,
    start: &'a GameState,
    initial_events: &'a [EventRecord],
    commands: Vec<RecordedCommand>,
    visibility_decisions: u64,
    hidden_mutations: u64,
}

impl<'a> ReplayTranscript<'a> {
    fn new(setup: &'a MatchSetup, start: &'a GameState, initial_events: &'a [EventRecord]) -> Self {
        Self {
            setup,
            start,
            initial_events,
            commands: Vec::new(),
            visibility_decisions: 0,
            hidden_mutations: 0,
        }
    }

    fn record(&mut self, actor: &Actor<'_>, command: &Command, events: Vec<EventRecord>) {
        self.commands.push(RecordedCommand {
            unit: actor.unit.to_owned(),
            expected_revision: actor.expected_revision,
            controller_epoch: actor.controller_epoch,
            source: actor.source,
            command: command.clone(),
            events,
        });
    }

    fn verify(&self, game: u32, decisions: u64, final_state: &GameState) -> Result<MatchReplay> {
        ensure!(
            self.commands.len() as u64 == decisions,
            "Classic replay divergence in game {game}: command count differs from decisions"
        );
        let (mut state, initial_events) = self.setup.start();
        ensure!(
            &state == self.start,
            "Classic replay divergence in game {game}: initial state differs"
        );
        ensure!(
            initial_events.as_slice() == self.initial_events,
            "Classic replay divergence in game {game}: initial events differ"
        );
        let mut commands_replayed = 0;
        let mut events_compared = initial_events.len() as u64;
        for (index, entry) in self.commands.iter().enumerate() {
            let actor = Actor {
                unit: &entry.unit,
                expected_revision: entry.expected_revision,
                controller_epoch: entry.controller_epoch,
                source: entry.source,
            };
            let step = state
                .apply(&RULESET_V4, &actor, &entry.command)
                .map_err(|reason| {
                    anyhow::anyhow!(
                    "Classic replay divergence in game {game}: command {index} was rejected ({})",
                    reason.message(),
                )
                })?;
            ensure!(
                step.events == entry.events,
                "Classic replay divergence in game {game}: events differ at command {index}"
            );
            commands_replayed += 1;
            events_compared += step.events.len() as u64;
            state = step.state;
        }
        ensure!(
            &state == final_state,
            "Classic replay divergence in game {game}: final state differs"
        );
        Ok(MatchReplay {
            commands_replayed,
            events_compared,
            final_state_sha256: state.canonical_hash(),
            visibility_decisions: self.visibility_decisions,
            hidden_mutations: self.hidden_mutations,
        })
    }
}

#[derive(Default)]
struct DecisionChecks<'a> {
    replay: Option<ReplayTranscript<'a>>,
    critic_for: Option<Team>,
    // GNN and Python workers report their own comparisons, once per decision.
    ranked_elsewhere: [bool; 2],
}

fn play(
    game: u32,
    config: SimulationConfig,
    mut state: GameState,
    transitions: &mut Option<&mut dyn Write>,
    mut timing: Option<(&mut DecisionTimes, Team)>,
    checks: DecisionChecks<'_>,
    mut choose: impl FnMut(
        Option<[f32; 16]>,
        &UnitObservation,
        &[PrimitiveCandidate],
        bool,
    ) -> Result<usize>,
) -> Result<PlayedGame> {
    let DecisionChecks {
        mut replay,
        critic_for,
        ranked_elsewhere,
    } = checks;
    let mut actions_this_turn = 0;
    let mut completed_turns = 0;
    let mut final_scores = [0; 2];
    let mut traversable_cells = 0;
    let mut decisions = 0;
    while state.status == SessionStatus::Active && completed_turns < MAX_UNIT_TURNS {
        let unit = state.active().context("active game has no actor")?;
        let observation = perspective::observe(&state, &unit.id).context("no actor observation")?;
        if decisions == 0 && config.mode == GameMode::Discovery {
            traversable_cells = u16::from(RULESET_V4.board_size).pow(2)
                - observation.board.structures.iter().flatten().count() as u16;
        }
        // Both clocks include identical candidate generation. The candidate
        // also pays for worker transport. Stop before applying either choice.
        let started = timing.as_ref().map(|_| Instant::now());
        let candidates = observed_policy::candidates(&observation);
        let forced = actions_this_turn >= observed_policy::MAX_ACTIONS_PER_TURN;
        let eligible = if forced {
            candidates
                .iter()
                .position(|entry| entry.command == Command::EndTurn)
                .map(|index| index..index + 1)
                .context("no End Turn candidate")?
        } else {
            0..candidates.len()
        };
        let choices = &candidates[eligible.clone()];
        // Only a training rollout can request privileged critic features.
        // Benchmark actors never receive an engine state reference.
        let critic =
            (critic_for == Some(observation.unit.team)).then(|| critic_state(&state, &observation));
        let selected = choose(critic, &observation, choices, forced)?;
        if let (Some(started), Some((times, candidate))) = (started, timing.as_mut()) {
            let slot = usize::from(observation.unit.team != *candidate);
            times.record(slot, started.elapsed());
        }
        let command = &choices
            .get(selected)
            .context("invalid policy choice")?
            .command;
        if let Some(replay) = replay.as_mut() {
            replay.hidden_mutations +=
                visibility::audit(game, &state, &observation, choices, forced)? as u64;
            replay.visibility_decisions += 1;
        }
        let selected = eligible.start + selected;
        let actor = Actor {
            unit: &unit.id,
            expected_revision: state.revision,
            controller_epoch: state.controller_epoch,
            source: DecisionSource::Fallback,
        };
        let step = state
            .apply(&RULESET_V4, &actor, command)
            .map_err(|reason| {
                anyhow::anyhow!(
                    "game {game}, turn {}, unit {}: {} was rejected ({})",
                    state.turn,
                    unit.id,
                    command.canonical(),
                    reason.message(),
                )
            })?;
        if !ranked_elsewhere[observation.unit.team.index()] && !forced {
            crate::telemetry::report(crate::bbk::decision::planner(
                config.mode,
                choices,
                selected,
            ));
        }
        let closed_turn = step.closed.is_some();
        let next_observation = perspective::observe(&step.state, &unit.id)
            .context("actor has no post-action observation")?;
        completed_turns = next_observation.board.completed_turns;
        final_scores = next_observation.board.scores;
        if let Some(writer) = transitions.as_deref_mut() {
            let transition = Transition {
                schema: TRANSITION_SCHEMA,
                planner_version: observed_policy::VERSION,
                game,
                mode: config.mode,
                starting_hour: config.initial_hour,
                turn: state.turn,
                observation: &observation,
                candidates: &candidates,
                selected,
                next_observation: &next_observation,
                closed_turn,
                outcome: step.state.outcome,
                truncated: step.state.status == SessionStatus::Active
                    && completed_turns >= MAX_UNIT_TURNS,
            };
            serde_json::to_writer(&mut *writer, &transition)?;
            writer.write_all(b"\n")?;
        }
        if let Some(replay) = replay.as_mut() {
            replay.record(&actor, command, step.events);
        }
        decisions += 1;
        actions_this_turn = if closed_turn {
            0
        } else {
            actions_this_turn + 1
        };
        state = step.state;
    }
    Ok(PlayedGame {
        outcome: state.outcome,
        decisions,
        completed_turns,
        scores: final_scores,
        traversable_cells,
        replay: replay
            .map(|replay| replay.verify(game, decisions, &state))
            .transpose()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_simulation_emits_repeatable_observation_only_transitions() {
        let mut first = Vec::new();
        let mut second = Vec::new();
        let games = GameMode::ALL.len() as u32;
        let first_report = simulate(games, 15, Split::Train, Some(&mut first)).unwrap();
        assert_eq!(
            first_report,
            simulate(games, 15, Split::Train, Some(&mut second)).unwrap()
        );
        assert_eq!(first, second);
        for mode in first_report.modes {
            assert_eq!(mode.episodes_by_start_phase[0], 1);
            assert!(mode.decisions > 0);
        }
        let first_line = first.split(|&byte| byte == b'\n').next().unwrap();
        let transition: serde_json::Value = serde_json::from_slice(first_line).unwrap();
        assert_eq!(transition["schema"], 1);
        assert!(transition["observation"]["board"]["visible_cells"].is_array());
        assert!(transition["observation"].get("event_seq").is_none());
        assert!(transition["observation"].get("rng").is_none());
        assert_eq!(
            transition["observation"]["unit"]["id"],
            transition["next_observation"]["unit"]["id"]
        );
    }

    #[test]
    fn neural_rows_remap_planner_labels_without_exposing_rank() {
        let mut transitions = Vec::new();
        let mut training = Vec::new();
        let games = GameMode::ALL.len() as u32;
        simulate(games, 42, Split::Train, Some(&mut transitions)).unwrap();
        write_neural_training(games, 42, ModeSuite::ClassicControl, &mut training).unwrap();

        let rows = |bytes: Vec<u8>| {
            bytes
                .split(|&byte| byte == b'\n')
                .filter(|line| !line.is_empty())
                .map(|line| serde_json::from_slice::<serde_json::Value>(line).unwrap())
                .collect::<Vec<_>>()
        };
        let transitions = rows(transitions);
        let training = rows(training);
        assert!(!training.is_empty());
        assert_eq!(training.len(), transitions.len());
        for (row, transition) in training.into_iter().zip(transitions) {
            assert_eq!(row["event"], "decision");
            assert_eq!(row["game"], transition["game"]);
            assert_eq!(row["observation"], transition["observation"]);

            let teacher = transition["selected"].as_u64().unwrap() as usize;
            let options = transition["candidates"].as_array().unwrap();
            let forced = row["forced"] == true;
            let mut order: Vec<_> = if forced {
                vec![teacher]
            } else {
                (0..options.len()).collect()
            };
            order.sort_by_cached_key(|&index| {
                let command: Command =
                    serde_json::from_value(options[index]["command"].clone()).unwrap();
                command.canonical()
            });
            let remapped = row["teacher"].as_u64().unwrap() as usize;
            assert_eq!(order[remapped], teacher);
            let actions = row["actions"].as_array().unwrap();
            assert_eq!(actions.len(), order.len());
            for action in actions {
                assert!(action.get("score").is_none());
                assert!(action.get("reason").is_none());
                assert!(action.get("posture").is_none());
                if action["kind"] == "end_turn" {
                    assert_eq!(action["ap_cost"], 0);
                }
            }
        }
    }

    #[test]
    fn paired_rollout_closes_each_game_after_its_neural_decisions() {
        let mut output = Vec::new();
        paired_games(
            MatchSchedule::new(2, 17319, ModeSuite::ClassicControl, false).unwrap(),
            Split::Train,
            Some(&mut output),
            None,
            PairedRun::Other,
            |game, _, observation, _, _, writer| {
                neural_benchmark::write_message(
                    writer.expect("rollout logger receives each neural decision"),
                    &serde_json::json!({
                        "event": "decision",
                        "game": game,
                        "mode": observation.board.mode,
                        "neural_seat": observation.unit.team,
                    }),
                )?;
                Ok(0)
            },
        )
        .unwrap();

        let mut games = 0;
        let mut decisions = 0;
        for line in output
            .split(|&byte| byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            let row: serde_json::Value = serde_json::from_slice(line).unwrap();
            assert_eq!(row["game"], games);
            assert_eq!(row["mode"], if games < 2 { "classic" } else { "control" });
            assert_eq!(row["neural_seat"], if games % 2 == 0 { "P1" } else { "P2" });
            if row["event"] == "outcome" {
                assert!(decisions > 0);
                assert!(row["result"].is_string());
                games += 1;
                decisions = 0;
            } else {
                assert_eq!(row["event"], "decision");
                decisions += 1;
            }
        }
        assert_eq!(games, 4);
        assert_eq!(decisions, 0);
    }

    #[test]
    fn classic_starts_are_identical_across_mode_suites() {
        for split in [Split::Train, Split::HeldOut] {
            let pools = [Suite::Calibration, Suite::Unequal].map(|suite| pair_pool(suite, split));
            for round in 0..2 * START_PHASES as u32 {
                let classic_control =
                    match_start(2 * round, 42, split, &pools, ModeSuite::ClassicControl);
                let classic_discovery =
                    match_start(2 * round, 42, split, &pools, ModeSuite::ClassicDiscovery);
                let all = match_start(3 * round, 42, split, &pools, ModeSuite::All);
                assert_eq!(classic_control, classic_discovery);
                assert_eq!(classic_control, all);
            }
        }
    }

    #[test]
    fn all_modes_have_swapped_seats_and_discovery_scores() {
        let results = paired_games(
            MatchSchedule::new(3, 42, ModeSuite::All, false).unwrap(),
            Split::HeldOut,
            None,
            None,
            PairedRun::BenchmarkNeural,
            |_, critic, _, _, _, _| {
                assert!(critic.is_none());
                Ok(0)
            },
        )
        .unwrap();
        assert_eq!(
            results
                .by_mode
                .iter()
                .map(|mode| mode.mode)
                .collect::<Vec<_>>(),
            [GameMode::Classic, GameMode::Control, GameMode::Discovery],
        );
        assert_eq!(results.matches.len(), 6);
        let classic_replay = results.classic_replay.as_ref().unwrap();
        assert_eq!(classic_replay.matches_checked, 2);
        assert_eq!(classic_replay.replay_divergences, 0);
        assert_eq!(classic_replay.visibility_divergences, 0);
        let mut classic_commands = 0;
        let mut classic_events = 0;
        let mut classic_hidden_mutations = 0;
        for (pair, games) in results.matches.chunks_exact(2).enumerate() {
            let mode = ModeSuite::All.modes()[pair];
            let timing = &results.evaluation.as_ref().unwrap().modes[pair];
            assert_eq!(timing.mode, mode);
            assert_eq!(
                timing.decisions.iter().sum::<usize>() as u64,
                games.iter().map(|game| game.decisions).sum::<u64>()
            );
            assert_eq!(games[0].traversable_cells, games[1].traversable_cells);
            assert_eq!(
                games[0].traversable_cells.is_some(),
                mode == GameMode::Discovery
            );
            assert_eq!(games[0].control_scores.is_some(), mode == GameMode::Control);
            assert_eq!([games[0].gnn_seat, games[1].gnn_seat], Team::BOTH);
            assert!(games.iter().all(|game| game.pair == pair as u32
                && game.mode == mode
                && game.objective_scores.is_some() == (mode == GameMode::Discovery)));
            for game in games {
                assert_eq!(game.replay.is_some(), mode == GameMode::Classic);
                if let Some(replay) = &game.replay {
                    assert_eq!(replay.commands_replayed, game.decisions);
                    assert_eq!(replay.visibility_decisions, game.decisions);
                    assert!(replay.events_compared > replay.commands_replayed);
                    assert_eq!(replay.final_state_sha256.len(), 64);
                    classic_commands += replay.commands_replayed;
                    classic_events += replay.events_compared;
                    classic_hidden_mutations += replay.hidden_mutations;
                }
            }
        }
        assert_eq!(classic_replay.commands_replayed, classic_commands);
        assert_eq!(classic_replay.events_compared, classic_events);
        assert_eq!(classic_replay.visibility_decisions, classic_commands);
        assert_eq!(classic_replay.hidden_mutations, classic_hidden_mutations);
    }

    #[test]
    fn classic_replay_rejects_divergent_commands_events_and_final_state() {
        let schedule = MatchSchedule::new(1, 42, ModeSuite::ClassicControl, false).unwrap();
        let pools = schedule.pools(Split::HeldOut);
        let setup = match_setup(
            0,
            schedule.seed,
            Split::HeldOut,
            &pools,
            schedule.mode_suite,
        );
        let (start, initial_events) = setup.start();
        let mut transcript = ReplayTranscript::new(&setup, &start, &initial_events);
        let actor = Actor {
            unit: &start.active().unwrap().id,
            expected_revision: start.revision,
            controller_epoch: start.controller_epoch,
            source: DecisionSource::Fallback,
        };
        let command = Command::EndTurn;
        let step = start.apply(&RULESET_V4, &actor, &command).unwrap();
        let events_compared = (initial_events.len() + step.events.len()) as u64;
        let final_state = step.state;
        transcript.record(&actor, &command, step.events);

        let replay = transcript.verify(0, 1, &final_state).unwrap();
        assert_eq!(replay.commands_replayed, 1);
        assert_eq!(replay.events_compared, events_compared);
        assert_eq!(replay.final_state_sha256, final_state.canonical_hash());

        let rejection = |transcript: &ReplayTranscript<'_>, decisions, end: &GameState| {
            transcript
                .verify(0, decisions, end)
                .unwrap_err()
                .to_string()
        };
        assert!(rejection(&transcript, 2, &final_state).contains("command count"));
        assert!(rejection(&transcript, 1, &start).contains("final state differs"));
        transcript.initial_events = &[];
        assert!(rejection(&transcript, 1, &final_state).contains("initial events differ"));
        transcript.initial_events = &initial_events;

        transcript.commands[0].events[0].seq += 1;
        assert!(rejection(&transcript, 1, &final_state).contains("events differ at command 0"));
        transcript.commands[0].events[0].seq -= 1;

        transcript.commands[0].command = Command::Attack {
            target: "missing-target".to_owned(),
        };
        assert!(rejection(&transcript, 1, &final_state).contains("command 0 was rejected"));
    }

    #[test]
    fn squads_balance_both_sizes_per_mode_on_disjoint_rosters() {
        assert!(MatchSchedule::new(3, 42, ModeSuite::All, true).is_err());
        let schedule = MatchSchedule::new(6, 42, ModeSuite::All, true).unwrap();
        let train = schedule.pools(Split::Train);
        let held_out = schedule.pools(Split::HeldOut);
        for (pool_index, (training, evaluation)) in train.iter().zip(&held_out).enumerate() {
            assert!(!training.is_empty() && !evaluation.is_empty());
            for pair in training.iter().chain(evaluation) {
                assert_eq!([pair.a.len(), pair.b.len()], [2 + pool_index; 2]);
            }
            assert!(!training.iter().any(|pair| evaluation.contains(pair)));
        }
        for (split, pools) in [(Split::Train, train), (Split::HeldOut, held_out)] {
            for pair in 0..6 {
                let (config, start) = match_start(pair, 42, split, &pools, ModeSuite::All);
                let size = 2 + pair as usize / 3;
                assert_eq!(config.mode, ModeSuite::All.modes()[pair as usize % 3]);
                assert_eq!(start.order.map(|roster| roster.len()), [size; 2]);
            }
        }
    }

    #[test]
    fn critic_sees_hidden_health_that_the_actor_request_cannot_see() {
        let schedule = MatchSchedule::new(6, 42, ModeSuite::All, true).unwrap();
        let pools = schedule.pools(Split::Train);
        let (_, mut state) = match_start(0, 42, Split::Train, &pools, ModeSuite::All);
        let observer = state.active().unwrap().id.clone();
        let before = perspective::observe(&state, &observer).unwrap();
        let critic_before = critic_state(&state, &before);
        let enemy = state
            .units
            .iter_mut()
            .find(|unit| {
                unit.team != before.unit.team && !before.units.iter().any(|view| view.id == unit.id)
            })
            .expect("an enemy unit starts outside the acting unit's vision");
        enemy.health -= 1;
        let after = perspective::observe(&state, &observer).unwrap();
        let critic_after = critic_state(&state, &after);
        assert_eq!(before, after);
        assert_eq!(critic_before[..8], critic_after[..8]);
        assert!(critic_after[9] < critic_before[9]);
        assert!(critic_before
            .iter()
            .chain(&critic_after)
            .all(|value| (0.0..=1.0).contains(value)));
    }
}
