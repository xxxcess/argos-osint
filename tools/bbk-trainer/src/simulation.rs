//! Bounded, reproducible V4 episodes recorded from each acting unit's perspective.

use std::io::Write;

use anyhow::Context as _;
use anyhow::Result;
use clap::ValueEnum;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::DecisionSource;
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
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum MatchResult {
    GnnWin,
    PlannerWin,
    Draw,
    Truncated,
}

#[derive(Serialize)]
struct MatchRecord {
    pair: u32,
    mode: GameMode,
    starting_hour: u8,
    gnn_seat: Team,
    result: MatchResult,
    completed_turns: u32,
    /// Exact Discovery coverage, indexed by team as [P1, P2].
    #[serde(skip_serializing_if = "Option::is_none")]
    objective_scores: Option<[u16; 2]>,
}

#[derive(Serialize)]
struct RolloutOutcome<'a> {
    event: &'static str,
    game: u32,
    mode: GameMode,
    neural_seat: Team,
    result: &'a MatchResult,
}

#[derive(Serialize)]
struct MatchTotals {
    mode: GameMode,
    gnn_wins: u32,
    planner_wins: u32,
    draws: u32,
    truncated: u32,
}

impl MatchTotals {
    fn new(mode: GameMode) -> Self {
        Self {
            mode,
            gnn_wins: 0,
            planner_wins: 0,
            draws: 0,
            truncated: 0,
        }
    }

    fn record(&mut self, result: &MatchResult) {
        match result {
            MatchResult::GnnWin => self.gnn_wins += 1,
            MatchResult::PlannerWin => self.planner_wins += 1,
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
    planner_version: u16,
    seed: u64,
    inference: InferenceStats,
    #[serde(flatten)]
    results: PairedResults,
}

#[derive(Serialize)]
struct PairedResults {
    held_out_pairs: u32,
    by_mode: Vec<MatchTotals>,
    matches: Vec<MatchRecord>,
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
        let played = play(game, config, state, &mut transitions, |_, _, _| Ok(0))?;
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
        held_out_pairs,
        seed,
        Split::HeldOut,
        ModeSuite::ClassicControl,
        None,
        |_, observation, candidates, _, _| policy.choose(observation, candidates),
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
    held_out_pairs: u32,
    seed: u64,
    mode_suite: ModeSuite,
    variant: Variant,
    mut worker: Worker,
) -> Result<NeuralBenchmarkReport> {
    let results = paired_games(
        held_out_pairs,
        seed,
        Split::HeldOut,
        mode_suite,
        None,
        |game, observation, candidates, forced, _| {
            worker.choose(game, observation, candidates, forced, None)
        },
    )?;
    let inference = worker.finish()?;
    Ok(NeuralBenchmarkReport {
        variant,
        ruleset: RULESET_V4.version,
        planner_version: observed_policy::VERSION,
        seed,
        inference,
        results,
    })
}

pub(crate) fn write_neural_rollout(
    pairs: u32,
    seed: u64,
    mode_suite: ModeSuite,
    mut worker: Worker,
    output: &mut dyn Write,
) -> Result<()> {
    paired_games(
        pairs,
        seed,
        Split::Train,
        mode_suite,
        Some(&mut *output),
        |game, observation, candidates, forced, rollout| {
            worker.choose(game, observation, candidates, forced, rollout)
        },
    )?;
    worker.finish()?;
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
            |observation, candidates, forced| {
                observe(game, observation, candidates, forced)?;
                Ok(0)
            },
        )?;
    }
    Ok(())
}

fn paired_games(
    pairs: u32,
    seed: u64,
    split: Split,
    mode_suite: ModeSuite,
    mut rollout: Option<&mut dyn Write>,
    mut choose: impl FnMut(
        u32,
        &UnitObservation,
        &[PrimitiveCandidate],
        bool,
        Option<&mut dyn Write>,
    ) -> Result<usize>,
) -> Result<PairedResults> {
    let modes = mode_suite.modes();
    let mut report = PairedResults {
        held_out_pairs: pairs,
        by_mode: modes.iter().copied().map(MatchTotals::new).collect(),
        matches: Vec::with_capacity(2 * pairs as usize),
    };
    let pools = [Suite::Calibration, Suite::Unequal].map(|suite| pair_pool(suite, split));
    for pair in 0..pairs {
        let (config, start) = match_start(pair, seed, split, &pools, mode_suite);
        for gnn_seat in Team::BOTH {
            let game_index = 2 * pair + gnn_seat.index() as u32;
            let game = play(
                game_index,
                config,
                start.clone(),
                &mut None,
                |observation, candidates, forced| {
                    if observation.unit.team == gnn_seat {
                        let output = rollout
                            .as_mut()
                            .map(|writer| &mut **writer as &mut dyn Write);
                        choose(game_index, observation, candidates, forced, output)
                    } else {
                        Ok(0)
                    }
                },
            )?;
            let result = match game.outcome {
                Some(Outcome::Winner { team }) if team == gnn_seat => MatchResult::GnnWin,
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
                    },
                )?;
            }
            report.by_mode[pair as usize % modes.len()].record(&result);
            report.matches.push(MatchRecord {
                pair,
                mode: config.mode,
                starting_hour: config.initial_hour,
                gnn_seat,
                result,
                completed_turns: game.completed_turns,
                objective_scores: (config.mode == GameMode::Discovery).then_some(game.scores),
            });
        }
    }
    Ok(report)
}

fn match_start(
    game: u32,
    seed: u64,
    split: Split,
    pairs: &[Vec<Pair>; 2],
    mode_suite: ModeSuite,
) -> (SimulationConfig, GameState) {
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
    let [p1, p2] = rosters(pair, swap_seats, &mut random);
    let state = GameState::new_with_simulation(&p1, &p2, game_seed, config).0;
    (config, state)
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

fn play(
    game: u32,
    config: SimulationConfig,
    mut state: GameState,
    transitions: &mut Option<&mut dyn Write>,
    mut choose: impl FnMut(&UnitObservation, &[PrimitiveCandidate], bool) -> Result<usize>,
) -> Result<PlayedGame> {
    let mut actions_this_turn = 0;
    let mut completed_turns = 0;
    let mut final_scores = [0; 2];
    let mut decisions = 0;
    while state.status == SessionStatus::Active && completed_turns < MAX_UNIT_TURNS {
        let unit = state.active().context("active game has no actor")?;
        let observation = perspective::observe(&state, &unit.id).context("no actor observation")?;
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
        let selected = choose(&observation, choices, forced)?;
        let command = &choices
            .get(selected)
            .context("invalid policy choice")?
            .command;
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
            2,
            17319,
            Split::Train,
            ModeSuite::ClassicControl,
            Some(&mut output),
            |game, observation, _, _, writer| {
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
            3,
            42,
            Split::HeldOut,
            ModeSuite::All,
            None,
            |_, _, _, _, _| Ok(0),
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
        for (pair, games) in results.matches.chunks_exact(2).enumerate() {
            let mode = ModeSuite::All.modes()[pair];
            assert_eq!([games[0].gnn_seat, games[1].gnn_seat], Team::BOTH);
            assert!(games.iter().all(|game| game.pair == pair as u32
                && game.mode == mode
                && game.objective_scores.is_some() == (mode == GameMode::Discovery)));
        }
    }
}
