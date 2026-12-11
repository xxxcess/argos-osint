//! Paired V2/V3 balance calibration with deterministic alternatives.

use std::collections::BTreeMap;

use anyhow::Result;
use fleetworks_contracts::bbk::Outcome;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::UnitKind;
use fleetworks_contracts::bbk::RULESET_V2;
use fleetworks_contracts::bbk::RULESET_V3;
use rayon::prelude::IntoParallelIterator as _;
use rayon::prelude::ParallelIterator as _;
use serde::Serialize;

use crate::bbk::autopilot::PLANNER_VERSION;
use crate::matches;
use crate::matches::Contestant;
use crate::matches::Mode;
use crate::matches::Pair;
use crate::matches::Played;
use crate::matches::Scenario;
use crate::matches::Suite;
use crate::matches::Trial;

const REPORT_VERSION: u16 = 2;
const CALIBRATION_SEED: u64 = 0xa002_0000_0000_0001;

#[derive(Default, Serialize)]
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

#[derive(Default, Serialize)]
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

#[derive(Default, Serialize)]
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

#[derive(Clone, Copy, Default, Serialize)]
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

#[derive(Serialize)]
struct ByRules<T> {
    v2: T,
    v3: T,
}

#[derive(Serialize)]
struct PairReport {
    pair: Pair,
    games: ByRules<Metrics>,
    paired_change_in_a_win_fraction: Interval,
    v3_introduced_roster_dominance: bool,
    v2_dominance_persists_in_v3: bool,
}

#[derive(Default, Serialize)]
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

#[derive(Serialize)]
pub(crate) struct Balance {
    report_version: u16,
    planner_version: u16,
    suite: Suite,
    seeds_per_pair: u16,
    rulesets: [u16; 2],
    results: ByRules<Summary>,
    pairings: Vec<PairReport>,
    interpretation: &'static str,
}

struct Sample {
    a_team: Team,
    v2: Played,
    v3: Played,
}

fn sample_pair(index: usize, pair: &Pair, suite: Suite, seeds: u16) -> Result<Vec<Sample>> {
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
                let v2 = matches::play(&RULESET_V2, &trial, contestants)?;
                let v3 = matches::play(&RULESET_V3, &trial, contestants)?;
                samples.push(Sample { a_team, v2, v3 });
            }
        }
    }
    Ok(samples)
}

pub(crate) fn balance(suite: Suite, seeds: u16, jobs: u8) -> Result<Balance> {
    let pairs = matches::pairs(suite);
    let pool = matches::pool(jobs)?;
    let samples = pool.install(|| {
        (0..pairs.len())
            .into_par_iter()
            .map(|index| sample_pair(index, &pairs[index], suite, seeds))
            .collect::<Result<Vec<_>>>()
    })?;
    let mut summaries = [Summary::default(), Summary::default()];
    let mut all = [Accumulator::default(), Accumulator::default()];
    let mut pairings = Vec::with_capacity(pairs.len());
    for (pair, samples) in pairs.into_iter().zip(samples) {
        let mut per_pair = [Accumulator::default(), Accumulator::default()];
        let mut seed_deltas = Vec::with_capacity(usize::from(seeds));
        for cluster in samples.chunks_exact(4) {
            let mut delta: i64 = 0;
            for sample in cluster {
                delta += i64::from(won(&sample.v3, sample.a_team))
                    - i64::from(won(&sample.v2, sample.a_team));
                for (index, game) in [&sample.v2, &sample.v3].into_iter().enumerate() {
                    per_pair[index].note(game, sample.a_team);
                    all[index].note(game, sample.a_team);
                    summarize(&mut summaries[index], &pair, game, sample.a_team);
                }
            }
            seed_deltas.push(delta as f64 / 4.0);
        }
        let [v2, v3] = per_pair.map(Accumulator::finish);
        let v2_dominant = !pair.is_mirror() && dominant(&v2.outcomes);
        let v3_dominant = !pair.is_mirror() && dominant(&v3.outcomes);
        summaries[0].dominant_cross_mix_pairings_above_65_percent += usize::from(v2_dominant);
        summaries[1].dominant_cross_mix_pairings_above_65_percent += usize::from(v3_dominant);
        pairings.push(PairReport {
            pair,
            games: ByRules { v2, v3 },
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
    let [v2, v3] = summaries;
    Ok(Balance {
        report_version: REPORT_VERSION,
        planner_version: PLANNER_VERSION,
        suite,
        seeds_per_pair: seeds,
        rulesets: [RULESET_V2.version, RULESET_V3.version],
        results: ByRules { v2, v3 },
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
