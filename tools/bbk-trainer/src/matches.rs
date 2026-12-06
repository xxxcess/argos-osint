//! Seeded matches used by calibration, dataset generation and qualification.

use anyhow::Context as _;
use anyhow::Result;
use clap::ValueEnum;
use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::EventKind;
use fleetworks_contracts::bbk::Outcome;
use fleetworks_contracts::bbk::Posture;
use fleetworks_contracts::bbk::RosterEntry;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::UnitKind;
use rayon::ThreadPool;
use rayon::ThreadPoolBuilder;
use serde::Deserialize;
use serde::Serialize;

use crate::bbk::autopilot;
use crate::bbk::perspective;
use crate::bbk::planner;
use crate::bbk::policy::Policy;
use crate::bbk::policy::INPUTS;
use crate::bbk::search;
use crate::bbk::search::SearchConfig;
use crate::bbk::Actor;
use crate::bbk::GameState;

const TURN_LIMIT: u32 = 300;
const REPLAN_LIMIT: u8 = 12;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Suite {
    /// The historical fixed-spawn top-plan methodology.
    Calibration,
    /// Equal sizes, varied deployments and orders, and a range of opponents.
    Varied,
    /// Unequal sizes, reported separately.
    Unequal,
    /// All 1v1 pairs plus the combined-arms and repeated-class stress rosters.
    Smoke,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Pair {
    pub a: Vec<UnitKind>,
    pub b: Vec<UnitKind>,
}

impl Pair {
    pub fn is_mirror(&self) -> bool {
        self.a == self.b
    }

    pub fn is_held_out(&self, index: usize) -> bool {
        let reserved = index.is_multiple_of(5);
        reserved
            && !Scenario::STRESS.into_iter().any(|scenario| {
                let [mut a, mut b] = scenario.rosters();
                a.sort_by_key(order);
                b.sort_by_key(order);
                (a == self.a && b == self.b) || (b == self.a && a == self.b)
            })
    }
}

fn order(kind: &UnitKind) -> usize {
    UnitKind::ALL
        .iter()
        .position(|value| value == kind)
        .expect("BBK class")
}

pub(crate) fn pairs(suite: Suite) -> Vec<Pair> {
    let single: Vec<Vec<_>> = UnitKind::ALL.iter().map(|kind| vec![*kind]).collect();
    let mut double = Vec::new();
    let mut triple = Vec::new();
    for (index, &first) in UnitKind::ALL.iter().enumerate() {
        for (offset, &second) in UnitKind::ALL[index..].iter().enumerate() {
            double.push(vec![first, second]);
            for &third in &UnitKind::ALL[index + offset..] {
                triple.push(vec![first, second, third]);
            }
        }
    }
    let groups = [single, double, triple];
    let mut result = Vec::new();
    for (size, group) in groups.iter().enumerate() {
        for (first_index, a) in group.iter().enumerate() {
            for next_group in &groups[size..] {
                if suite == Suite::Unequal && next_group[0].len() == a.len()
                    || suite != Suite::Unequal && next_group[0].len() != a.len()
                {
                    continue;
                }
                let minimum = if a.len() == next_group[0].len() {
                    first_index
                } else {
                    0
                };
                for b in &next_group[minimum..] {
                    if suite == Suite::Smoke && a.len() != 1 && (!priority(a) || !priority(b)) {
                        continue;
                    }
                    result.push(Pair {
                        a: a.clone(),
                        b: b.clone(),
                    });
                }
            }
        }
    }
    result
}

fn priority(roster: &[UnitKind]) -> bool {
    use UnitKind::Banner;
    use UnitKind::Bomber;
    use UnitKind::Knight;
    matches!(
        roster,
        [Bomber, Banner, Knight]
            | [Banner, Banner, Knight]
            | [Bomber, Bomber, Banner]
            | [Banner, Banner, Banner]
            | [Knight, Knight, Knight]
            | [Bomber, Bomber, Bomber]
    )
}

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scenario {
    #[default]
    Open,
    KnightEntry,
    BomberStandoff,
    AlliedDeath,
    EnemyScaling,
    Overlap,
    Relocate,
    Scaled,
}

impl Scenario {
    pub const STRESS: [Self; 7] = [
        Self::KnightEntry,
        Self::BomberStandoff,
        Self::AlliedDeath,
        Self::EnemyScaling,
        Self::Overlap,
        Self::Relocate,
        Self::Scaled,
    ];

    pub fn rosters(self) -> [Vec<UnitKind>; 2] {
        use UnitKind::Banner;
        use UnitKind::Bomber;
        use UnitKind::Knight;
        match self {
            Self::Open => unreachable!("open deployments use the sampled roster"),
            Self::KnightEntry => [vec![Knight, Bomber], vec![Banner, Knight]],
            Self::BomberStandoff => [vec![Bomber, Banner], vec![Banner, Knight]],
            Self::AlliedDeath | Self::EnemyScaling | Self::Overlap => {
                [vec![Bomber, Knight, Banner], vec![Knight, Banner]]
            }
            Self::Relocate => [vec![Banner, Knight], vec![Knight, Banner]],
            Self::Scaled => [vec![Bomber, Banner], vec![Knight, Knight, Banner]],
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Canonical,
    Varied,
}

#[derive(Clone, Debug)]
pub(crate) struct Trial {
    pub rosters: [Vec<UnitKind>; 2],
    pub seed: u64,
    pub first: Team,
    pub mode: Mode,
    pub scenario: Scenario,
}

impl Trial {
    fn setup(&self, rules: &Ruleset) -> Result<(GameState, Stats)> {
        let mut random = Random(seed_for(self.seed, self.first));
        let mut rosters = self.rosters.clone();
        if self.mode == Mode::Varied && self.scenario == Scenario::Open {
            for roster in &mut rosters {
                for index in (1..roster.len()).rev() {
                    roster.swap(index, random.index(index + 1));
                }
            }
        }
        let [p1, p2] = rosters.each_ref().map(|roster| {
            roster
                .iter()
                .map(|&kind| RosterEntry::new(kind, true))
                .collect::<Vec<_>>()
        });
        let (mut state, _) = GameState::new(rules, &p1, &p2, seed_for(self.seed, self.first));
        anyhow::ensure!(
            state.first_team == self.first,
            "seed produced wrong initiative"
        );
        if self.mode == Mode::Varied && self.scenario == Scenario::Open {
            let p1_depths: Vec<u8> = p1.iter().map(|_| 1 + random.index(3) as u8).collect();
            let p2_depths: Vec<u8> = p2.iter().map(|_| 1 + random.index(3) as u8).collect();
            for (team, depths) in [(Team::P1, p1_depths), (Team::P2, p2_depths)] {
                for (unit, depth) in state
                    .units
                    .iter_mut()
                    .filter(|u| u.team == team)
                    .zip(depths)
                {
                    unit.cell.y = if team == Team::P1 {
                        rules.board_size - 1 - depth
                    } else {
                        depth
                    };
                }
            }
        }
        let mut stats = Stats::default();
        if self.scenario != Scenario::Open {
            stress_setup(&mut state, rules, self.scenario, &mut stats)?;
        }
        stats.ghosts(&state);
        Ok((state, stats))
    }
}

fn stress_setup(
    state: &mut GameState,
    rules: &Ruleset,
    scenario: Scenario,
    stats: &mut Stats,
) -> Result<()> {
    // Fixed mid-board fixture positions. A scaled Banner's actual awards
    // are obtained from the authoritative opening throw before the decision.
    let mut stack = state.units.iter_mut();
    match scenario {
        Scenario::Open => {}
        Scenario::KnightEntry => {
            set(stack.next(), 6, 9, false, None)?;
            set(stack.next(), 4, 8, false, None)?;
            set(stack.next(), 6, 6, true, None)?;
            set(stack.next(), 8, 7, false, Some(2))?;
        }
        Scenario::BomberStandoff => {
            set(stack.next(), 6, 9, false, None)?;
            set(stack.next(), 4, 8, false, None)?;
            set(stack.next(), 6, 6, true, None)?;
            set(stack.next(), 8, 6, false, None)?;
        }
        Scenario::AlliedDeath | Scenario::EnemyScaling | Scenario::Overlap => {
            set(stack.next(), 6, 8, false, None)?;
            let allied_health = (scenario != Scenario::EnemyScaling).then_some(1);
            set(stack.next(), 6, 6, false, allied_health)?;
            let friendly_field = scenario != Scenario::EnemyScaling;
            set(stack.next(), 5, 6, friendly_field, None)?;
            let enemy_health = if scenario == Scenario::AlliedDeath {
                5
            } else {
                2
            };
            set(stack.next(), 7, 6, false, Some(enemy_health))?;
            let enemy_x = if scenario == Scenario::AlliedDeath {
                9
            } else {
                7
            };
            set(stack.next(), enemy_x, 5, true, None)?;
        }
        Scenario::Relocate => {
            set(stack.next(), 4, 7, true, None)?;
            set(stack.next(), 5, 9, false, None)?;
            set(stack.next(), 9, 7, false, None)?;
            set(stack.next(), 9, 6, true, None)?;
        }
        Scenario::Scaled => {
            set(stack.next(), 6, 8, false, None)?;
            set(stack.next(), 5, 6, true, None)?;
            set(stack.next(), 6, 6, false, Some(1))?;
            set(stack.next(), 7, 6, false, Some(1))?;
            set(stack.next(), 8, 6, true, None)?;
            let unit = state
                .active()
                .context("scaled fixture active Bomber")?
                .id
                .clone();
            let actor = actor(state, &unit);
            let step = state
                .apply(
                    rules,
                    &actor,
                    &Command::ThrowBomb {
                        cell: Cell::new(6, 6),
                    },
                )
                .map_err(|code| anyhow::anyhow!("scaled fixture throw: {code:?}"))?;
            stats.events(state, &step.events);
            *state = step.state;
        }
    }
    Ok(())
}

fn set(
    unit: Option<&mut crate::bbk::rules::Unit>,
    x: u8,
    y: u8,
    active_field: bool,
    health: Option<u8>,
) -> Result<()> {
    let unit = unit.context("stress fixture is missing a roster unit")?;
    unit.cell = Cell::new(x, y);
    unit.field_active = active_field;
    if let Some(health) = health {
        unit.health = health;
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) enum Contestant<'a> {
    Legacy,
    Planner,
    Random,
    Offensive,
    Defensive,
    Sacrifice,
    Neural(&'a Policy),
    Teacher,
}

impl Contestant<'_> {
    pub fn name(self) -> &'static str {
        match self {
            Self::Legacy => "historical_top_plan",
            Self::Planner => "deterministic_planner",
            Self::Random => "random_legal_route",
            Self::Offensive => "offensive",
            Self::Defensive => "defensive",
            Self::Sacrifice => "intentional_ally_sacrifice",
            Self::Neural(_) => "policy_network",
            Self::Teacher => "search_teacher",
        }
    }
}

#[derive(Default)]
pub(crate) struct Stats {
    pub ghost_observations: u64,
    pub ghost_sum: u64,
    pub maximum: [usize; 2],
    pub first_acquisition: Option<u32>,
    pub allied_awards: u32,
    allied_awards_by_team: [u32; 2],
    pub enemy_awards: u32,
    pub overlapping_deaths: u32,
    pub ghost_health: u32,
    pub ghost_shield: u32,
    pub frighten_hits: u32,
    pub frighten_rolls: u32,
    pub scaled_ghost_attacks: u32,
    pub sacrifice_attempts: u32,
    pub realized_sacrifices: u32,
    pub sacrifice_wins: u32,
    pub sacrifice_attempts_by_team: [u32; 2],
    pub commands: [u64; 2],
    pub rejections: [u64; 2],
    pub model_micros: [Vec<u128>; 2],
}

impl Stats {
    fn ghosts(&mut self, state: &GameState) {
        for unit in state
            .units
            .iter()
            .filter(|u| u.alive && u.kind == UnitKind::Banner)
        {
            self.ghost_sum += unit.ghosts.len() as u64;
            self.ghost_observations += 1;
            let maximum = &mut self.maximum[unit.team.index()];
            *maximum = (*maximum).max(unit.ghosts.len());
        }
    }

    fn events(&mut self, before: &GameState, events: &[fleetworks_contracts::bbk::EventRecord]) {
        let mut award_counts = std::collections::BTreeMap::new();
        for event in events {
            let ghost_caused = event.parent.is_some_and(|id| {
                events.iter().any(|event| {
                    event.seq == id && matches!(event.kind, EventKind::GhostAttack { .. })
                })
            });
            match &event.kind {
                EventKind::GhostAcquired {
                    banner,
                    defeated,
                    count,
                    ..
                } => {
                    let (Some(owner), Some(defeated_unit)) =
                        (before.unit(banner), before.unit(defeated))
                    else {
                        continue;
                    };
                    if owner.team == defeated_unit.team {
                        self.allied_awards += 1;
                        self.allied_awards_by_team[owner.team.index()] += 1;
                    } else {
                        self.enemy_awards += 1;
                    }
                    *award_counts
                        .entry((event.turn, defeated.as_str()))
                        .or_insert(0) += 1;
                    self.first_acquisition.get_or_insert(event.turn);
                    let maximum = &mut self.maximum[owner.team.index()];
                    *maximum = (*maximum).max(*count);
                }
                EventKind::GhostAttack { banner, .. }
                    if before.unit(banner).is_some_and(|u| u.ghosts.len() > 2) =>
                {
                    self.scaled_ghost_attacks += 1;
                }
                EventKind::Damage {
                    shield_loss,
                    health_loss,
                    ..
                } if ghost_caused => {
                    self.ghost_health += u32::from(*health_loss);
                    self.ghost_shield += u32::from(*shield_loss);
                }
                EventKind::FrightenRoll { success, .. } if ghost_caused => {
                    self.frighten_rolls += 1;
                    self.frighten_hits += u32::from(*success);
                }
                _ => {}
            }
        }
        self.overlapping_deaths += award_counts.values().filter(|&&count| count > 1).count() as u32;
    }
}

pub(crate) struct Decision {
    pub turn: u32,
    pub team: Team,
    pub rows: Vec<Row>,
    pub selected: usize,
}

pub(crate) struct Row {
    pub features: [f32; INPUTS],
    pub score: f32,
    pub rank: usize,
}

pub(crate) struct Played {
    pub outcome: Option<Outcome>,
    pub turns: u32,
    pub first: Team,
    pub stats: Stats,
    pub decisions: Vec<Decision>,
}

pub(crate) fn play(
    rules: &Ruleset,
    trial: &Trial,
    contestants: [Contestant<'_>; 2],
    teacher: Option<SearchConfig>,
) -> Result<Played> {
    let (mut state, mut stats) = trial.setup(rules)?;
    let mut random = Random(mix(trial.seed ^ 0x517c_c1b7_2722_0a95));
    let mut decisions = Vec::new();
    let mut tracked_turn = 0;
    let mut attempts = 0;
    while state.status == SessionStatus::Active && state.turn <= TURN_LIMIT {
        let unit = state.active().context("active match state has no unit")?;
        let unit_id = unit.id.clone();
        let turn = state.turn;
        let team = unit.team;
        let contestant = contestants[team.index()];
        if tracked_turn != turn {
            tracked_turn = turn;
            attempts = 0;
        }
        attempts += 1;
        let (commands, sacrifice) = if attempts >= REPLAN_LIMIT {
            (vec![Command::EndTurn], false)
        } else if matches!(contestant, Contestant::Legacy) && teacher.is_none() {
            let belief = perspective::belief_state(&state, team);
            let plan = planner::shortlist(&belief, rules).into_iter().next();
            (
                plan.map_or_else(|| vec![Command::EndTurn], |plan| plan.commands),
                false,
            )
        } else {
            let candidates = autopilot::candidates(&state);
            anyhow::ensure!(
                !candidates.is_empty(),
                "no routes for active unit {unit_id}"
            );
            let scores = teacher
                .map(|config| search::score_candidates(&state, &candidates, random.next(), config));
            let selected = select(
                contestant,
                &candidates,
                scores.as_deref(),
                &mut stats.model_micros[team.index()],
                &mut random,
            );
            if let Some(scores) = scores {
                anyhow::ensure!(
                    candidates.len() == scores.len()
                        && scores.iter().all(|value| value.is_finite()),
                    "invalid search scores"
                );
                let mut ranks = vec![0; candidates.len()];
                let mut indices: Vec<_> = (0..candidates.len()).collect();
                indices.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then_with(|| a.cmp(&b)));
                for (rank, index) in indices.into_iter().enumerate() {
                    ranks[index] = rank;
                }
                let rows = candidates
                    .iter()
                    .zip(scores)
                    .zip(ranks)
                    .map(|((candidate, score), rank)| Row {
                        features: candidate.features,
                        score,
                        rank,
                    })
                    .collect();
                decisions.push(Decision {
                    turn,
                    team,
                    rows,
                    selected,
                });
            }
            let candidate = &candidates[selected];
            let sacrifice = matches!(contestant, Contestant::Sacrifice)
                && candidate.evidence.ally_deaths > 0
                && candidate.evidence.allied_ghosts > 0;
            (candidate.plan.commands.clone(), sacrifice)
        };
        let awards_before = stats.allied_awards_by_team[team.index()];
        for command in commands {
            if state.turn != turn || state.status != SessionStatus::Active {
                break;
            }
            stats.commands[team.index()] += 1;
            let step = state.apply(rules, &actor(&state, &unit_id), &command);
            let Ok(step) = step else {
                stats.rejections[team.index()] += 1;
                anyhow::ensure!(
                    attempts < REPLAN_LIMIT,
                    "authoritative End Turn was rejected"
                );
                break;
            };
            stats.events(&state, &step.events);
            state = step.state;
            if step.interrupted {
                break;
            }
        }
        if sacrifice {
            stats.sacrifice_attempts += 1;
            stats.sacrifice_attempts_by_team[team.index()] += 1;
            stats.realized_sacrifices +=
                u32::from(stats.allied_awards_by_team[team.index()] > awards_before);
        }
        stats.ghosts(&state);
    }
    if let Some(Outcome::Winner { team }) = state.outcome {
        stats.sacrifice_wins = stats.sacrifice_attempts_by_team[team.index()];
    }
    Ok(Played {
        outcome: state.outcome,
        turns: state.turn.min(TURN_LIMIT),
        first: state.first_team,
        stats,
        decisions,
    })
}

fn select(
    contestant: Contestant<'_>,
    candidates: &[autopilot::Candidate],
    scores: Option<&[f32]>,
    model_micros: &mut Vec<u128>,
    random: &mut Random,
) -> usize {
    match contestant {
        Contestant::Legacy | Contestant::Planner => 0,
        Contestant::Random => random.index(candidates.len()),
        Contestant::Offensive => candidates
            .iter()
            .position(|candidate| candidate.posture == Posture::Advance)
            .unwrap_or(0),
        Contestant::Defensive => candidates
            .iter()
            .position(|candidate| candidate.posture == Posture::Retreat)
            .unwrap_or(0),
        Contestant::Sacrifice => candidates
            .iter()
            .position(|candidate| {
                candidate.evidence.ally_deaths > 0 && candidate.evidence.allied_ghosts > 0
            })
            .unwrap_or(0),
        Contestant::Neural(policy) => {
            let start = std::time::Instant::now();
            let ranking = autopilot::rank(candidates, Some(policy));
            model_micros.push(start.elapsed().as_micros());
            ranking.first().map_or(0, |score| score.index)
        }
        Contestant::Teacher => scores
            .and_then(|scores| {
                scores
                    .iter()
                    .enumerate()
                    .max_by(|(a_index, a), (b_index, b)| {
                        a.total_cmp(b).then_with(|| b_index.cmp(a_index))
                    })
            })
            .map_or(0, |(index, _)| index),
    }
}

fn actor<'a>(state: &GameState, unit: &'a str) -> Actor<'a> {
    Actor {
        unit,
        expected_revision: state.revision,
        controller_epoch: state.controller_epoch,
        source: DecisionSource::Autopilot,
    }
}

