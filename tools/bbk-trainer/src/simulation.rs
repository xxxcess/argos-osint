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
use crate::matches;
use crate::matches::Pair;
use crate::matches::Suite;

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
        let mode_index = game as usize % GameMode::ALL.len();
        let round = game as usize / GameMode::ALL.len();
        let sweep = round / START_PHASES;
        let config = SimulationConfig {
            mode: GameMode::ALL[mode_index],
            initial_hour: (round % START_PHASES * 2) as u8,
        };
        let game_seed = matches::game_seed(seed, u64::from(game), split == Split::HeldOut);
        let mut random = matches::Random(game_seed);
        // Rotate matchup pools and seat order for each mode across clock-phase sweeps.
        let pool = &pairs[(round + sweep) % pairs.len()];
        let pair = &pool[random.index(pool.len())];
        let swap_seats = !(round / pairs.len() + sweep / 2).is_multiple_of(2);
        let [p1, p2] = rosters(pair, swap_seats, &mut random);
        let state = GameState::new_with_simulation(&p1, &p2, game_seed, config).0;
        play(
            game,
            config,
            state,
            &mut report.modes[mode_index],
            &mut transitions,
        )?;
    }
    Ok(report)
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
    report: &mut ModeResults,
    transitions: &mut Option<&mut dyn Write>,
) -> Result<()> {
    report.episodes_by_start_phase[usize::from(config.initial_hour / 2)] += 1;
    let mut actions_this_turn = 0;
    let mut completed_turns = 0;
    let mut final_scores = [0; 2];
    while state.status == SessionStatus::Active && completed_turns < MAX_UNIT_TURNS {
        let unit = state.active().context("active game has no actor")?;
        let observation = perspective::observe(&state, &unit.id).context("no actor observation")?;
        let candidates = observed_policy::candidates(&observation);
        let selected = if actions_this_turn >= observed_policy::MAX_ACTIONS_PER_TURN {
            candidates
                .iter()
                .position(|entry| entry.command == Command::EndTurn)
                .context("no End Turn candidate")?
        } else {
            0
        };
        let command = &candidates[selected].command;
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
        report.decisions += 1;
        actions_this_turn = if closed_turn {
            0
        } else {
            actions_this_turn + 1
        };
        state = step.state;
    }
    report.completed_turns += u64::from(completed_turns);
    for team in Team::BOTH {
        report.objective_scores[team.index()] += u64::from(final_scores[team.index()]);
    }
    match state.outcome {
        Some(Outcome::Winner { team }) => report.wins_by_team[team.index()] += 1,
        Some(Outcome::Draw) => report.draws += 1,
        None => report.truncated += 1,
    }
    Ok(())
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
}
