//! Read only the bounded, user-selected output of `bbk-trainer benchmark-neural`.
//! Recalculate outcomes from the paired records instead of trusting summary fields.

use std::path::Path;

use fleetworks_contracts::bbk::GameMode;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::RULESET_V4;
use serde::Deserialize;
use tokio::io::AsyncReadExt;

use super::index;

const LIMIT: u64 = 4 * 1024 * 1024;
const INVALID: &str = "Choose a V4 benchmark-neural JSON report against the planner.";
const UNPAIRED: &str =
    "The seat order or starting conditions differ. Import complete mirrored pairs.";
const READ_ERROR: &str = "Cannot read this file. Choose an accessible local JSON file.";
const TOO_LARGE: &str = "Choose a report up to 4 MiB and 4,096 pairs.";

#[derive(Deserialize)]
struct Input {
    variant: String,
    ruleset: u16,
    planner_version: u16,
    seed: u64,
    held_out_pairs: u32,
    inference: Inference,
    matches: Vec<Game>,
    evaluation: Option<Evaluation>,
    source: Option<String>,
    checkpoint_sha256: Option<String>,
    model_pack_manifest_sha256: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Evaluation {
    pub(super) max_unit_turns: u32,
    pub(super) max_actions_per_unit_turn: u32,
    strict_choices: bool,
    pub(super) modes: Vec<Timing>,
}

#[derive(Deserialize)]
pub(super) struct Timing {
    pub(super) mode: GameMode,
    pub(super) decisions: [u64; 2],
    pub(super) p95_decision_us: [u64; 2],
}

#[derive(Deserialize)]
pub(super) struct Inference {
    pub(super) decisions: u64,
    pub(super) p50_round_trip_us: u64,
    pub(super) p95_round_trip_us: u64,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    GnnWin,
    PlannerWin,
    Draw,
    Truncated,
}

#[derive(Deserialize)]
struct Game {
    pair: u32,
    start_sha256: String,
    mode: GameMode,
    starting_hour: u8,
    gnn_seat: Team,
    result: Outcome,
    squad_size: Option<usize>,
    completed_turns: u32,
    decisions: u64,
    objective_scores: Option<[u16; 2]>,
    control_scores: Option<[u16; 2]>,
    traversable_cells: Option<u16>,
}

#[derive(Default)]
pub(super) struct Totals {
    pub(super) pairs: u32,
    pub(super) wins: [u32; 2],
    pub(super) draws: u32,
    pub(super) truncated: u32,
    pub(super) turns: u64,
    pub(super) decisions: u64,
    pub(super) scores: [u64; 2],
    pub(super) opportunities: u64,
}

impl Totals {
    fn record(&mut self, game: &Game, evaluation: Option<&Evaluation>) -> Result<(), &'static str> {
        if game.decisions == 0
            || game.decisions > 1_000_000
            || game.decisions < u64::from(game.completed_turns)
            || game.control_scores.is_some()
                != (evaluation.is_some() && game.mode == GameMode::Control)
            || game.traversable_cells.is_some()
                != (evaluation.is_some() && game.mode == GameMode::Discovery)
            || evaluation.is_some_and(|e| {
                game.completed_turns > e.max_unit_turns
                    || game.decisions
                        > (u64::from(game.completed_turns) + 1)
                            * (u64::from(e.max_actions_per_unit_turn) + 1)
            })
            || game.objective_scores.is_some() != (game.mode == GameMode::Discovery)
        {
            return Err(INVALID);
        }
        self.turns += u64::from(game.completed_turns);
        self.decisions += game.decisions;
        match game.result {
            Outcome::GnnWin => self.wins[0] += 1,
            Outcome::PlannerWin => self.wins[1] += 1,
            Outcome::Draw => self.draws += 1,
            Outcome::Truncated => self.truncated += 1,
        }
        if let Some(scores) = game.objective_scores.or(game.control_scores) {
            let board = u16::from(RULESET_V4.board_size).pow(2);
            let limit = if game.mode == GameMode::Control {
                let rounds = game.completed_turns / 2;
                if u32::from(scores[0]) + u32::from(scores[1]) > rounds {
                    return Err(INVALID);
                }
                rounds
            } else {
                let cells = game.traversable_cells.unwrap_or(board);
                if cells == 0 || cells > board || scores.iter().any(|&score| score > cells) {
                    return Err(INVALID);
                }
                u32::from(cells)
            };
            if game.result != Outcome::Truncated {
                self.scores[0] += u64::from(scores[game.gnn_seat.index()]);
                self.scores[1] += u64::from(scores[game.gnn_seat.other().index()]);
                if evaluation.is_some() {
                    self.opportunities += u64::from(limit);
                }
            }
        }
        Ok(())
    }

    pub(super) fn finished(&self) -> u32 {
        self.wins.iter().sum::<u32>() + self.draws
    }
}

pub(super) struct Report {
    pub(super) candidate: String,
    pub(super) planner: u16,
    pub(super) seed: u64,
    pub(super) inference: Inference,
    pub(super) evaluation: Option<Evaluation>,
    pub(super) totals: [Totals; 3],
    pub(super) provenance: String,
    pub(super) squads: bool,
}

