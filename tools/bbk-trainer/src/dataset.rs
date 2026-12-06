//! Compact streamed episodes containing only public feature rows and search labels.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::io::Read;
use std::io::Write;
use std::path::Path;

use anyhow::Result;
use clap::ValueEnum;
use fleetworks_contracts::bbk::Outcome;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::UnitKind;
use fleetworks_contracts::bbk::RULESET_V3;
use rayon::prelude::IntoParallelIterator as _;
use rayon::prelude::ParallelIterator as _;
use serde::Deserialize;
use serde::Serialize;

use crate::bbk::autopilot::PLANNER_VERSION;
use crate::bbk::policy::Policy;
use crate::bbk::policy::FEATURE_SCHEMA_VERSION;
use crate::bbk::policy::INPUTS;
use crate::bbk::search::SearchConfig;
use crate::matches;
use crate::matches::Contestant;
use crate::matches::Decision;
use crate::matches::Mode;
use crate::matches::Pair;
use crate::matches::Played;
use crate::matches::Scenario;
use crate::matches::Suite;
use crate::matches::Trial;

const MAGIC: &[u8; 8] = b"BBKDATA1";
const MAX_GROUPS: u32 = 3600;
const MAX_CANDIDATES: usize = 64;
const MAX_HEADER: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Split {
    Train,
    HeldOut,
}

#[derive(Clone, Copy, Serialize)]
pub(crate) struct Generation {
    pub split: Split,
    pub games: u32,
    pub rollouts: u16,
    pub horizon: u8,
    pub jobs: u8,
    pub seed: u64,
}

