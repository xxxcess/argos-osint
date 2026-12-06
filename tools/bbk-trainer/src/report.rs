//! Paired V2/V3 calibration and held-out policy qualification.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;

use anyhow::Context as _;
use anyhow::Result;
use fleetworks_contracts::bbk::Outcome;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::UnitKind;
use fleetworks_contracts::bbk::RULESET_V2;
use fleetworks_contracts::bbk::RULESET_V3;
use rayon::prelude::IntoParallelIterator as _;
use rayon::prelude::ParallelIterator as _;
use serde::Deserialize;
use serde::Serialize;

use crate::bbk::autopilot::PLANNER_VERSION;
use crate::bbk::policy::Policy;
use crate::bbk::policy::FEATURE_SCHEMA_VERSION;
use crate::matches;
use crate::matches::Contestant;
use crate::matches::Mode;
use crate::matches::Pair;
use crate::matches::Played;
use crate::matches::Scenario;
use crate::matches::Suite;
use crate::matches::Trial;

const REPORT_VERSION: u16 = 1;
const CALIBRATION_SEED: u64 = 0xa002_0000_0000_0001;

#[derive(Default, Serialize, Deserialize)]
struct Results {
    wins: u64,
    losses: u64,
    draws: u64,
    stalled: u64,
    first_player_wins: u64,
}

impl Results {
    fn note(&mut self, outcome: Option<Outcome>, reference: Team, first: Team) {
        match outcome {
            Some(Outcome::Winner { team }) => {
                self.first_player_wins += u64::from(team == first);
                if team == reference {
                    self.wins += 1;
                } else {
                    self.losses += 1;
                }
            }
            Some(Outcome::Draw) => self.draws += 1,
            None => self.stalled += 1,
        }
    }

    fn count(&self) -> u64 {
        self.wins + self.losses + self.draws + self.stalled
    }

    fn rate(&self, successes: u64) -> Interval {
        Interval::binomial(successes, self.count())
    }
}