fn digest(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn parse(bytes: &[u8]) -> Result<Report, &'static str> {
    let data: Input = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if data.held_out_pairs > 4096 {
        return Err(TOO_LARGE);
    }
    if data.ruleset != RULESET_V4.version
        || data.planner_version == 0
        || !matches!(
            data.variant.as_str(),
            "cnn-gnn" | "cnn-gnn-gru" | "cnn-gnn-tcn" | "cnn-gnn-gru-tcn"
        )
        || data.inference.p50_round_trip_us > data.inference.p95_round_trip_us
        || data.inference.decisions == 0
    {
        return Err(INVALID);
    }
    if data.held_out_pairs == 0 || data.matches.len() != data.held_out_pairs as usize * 2 {
        return Err(UNPAIRED);
    }
    let (candidate, provenance) = match (
        data.source,
        data.checkpoint_sha256,
        data.model_pack_manifest_sha256,
    ) {
        (Some(source), Some(checkpoint), Some(manifest))
            if digest(&source, 40)
                && digest(&checkpoint, 64)
                && digest(&manifest, 64)
                && data.variant == "cnn-gnn-gru-tcn" =>
        {
            (
                "Fleetworks MoE".to_owned(),
                format!(
                    "Reported source {} · checkpoint {} · pack {}",
                    &source[..12],
                    &checkpoint[..12],
                    &manifest[..12]
                ),
            )
        }
        (None, None, None) => (data.variant, "Checkpoint and source unreported".to_owned()),
        _ => return Err("Incomplete model provenance. Select the original benchmark report."),
    };
    let squads = data.matches[0].squad_size.is_some();
    let mut totals: [Totals; 3] = Default::default();
    for (pair, games) in data.matches.chunks_exact(2).enumerate() {
        let (a, b) = (&games[0], &games[1]);
        if a.pair as usize != pair
            || a.pair != b.pair
            || a.mode != b.mode
            || a.gnn_seat != Team::P1
            || b.gnn_seat != Team::P2
            || !digest(&a.start_sha256, 64)
            || a.start_sha256 != b.start_sha256
            || a.starting_hour != b.starting_hour
            || a.starting_hour >= 24
            || !a.starting_hour.is_multiple_of(2)
            || a.traversable_cells != b.traversable_cells
            || a.squad_size != b.squad_size
            || a.squad_size.is_some() != squads
            || !matches!(a.squad_size, None | Some(2 | 3))
        {
            return Err(UNPAIRED);
        }
        let total = &mut totals[index(a.mode)];
        total.pairs += 1;
        total.record(a, data.evaluation.as_ref())?;
        total.record(b, data.evaluation.as_ref())?;
    }
    if data.inference.decisions > totals.iter().map(|t| t.decisions).sum::<u64>() {
        return Err(INVALID);
    }
    if let Some(e) = &data.evaluation {
        validate_timing(e, &totals, data.inference.decisions)?;
    }
    Ok(Report {
        evaluation: data.evaluation,
        candidate,
        planner: data.planner_version,
        seed: data.seed,
        inference: data.inference,
        totals,
        provenance,
        squads,
    })
}

fn validate_timing(
    e: &Evaluation,
    totals: &[Totals; 3],
    expected: u64,
) -> Result<(), &'static str> {
    if !e.strict_choices || e.max_actions_per_unit_turn == 0 || e.max_unit_turns == 0 {
        return Err(INVALID);
    }
    let mut seen = [false; 3];
    let mut decisions = 0;
    for timing in &e.modes {
        let slot = index(timing.mode);
        let [candidate, planner] = timing.decisions;
        if seen[slot] || candidate.checked_add(planner) != Some(totals[slot].decisions) {
            return Err(INVALID);
        }
        seen[slot] = true;
        decisions += candidate;
    }
    if decisions != expected
        || totals
            .iter()
            .zip(seen)
            .any(|(t, seen)| t.pairs > 0 && !seen)
    {
        return Err(INVALID);
    }
    Ok(())
}

pub(super) async fn read(path: &Path) -> Result<Report, &'static str> {
    let file = tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .await
        .map_err(|_| READ_ERROR)?;
    let metadata = file.metadata().await.map_err(|_| READ_ERROR)?;
    if !metadata.is_file() {
        return Err(READ_ERROR);
    }
    if metadata.len() > LIMIT {
        return Err(TOO_LARGE);
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| READ_ERROR)?;
    if bytes.len() as u64 > LIMIT {
        return Err(TOO_LARGE);
    }
    parse(&bytes)
}

/// Available only through the native fixture router. Always labeled in the view.
pub(super) fn fixture() -> Report {
    Report {
        candidate: "Fleetworks MoE".to_owned(),
        planner: 1,
        seed: 79013,
        inference: Inference {
            decisions: 1620,
            p50_round_trip_us: 3200,
            p95_round_trip_us: 11000,
        },
        evaluation: Some(Evaluation {
            max_unit_turns: 300,
            max_actions_per_unit_turn: 12,
            strict_choices: true,
            modes: super::OBJECTIVES
                .into_iter()
                .map(|mode| Timing {
                    mode,
                    decisions: [540, 560],
                    p95_decision_us: [12000, 810],
                })
                .collect(),
        }),
        totals: super::OBJECTIVES.map(|mode| {
            let (scores, opportunities) = match mode {
                GameMode::Classic => ([0, 0], 0),
                GameMode::Discovery => ([1420, 1290], 1920),
                GameMode::Control => ([106, 115], 260),
            };
            Totals {
                pairs: 6,
                wins: [6, 5],
                draws: 1,
                truncated: 0,
                turns: 520,
                decisions: 1100,
                scores,
                opportunities,
            }
        }),
        provenance: "Synthetic example".into(),
        squads: false,
    }
}