#[derive(Serialize, Deserialize)]
struct Header {
    ruleset: u16,
    planner: u16,
    feature_schema: u16,
    input_features: u16,
    split: Split,
    games: u32,
    rollouts: u16,
    horizon: u8,
    base_seed: u64,
    checkpoint_sha256: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct GameHeader {
    game: u32,
    seed: u64,
    rosters: [Vec<UnitKind>; 2],
    initial_team: Team,
    scenario: Scenario,
    groups: u32,
    turns: u32,
    outcome: Option<Outcome>,
}

#[derive(Serialize)]
pub(crate) struct Receipt {
    configuration: Generation,
    ruleset: u16,
    feature_schema: u16,
    planner: u16,
    games_by_scenario: BTreeMap<Scenario, u32>,
    decisions_by_team: [u64; 2],
    decisions_by_outcome: [u64; 4],
    candidates: u64,
}

pub(crate) fn generate(
    path: &Path,
    options: Generation,
    checkpoint: Option<&Policy>,
) -> Result<Receipt> {
    let pairs: Vec<Pair> = matches::pairs(Suite::Calibration)
        .into_iter()
        .enumerate()
        .filter_map(|(index, pair)| {
            (pair.is_held_out(index) == (options.split == Split::HeldOut)).then_some(pair)
        })
        .collect();
    let pool = matches::pool(options.jobs)?;
    let header = Header {
        ruleset: RULESET_V3.version,
        planner: PLANNER_VERSION,
        feature_schema: FEATURE_SCHEMA_VERSION,
        input_features: INPUTS as u16,
        split: options.split,
        games: options.games,
        rollouts: options.rollouts,
        horizon: options.horizon,
        base_seed: options.seed,
        checkpoint_sha256: checkpoint.map(crate::report::checksum),
    };
    let mut receipt = Receipt {
        configuration: options,
        ruleset: header.ruleset,
        feature_schema: header.feature_schema,
        planner: header.planner,
        games_by_scenario: BTreeMap::new(),
        decisions_by_team: [0; 2],
        decisions_by_outcome: [0; 4],
        candidates: 0,
    };
    crate::write_file(path, |writer| {
        writer.write_all(MAGIC)?;
        write_header(writer, &header)?;
        let window = u32::from(options.jobs);
        for start in (0..options.games).step_by(usize::from(options.jobs)) {
            let end = (start + window).min(options.games);
            let episodes = pool.install(|| {
                (start..end)
                    .into_par_iter()
                    .map(|game| generate_game(game, options, &pairs, checkpoint))
                    .collect::<Result<Vec<_>>>()
            })?;
            for (game, played) in episodes {
                *receipt.games_by_scenario.entry(game.scenario).or_default() += 1;
                write_header(writer, &game)?;
                for decision in played.decisions {
                    let outcome_index = match game.outcome {
                        Some(Outcome::Winner { team }) if team == decision.team => 0,
                        Some(Outcome::Winner { .. }) => 1,
                        Some(Outcome::Draw) => 2,
                        None => 3,
                    };
                    receipt.decisions_by_outcome[outcome_index] += 1;
                    receipt.decisions_by_team[decision.team.index()] += 1;
                    receipt.candidates += decision.rows.len() as u64;
                    write_decision(writer, &decision)?;
                }
            }
            if end == options.games || end.is_multiple_of(1000) {
                eprintln!(
                    "Generated {end}/{} {:?} games.",
                    options.games, options.split
                );
            }
        }
        Ok(())
    })?;
    Ok(receipt)
}

fn generate_game(
    game: u32,
    options: Generation,
    pairs: &[Pair],
    checkpoint: Option<&Policy>,
) -> Result<(GameHeader, Played)> {
    let held_out = options.split == Split::HeldOut;
    let seed = matches::game_seed(options.seed, u64::from(game), held_out);
    let mut random = matches::Random(seed);
    let scenario = if !held_out && game.is_multiple_of(3) {
        Scenario::STRESS[(game / 3) as usize % Scenario::STRESS.len()]
    } else {
        Scenario::Open
    };
    let (rosters, first, mode) = if scenario == Scenario::Open {
        let pair = &pairs[random.index(pairs.len())];
        let mut rosters = [pair.a.clone(), pair.b.clone()];
        if random.index(2) == 1 {
            rosters.swap(0, 1);
        }
        let first = Team::BOTH[random.index(2)];
        (rosters, first, Mode::Varied)
    } else {
        (scenario.rosters(), Team::P1, Mode::Canonical)
    };
    let side_a = if matches!(scenario, Scenario::AlliedDeath | Scenario::Overlap) {
        Contestant::Sacrifice
    } else if game % 4 == 1 {
        Contestant::Random
    } else {
        checkpoint
            .filter(|_| !held_out && game % 4 == 2)
            .map_or(Contestant::Teacher, Contestant::Neural)
    };
    let side_b = if game % 4 == 3 {
        Contestant::Offensive
    } else {
        Contestant::Teacher
    };
    let trial = Trial {
        rosters,
        seed,
        first,
        mode,
        scenario,
    };
    let played = matches::play(
        &RULESET_V3,
        &trial,
        [side_a, side_b],
        Some(SearchConfig {
            rollouts: options.rollouts,
            max_turns: options.horizon,
        }),
    )?;
    let header = GameHeader {
        game,
        seed,
        initial_team: played.first,
        rosters: trial.rosters,
        scenario,
        groups: u32::try_from(played.decisions.len())?,
        turns: played.turns,
        outcome: played.outcome,
    };
    Ok((header, played))
}

fn write_header(writer: &mut impl Write, header: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(header)?;
    anyhow::ensure!(
        bytes.len() <= MAX_HEADER,
        "BBK dataset header exceeded its size limit"
    );
    writer.write_all(&(bytes.len() as u32).to_le_bytes())?;
    writer.write_all(&bytes)?;
    Ok(())
}

fn write_decision(writer: &mut impl Write, decision: &Decision) -> Result<()> {
    anyhow::ensure!(
        (1..=MAX_CANDIDATES).contains(&decision.rows.len()),
        "invalid candidate count"
    );
    writer.write_all(&decision.turn.to_le_bytes())?;
    writer.write_all(&[
        decision.team.index() as u8,
        decision.selected as u8,
        decision.rows.len() as u8,
    ])?;
    let mut bytes = Vec::with_capacity(5 + INPUTS * 4);
    for row in &decision.rows {
        bytes.clear();
        bytes.push(row.rank as u8);
        bytes.extend_from_slice(&row.score.to_le_bytes());
        for feature in row.features {
            bytes.extend_from_slice(&feature.to_le_bytes());
        }
        writer.write_all(&bytes)?;
    }
    Ok(())
}

pub(crate) struct BatchGroup {
    pub features: Vec<f32>,
    pub scores: Vec<f32>,
}

pub(crate) struct DataReader {
    reader: BufReader<File>,
    header: Header,
    next_game: u32,
    groups_left: u32,
    finished: bool,
}

impl DataReader {
    pub(crate) fn open(path: &Path, split: Split) -> Result<Self> {
        let mut reader = BufReader::new(File::open(path)?);
        let mut magic = [0; MAGIC.len()];
        reader.read_exact(&mut magic)?;
        anyhow::ensure!(&magic == MAGIC, "unsupported BBK dataset format");
        let header: Header = read_header(&mut reader)?;
        anyhow::ensure!(
            header.ruleset == RULESET_V3.version
                && header.planner == PLANNER_VERSION
                && header.feature_schema == FEATURE_SCHEMA_VERSION
                && usize::from(header.input_features) == INPUTS
                && header.split == split
                && (1..=100_000).contains(&header.games),
            "dataset ruleset, feature schema, planner or split mismatch"
        );
        Ok(Self {
            reader,
            header,
            next_game: 0,
            groups_left: 0,
            finished: false,
        })
    }