pub(crate) fn pool(jobs: u8) -> Result<ThreadPool> {
    Ok(ThreadPoolBuilder::new()
        .num_threads(usize::from(jobs))
        .build()?)
}

const SPLIT_BIT: u64 = 1 << 63;

pub(crate) fn game_seed(seed_base: u64, index: u64, held_out: bool) -> u64 {
    (mix(seed_base ^ mix(index)) & !SPLIT_BIT) | if held_out { SPLIT_BIT } else { 0 }
}

fn seed_for(mut seed: u64, first: Team) -> u64 {
    let prefix = seed & SPLIT_BIT;
    loop {
        let first_roll = mix(seed.wrapping_add(0x9e37_79b9_7f4a_7c15)) & 1;
        if first_roll as usize == first.index() {
            return seed;
        }
        seed = ((seed.wrapping_add(1)) & !SPLIT_BIT) | prefix;
    }
}

pub(crate) fn mix(mut number: u64) -> u64 {
    number = (number ^ (number >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    number = (number ^ (number >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    number ^ (number >> 31)
}

pub(crate) struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        mix(self.0)
    }

    pub fn index(&mut self, upper: usize) -> usize {
        (self.next() % upper as u64) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_has_all_82_equal_size_pairs_and_disjoint_held_out_pairs() {
        let full = pairs(Suite::Calibration);
        assert_eq!(full.len(), 82);
        assert_eq!(pairs(Suite::Unequal).len(), 108);
        for size in 1..=3 {
            assert!(full
                .iter()
                .enumerate()
                .any(|(index, pair)| pair.a.len() == size && pair.is_held_out(index)));
        }
    }

    #[test]
    fn both_rulesets_share_each_seeded_deployment_and_initiative() {
        use fleetworks_contracts::bbk::RULESET_V2;
        use fleetworks_contracts::bbk::RULESET_V3;
        for first in Team::BOTH {
            let trial = Trial {
                rosters: [
                    vec![UnitKind::Banner, UnitKind::Bomber],
                    vec![UnitKind::Knight],
                ],
                seed: game_seed(7, 100, false),
                first,
                mode: Mode::Varied,
                scenario: Scenario::Open,
            };
            let (v2, _) = trial.setup(&RULESET_V2).unwrap();
            let (v3, _) = trial.setup(&RULESET_V3).unwrap();
            assert_eq!(v2.order, v3.order);
            assert_eq!(v2.rng, v3.rng);
            assert_eq!(v2.first_team, first);
            assert!(v2.units.iter().zip(v3.units).all(|(a, b)| a.cell == b.cell));
        }
    }
}