#[derive(Default, Serialize, Deserialize)]
struct GhostMetrics {
    total_banner_observations: u64,
    ghost_count_sum: u64,
    mean_ghosts_per_living_banner: Option<f64>,
    maximum_ghosts_per_banner: usize,
    mean_first_acquisition_turn_in_games_with_awards: Option<f64>,
    games_with_awards: u64,
    allied_awards: u64,
    enemy_awards: u64,
    deaths_rewarding_multiple_fields: u64,
    health_damage: u64,
    shield_damage: u64,
    frighten_hits: u64,
    frighten_rolls: u64,
    attacks_from_more_than_two_ghosts: u64,
    team_results_by_peak_ghost_count: BTreeMap<usize, Results>,
    opponent_results_by_peak_ghost_count: BTreeMap<usize, Results>,
    intentional_sacrifice_attempts: u64,
    attempts_awarding_a_ghost: u64,
    attempts_by_eventual_winner: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Metrics {
    outcomes: Results,
    roster_a_win_rate: Interval,
    roster_b_win_rate: Interval,
    first_player_win_rate: Interval,
    mean_unit_turns: Option<f64>,
    median_unit_turns: Option<u32>,
    ghost: GhostMetrics,
    rejected_actions: u64,
    attempted_actions: u64,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct Interval {
    fraction: Option<f64>,
    lower_95: Option<f64>,
    upper_95: Option<f64>,
}

impl Interval {
    fn binomial(successes: u64, samples: u64) -> Self {
        let Some(p) = ratio(successes, samples) else {
            return Self::default();
        };
        let n = samples as f64;
        let z: f64 = 1.959_963_984_540_054;
        let expected = (p + z.powi(2) / (2.0 * n)) / (1.0 + z.powi(2) / n);
        let margin =
            z * ((p * (1.0 - p) + z.powi(2) / (4.0 * n)) / n).sqrt() / (1.0 + z.powi(2) / n);
        Self {
            fraction: Some(p),
            lower_95: Some((expected - margin).max(0.0)),
            upper_95: Some((expected + margin).min(1.0)),
        }
    }
}

#[derive(Default)]
struct Accumulator {
    metrics: Metrics,
    turns: Vec<u32>,
    first_acquisition_total: u64,
}

impl Accumulator {
    fn note(&mut self, game: &Played, reference: Team) {
        let stats = &game.stats;
        self.metrics
            .outcomes
            .note(game.outcome, reference, game.first);
        self.turns.push(game.turns);
        self.metrics.rejected_actions += stats.rejections.iter().sum::<u64>();
        self.metrics.attempted_actions += stats.commands.iter().sum::<u64>();
        let ghost = &mut self.metrics.ghost;
        ghost.total_banner_observations += stats.ghost_observations;
        ghost.ghost_count_sum += stats.ghost_sum;
        ghost.allied_awards += u64::from(stats.allied_awards);
        ghost.enemy_awards += u64::from(stats.enemy_awards);
        ghost.deaths_rewarding_multiple_fields += u64::from(stats.overlapping_deaths);
        ghost.health_damage += u64::from(stats.ghost_health);
        ghost.shield_damage += u64::from(stats.ghost_shield);
        ghost.frighten_hits += u64::from(stats.frighten_hits);
        ghost.frighten_rolls += u64::from(stats.frighten_rolls);
        ghost.attacks_from_more_than_two_ghosts += u64::from(stats.scaled_ghost_attacks);
        ghost.intentional_sacrifice_attempts += u64::from(stats.sacrifice_attempts);
        ghost.attempts_awarding_a_ghost += u64::from(stats.realized_sacrifices);
        ghost.attempts_by_eventual_winner += u64::from(stats.sacrifice_wins);
        if let Some(turn) = stats.first_acquisition {
            ghost.games_with_awards += 1;
            self.first_acquisition_total += u64::from(turn);
        }
        for team in Team::BOTH {
            let peak = stats.maximum[team.index()];
            ghost.maximum_ghosts_per_banner = ghost.maximum_ghosts_per_banner.max(peak);
            if peak > 0 {
                ghost
                    .team_results_by_peak_ghost_count
                    .entry(peak)
                    .or_default()
                    .note(game.outcome, team, game.first);
                ghost
                    .opponent_results_by_peak_ghost_count
                    .entry(peak)
                    .or_default()
                    .note(game.outcome, team.other(), game.first);
            }
        }
    }

    fn finish(mut self) -> Metrics {
        self.turns.sort_unstable();
        let results = &self.metrics.outcomes;
        self.metrics.roster_a_win_rate = results.rate(results.wins);
        self.metrics.roster_b_win_rate = results.rate(results.losses);
        self.metrics.first_player_win_rate = results.rate(results.first_player_wins);
        self.metrics.mean_unit_turns = ratio(
            self.turns.iter().copied().map(u64::from).sum(),
            self.turns.len() as u64,
        );
        self.metrics.median_unit_turns = self.turns.get(self.turns.len() / 2).copied();
        let ghost = &mut self.metrics.ghost;
        ghost.mean_first_acquisition_turn_in_games_with_awards =
            ratio(self.first_acquisition_total, ghost.games_with_awards);
        ghost.mean_ghosts_per_living_banner =
            ratio(ghost.ghost_count_sum, ghost.total_banner_observations);
        self.metrics
    }
}

#[derive(Serialize, Deserialize)]
struct ByRules<T> {
    v2: T,
    v3: T,
    v3_policy: Option<T>,
}

#[derive(Serialize, Deserialize)]
struct PairReport {
    pair: Pair,
    games: ByRules<Metrics>,
    paired_change_in_a_win_fraction: Interval,
    v3_introduced_roster_dominance: bool,
    v2_dominance_persists_in_v3: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Summary {
    all: Metrics,
    mirrors: Results,
    mirror_first_player_win_rate: Interval,
    mirror_first_player_target_met: bool,
    dominant_cross_mix_pairings_above_65_percent: usize,
    by_roster_size: BTreeMap<String, Results>,
    by_contained_class_and_roster_size: BTreeMap<String, Results>,
    by_composition: BTreeMap<String, Results>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Balance {
    report_version: u16,
    planner_version: u16,
    feature_schema_version: u16,
    suite: Suite,
    seeds_per_pair: u16,
    rulesets: [u16; 2],
    policy_sha256: Option<String>,
    results: ByRules<Summary>,
    pairings: Vec<PairReport>,
    interpretation: &'static str,
}

struct Sample {
    a_team: Team,
    v2: Played,
    v3: Played,
    v3_policy: Option<Played>,
}

fn sample_pair(
    index: usize,
    pair: &Pair,
    suite: Suite,
    seeds: u16,
    policy: Option<&Policy>,
) -> Result<Vec<Sample>> {
    let mut samples = Vec::with_capacity(usize::from(seeds) * 4);
    for seed_index in 0..seeds {
        for swap in [false, true] {
            let a_team = if swap { Team::P2 } else { Team::P1 };
            for first in Team::BOTH {
                let mode = if matches!(suite, Suite::Varied | Suite::Unequal) {
                    Mode::Varied
                } else {
                    Mode::Canonical
                };
                let mut rosters = [pair.a.clone(), pair.b.clone()];
                if swap {
                    rosters.swap(0, 1);
                }
                let trial = Trial {
                    rosters,
                    seed: matches::game_seed(
                        CALIBRATION_SEED,
                        (index as u64) * 128 + u64::from(seed_index),
                        false,
                    ),
                    first,
                    mode,
                    scenario: Scenario::Open,
                };
                let mut contestants = if mode == Mode::Canonical {
                    [Contestant::Legacy; 2]
                } else {
                    match seed_index % 4 {
                        0 => [Contestant::Offensive, Contestant::Defensive],
                        1 => [Contestant::Random, Contestant::Planner],
                        2 => [Contestant::Sacrifice, Contestant::Offensive],
                        _ => [Contestant::Planner; 2],
                    }
                };
                if swap {
                    contestants.swap(0, 1);
                }
                let v2 = matches::play(&RULESET_V2, &trial, contestants, None)?;
                let v3 = matches::play(&RULESET_V3, &trial, contestants, None)?;
                let v3_policy = policy
                    .map(|policy| {
                        matches::play(&RULESET_V3, &trial, [Contestant::Neural(policy); 2], None)
                    })
                    .transpose()?;
                samples.push(Sample {
                    a_team,
                    v2,
                    v3,
                    v3_policy,
                });
            }
        }
    }
    Ok(samples)
}

pub(crate) fn balance(
    suite: Suite,
    seeds: u16,
    jobs: u8,
    policy: Option<&Policy>,
) -> Result<Balance> {
    let pairs = matches::pairs(suite);
    let pool = matches::pool(jobs)?;
    let samples = pool.install(|| {
        (0..pairs.len())
            .into_par_iter()
            .map(|index| sample_pair(index, &pairs[index], suite, seeds, policy))
            .collect::<Result<Vec<_>>>()
    })?;
    let mut summaries = [Summary::default(), Summary::default(), Summary::default()];
    let mut all = [
        Accumulator::default(),
        Accumulator::default(),
        Accumulator::default(),
    ];
    let mut pairings = Vec::with_capacity(pairs.len());
    for (pair, samples) in pairs.into_iter().zip(samples) {
        let mut per_pair = [
            Accumulator::default(),
            Accumulator::default(),
            Accumulator::default(),
        ];
        let mut seed_deltas = Vec::with_capacity(usize::from(seeds));
        for cluster in samples.chunks_exact(4) {
            let mut delta: i64 = 0;
            for sample in cluster {
                delta += i64::from(won(&sample.v3, sample.a_team))
                    - i64::from(won(&sample.v2, sample.a_team));
                for (index, game) in [
                    Some(&sample.v2),
                    Some(&sample.v3),
                    sample.v3_policy.as_ref(),
                ]
                .into_iter()
                .enumerate()
                {
                    if let Some(game) = game {
                        per_pair[index].note(game, sample.a_team);
                        all[index].note(game, sample.a_team);
                        summarize(&mut summaries[index], &pair, game, sample.a_team);
                    }
                }
            }
            seed_deltas.push(delta as f64 / 4.0);
        }
        let [v2, v3, v3_policy] = per_pair.map(Accumulator::finish);
        let v2_dominant = !pair.is_mirror() && dominant(&v2.outcomes);
        let v3_dominant = !pair.is_mirror() && dominant(&v3.outcomes);
        summaries[0].dominant_cross_mix_pairings_above_65_percent += usize::from(v2_dominant);
        summaries[1].dominant_cross_mix_pairings_above_65_percent += usize::from(v3_dominant);
        summaries[2].dominant_cross_mix_pairings_above_65_percent +=
            usize::from(!pair.is_mirror() && dominant(&v3_policy.outcomes));
        pairings.push(PairReport {
            pair,
            games: ByRules {
                v2,
                v3,
                v3_policy: policy.is_some().then_some(v3_policy),
            },
            paired_change_in_a_win_fraction: clustered_change(&seed_deltas),
            v3_introduced_roster_dominance: v3_dominant && !v2_dominant,
            v2_dominance_persists_in_v3: v3_dominant && v2_dominant,
        });
    }
    for (summary, acc) in summaries.iter_mut().zip(all) {
        summary.all = acc.finish();
        summary.mirror_first_player_win_rate =
            summary.mirrors.rate(summary.mirrors.first_player_wins);
        summary.mirror_first_player_target_met = summary
            .mirror_first_player_win_rate
            .fraction
            .is_some_and(|p| (0.45..=0.55).contains(&p));
    }
    let [v2, v3, v3_policy] = summaries;
    Ok(Balance {
        report_version: REPORT_VERSION,
        planner_version: PLANNER_VERSION,
        feature_schema_version: FEATURE_SCHEMA_VERSION,
        suite,
        seeds_per_pair: seeds,
        rulesets: [RULESET_V2.version, RULESET_V3.version],
        policy_sha256: policy.map(checksum),
        results: ByRules { v2, v3, v3_policy: policy.is_some().then_some(v3_policy) },
        pairings,
        interpretation: "Wilson intervals are descriptive; repeated outcomes within a seed are correlated. The paired delta clusters both seats and initiative orders by seed. Peak ghosts and wins are associated, not causal; surviving longer also allows more acquisitions. Sacrifice metrics measure deliberate projected ally losses under the sacrifice policy. A stalled run has no engine outcome at 300 unit turns.",
    })
}

fn summarize(summary: &mut Summary, pair: &Pair, game: &Played, a: Team) {
    if pair.is_mirror() {
        summary.mirrors.note(game.outcome, a, game.first);
    }
    for (roster, team) in [(&pair.a, a), (&pair.b, a.other())] {
        summary
            .by_roster_size
            .entry(roster.len().to_string())
            .or_default()
            .note(game.outcome, team, game.first);
        let composition: String = roster.iter().map(|kind| kind.letter()).collect();
        summary
            .by_composition
            .entry(composition)
            .or_default()
            .note(game.outcome, team, game.first);
        for kind in UnitKind::ALL {
            if roster.contains(&kind) {
                let key = format!("{}v{} {}", pair.a.len(), pair.b.len(), kind.title());
                summary
                    .by_contained_class_and_roster_size
                    .entry(key)
                    .or_default()
                    .note(game.outcome, team, game.first);
            }
        }
    }
}

fn won(game: &Played, team: Team) -> bool {
    matches!(game.outcome, Some(Outcome::Winner { team: winner }) if winner == team)
}

fn dominant(outcomes: &Results) -> bool {
    ratio(outcomes.wins.max(outcomes.losses), outcomes.count())
        .is_some_and(|fraction| fraction > 0.65)
}

fn ratio(top: u64, bottom: u64) -> Option<f64> {
    (bottom > 0).then(|| top as f64 / bottom as f64)
}

fn clustered_change(values: &[f64]) -> Interval {
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    let margin = (values.len() >= 2).then(|| {
        let variance = values
            .iter()
            .map(|value| (value - mean).powi(2))
            .sum::<f64>()
            / (n - 1.0);
        1.96 * (variance / n).sqrt()
    });
    Interval {
        fraction: Some(mean),
        lower_95: margin.map(|margin| (mean - margin).max(-1.0)),
        upper_95: margin.map(|margin| (mean + margin).min(1.0)),
    }
}

pub(crate) fn verify_calibration(paths: &[PathBuf]) -> Result<()> {
    anyhow::ensure!(paths.len() == 3, "full-scale generation requires --balance-report for each of calibration, varied and unequal");
    let mut seen = [false; 3];
    for path in paths {
        let report: serde_json::Value = serde_json::from_reader(BufReader::new(File::open(path)?))?;
        let suite: Suite = serde_json::from_value(report["suite"].clone())?;
        let (index, minimum_seeds) = match suite {
            Suite::Calibration => (0, 10),
            Suite::Varied => (1, 4),
            Suite::Unequal => (2, 4),
            Suite::Smoke => anyhow::bail!("a smoke report does not cover full calibration"),
        };
        anyhow::ensure!(!seen[index], "duplicate balance report for {suite:?}");
        seen[index] = true;
        anyhow::ensure!(
            report["report_version"] == REPORT_VERSION
                && report["rulesets"] == serde_json::json!([2, 3])
                && report["planner_version"] == PLANNER_VERSION
                && report["feature_schema_version"] == FEATURE_SCHEMA_VERSION
                && report["seeds_per_pair"].as_u64().is_some_and(|n| n >= minimum_seeds),
            "balance receipt requires current rules and at least {minimum_seeds} seeds per {suite:?} pairing"
        );
        let expected = matches::pairs(suite);
        let pairs = report["pairings"]
            .as_array()
            .context("balance receipt is missing pairings")?;
        anyhow::ensure!(
            pairs.len() == expected.len(),
            "balance receipt must include all {suite:?} pairings"
        );
        for (row, pairing) in pairs.iter().zip(expected) {
            anyhow::ensure!(
                serde_json::from_value::<Pair>(row["pair"].clone())? == pairing,
                "balance receipt pairing mismatch"
            );
            for version in ["v2", "v3"] {
                let results: Results =
                    serde_json::from_value(row["games"][version]["outcomes"].clone())?;
                anyhow::ensure!(
                    results.count() >= minimum_seeds * 4,
                    "balance receipt has too few games"
                );
            }
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct QualificationLane {
    opponent: &'static str,
    outcomes: Results,
    win_rate_all_games: Interval,
    paired_point_advantage: Interval,
    candidate_rejected_actions: u64,
    candidate_attempted_actions: u64,
    opponent_rejected_actions: u64,
    inference_p50_micros: Option<u128>,
    inference_p95_micros: Option<u128>,
    by_class_and_roster_size: BTreeMap<String, Results>,
    win_against_scaled_banners: Results,
}

#[derive(Serialize)]
pub(crate) struct Evaluation {
    report_version: u16,
    ruleset: u16,
    planner_version: u16,
    feature_schema_version: u16,
    held_out_pairs: usize,
    seeds: u16,
    model_sha256: String,
    previous_model_sha256: Option<String>,
    peak_process_rss_bytes: Option<u64>,
    lanes: Vec<QualificationLane>,
    competitive_improvement: bool,
}

pub(crate) fn evaluate(
    policy: &Policy,
    previous: Option<&Policy>,
    seeds: u16,
    jobs: u8,
) -> Result<Evaluation> {
    let pairs: Vec<_> = matches::pairs(Suite::Calibration)
        .into_iter()
        .enumerate()
        .filter(|(index, pair)| pair.is_held_out(*index))
        .collect();
    let pool = matches::pool(jobs)?;
    let mut opponents = vec![
        Contestant::Planner,
        Contestant::Random,
        Contestant::Offensive,
        Contestant::Defensive,
    ];
    if let Some(previous) = previous {
        opponents.push(Contestant::Neural(previous));
    }
    let mut lanes = Vec::with_capacity(opponents.len());
    for opponent in opponents {
        let played = pool.install(|| {
            (0..pairs.len())
                .into_par_iter()
                .map(|index| {
                    let (original_index, pair) = &pairs[index];
                    qualification_pair(*original_index, pair, seeds, policy, opponent)
                })
                .collect::<Result<Vec<_>>>()
        })?;
        let opponent_name = if matches!(opponent, Contestant::Neural(_)) {
            "previous_checkpoint"
        } else {
            opponent.name()
        };
        let mut lane = QualificationLane {
            opponent: opponent_name,
            outcomes: Results::default(),
            win_rate_all_games: Interval::default(),
            paired_point_advantage: Interval::default(),
            candidate_rejected_actions: 0,
            candidate_attempted_actions: 0,
            opponent_rejected_actions: 0,
            inference_p50_micros: None,
            inference_p95_micros: None,
            by_class_and_roster_size: BTreeMap::new(),
            win_against_scaled_banners: Results::default(),
        };
        let mut timings = Vec::new();
        let mut advantages = Vec::new();
        for ((_, pair), games) in pairs.iter().zip(played) {
            for seed_games in games.chunks_exact(8) {
                let advantage = seed_games
                    .iter()
                    .map(|(game, side, _)| {
                        i64::from(won(game, *side)) - i64::from(won(game, side.other()))
                    })
                    .sum::<i64>();
                advantages.push(advantage as f64 / 8.0);
            }
            for (game, side, roster_is_a) in games {
                lane.outcomes.note(game.outcome, side, game.first);
                lane.candidate_rejected_actions += game.stats.rejections[side.index()];
                lane.candidate_attempted_actions += game.stats.commands[side.index()];
                lane.opponent_rejected_actions += game.stats.rejections[side.other().index()];
                if game.stats.maximum[side.other().index()] >= 3 {
                    lane.win_against_scaled_banners
                        .note(game.outcome, side, game.first);
                }
                let roster = if roster_is_a { &pair.a } else { &pair.b };
                for kind in UnitKind::ALL {
                    if roster.contains(&kind) {
                        let key = format!("{}v{} {}", pair.a.len(), pair.b.len(), kind.title());
                        lane.by_class_and_roster_size.entry(key).or_default().note(
                            game.outcome,
                            side,
                            game.first,
                        );
                    }
                }
                timings.extend(game.stats.model_micros[side.index()].iter().copied());
            }
        }
        timings.sort_unstable();
        lane.inference_p50_micros = timings.get(timings.len() / 2).copied();
        lane.inference_p95_micros = timings.get(timings.len() * 95 / 100).copied();
        lane.win_rate_all_games = lane.outcomes.rate(lane.outcomes.wins);
        lane.paired_point_advantage = clustered_change(&advantages);
        lanes.push(lane);
    }
    let dominant = lanes[0]
        .paired_point_advantage
        .lower_95
        .is_some_and(|lower| lower > 0.0);
    let competitive_improvement = seeds >= 10
        && dominant
        && lanes
            .iter()
            .all(|lane| lane.candidate_rejected_actions == 0);
    Ok(Evaluation {
        report_version: REPORT_VERSION,
        ruleset: RULESET_V3.version,
        planner_version: PLANNER_VERSION,
        feature_schema_version: FEATURE_SCHEMA_VERSION,
        held_out_pairs: pairs.len(),
        seeds,
        model_sha256: checksum(policy),
        previous_model_sha256: previous.map(checksum),
        peak_process_rss_bytes: peak_rss_bytes(),
        lanes,
        competitive_improvement,
    })
}

fn qualification_pair(
    index: usize,
    pair: &Pair,
    seeds: u16,
    policy: &Policy,
    opponent: Contestant<'_>,
) -> Result<Vec<(Played, Team, bool)>> {
    let mut result = Vec::with_capacity(usize::from(seeds) * 8);
    for seed in 0..seeds {
        for swap in [false, true] {
            let mut rosters = [pair.a.clone(), pair.b.clone()];
            if swap {
                rosters.swap(0, 1);
            }
            for first in Team::BOTH {
                let trial = Trial {
                    rosters: rosters.clone(),
                    seed: matches::game_seed(
                        0x8c1d_9ed9,
                        (index as u64) * 128 + u64::from(seed),
                        true,
                    ),
                    first,
                    mode: Mode::Varied,
                    scenario: Scenario::Open,
                };
                for side in Team::BOTH {
                    let mut contestants = [opponent; 2];
                    contestants[side.index()] = Contestant::Neural(policy);
                    let game = matches::play(&RULESET_V3, &trial, contestants, None)?;
                    result.push((game, side, (side == Team::P1) != swap));
                }
            }
        }
    }
    Ok(result)
}

pub(crate) fn checksum(policy: &Policy) -> String {
    use sha2::Digest as _;
    format!("{:x}", sha2::Sha256::digest(policy.to_bytes()))
}

fn peak_rss_bytes() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/status").ok()?;
    let rss = text.lines().find_map(|line| line.strip_prefix("VmHWM:"))?;
    Some(rss.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
}