    pub(crate) fn next_group(&mut self) -> Result<Option<BatchGroup>> {
        if self.finished {
            return Ok(None);
        }
        while self.groups_left == 0 {
            if self.next_game == self.header.games {
                anyhow::ensure!(
                    self.reader.read(&mut [0])? == 0,
                    "unexpected data after the last game"
                );
                self.finished = true;
                return Ok(None);
            }
            let next: GameHeader = read_header(&mut self.reader)?;
            anyhow::ensure!(
                next.game == self.next_game
                    && next.groups <= MAX_GROUPS
                    && (next.seed >> 63 == 1) == (self.header.split == Split::HeldOut),
                "invalid BBK game header or seed split"
            );
            self.next_game += 1;
            self.groups_left = next.groups;
        }
        let mut decision_header = [0; 7];
        self.reader.read_exact(&mut decision_header)?;
        let count = usize::from(decision_header[6]);
        anyhow::ensure!(
            (1..=MAX_CANDIDATES).contains(&count)
                && decision_header[4] <= 1
                && usize::from(decision_header[5]) < count,
            "invalid candidate group"
        );
        let mut features = Vec::with_capacity(count * INPUTS);
        let mut scores = Vec::with_capacity(count);
        let mut ranks = [false; MAX_CANDIDATES];
        let mut bytes = [0; 5 + INPUTS * 4];
        for _ in 0..count {
            self.reader.read_exact(&mut bytes)?;
            let rank = usize::from(bytes[0]);
            anyhow::ensure!(rank < count && !ranks[rank], "invalid candidate rank");
            ranks[rank] = true;
            let score = as_float(&bytes[1..5]);
            anyhow::ensure!(score.is_finite(), "invalid teacher score");
            scores.push(score);
            for chunk in bytes[5..].chunks_exact(4) {
                let feature = as_float(chunk);
                anyhow::ensure!(feature.is_finite(), "invalid BBK feature");
                features.push(feature);
            }
        }
        self.groups_left -= 1;
        Ok(Some(BatchGroup { features, scores }))
    }
}

fn as_float(bytes: &[u8]) -> f32 {
    f32::from_le_bytes(bytes.try_into().expect("four-byte field"))
}

fn read_header<T: serde::de::DeserializeOwned>(reader: &mut impl Read) -> Result<T> {
    let mut length = [0; 4];
    reader.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    anyhow::ensure!(
        (1..=MAX_HEADER).contains(&length),
        "invalid BBK dataset header length"
    );
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}
