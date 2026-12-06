//! Perspective-limited route generation, tactical evidence and numerical ranking.

use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::EventKind;
use fleetworks_contracts::bbk::Posture;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::Team;

use super::features;
use super::perspective;
use super::planner;
use super::planner::Plan;
use super::policy::Policy;
use super::policy::INPUTS;
use super::rules::Actor;
use super::rules::GameState;
use super::rules::Unit;

/// Version of the candidate pool and deterministic ordering used by the current policy.
pub const PLANNER_VERSION: u16 = 1;
/// Maximum number of jointly scored routes, including the option to end the turn.
pub const MAX_CANDIDATES: usize = 9;

/// Route effects estimated from the acting unit's permitted board view.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct RouteEvidence {
    pub destination: Cell,
    pub ap_cost: u8,
    pub enemy_damage: u16,
    pub ally_damage: u16,
    /// Projected counterattack damage at the final position.
    pub incoming_threat: u16,
    pub allied_ghosts: u8,
    pub enemy_ghosts: u8,
    pub ally_deaths: u8,
    pub enemy_deaths: u8,
    pub survives: bool,
}

impl RouteEvidence {
    fn original(active: &Unit) -> Self {
        Self {
            destination: active.cell,
            ap_cost: 0,
            enemy_damage: 0,
            ally_damage: 0,
            incoming_threat: 0,
            allied_ghosts: 0,
            enemy_ghosts: 0,
            ally_deaths: 0,
            enemy_deaths: 0,
            survives: true,
        }
    }

    fn record(&mut self, event: &EventKind, belief: &GameState, active: &Unit) {
        let ally = |id: &str| belief.unit(id).is_some_and(|unit| unit.team == active.team);
        match event {
            EventKind::Action { unit, ap_cost, .. } if unit == &active.id => {
                self.ap_cost = self.ap_cost.saturating_add(*ap_cost);
            }
            EventKind::Damage {
                target,
                shield_loss,
                health_loss,
                ..
            } => {
                let damage = u16::from(*shield_loss) + u16::from(*health_loss);
                if ally(target) {
                    self.ally_damage += damage;
                } else {
                    self.enemy_damage += damage;
                }
            }
            EventKind::GhostAcquired { banner, .. } => {
                if ally(banner) {
                    self.allied_ghosts += 1;
                } else {
                    self.enemy_ghosts += 1;
                }
            }
            EventKind::UnitDefeated { unit } => {
                if ally(unit) {
                    self.ally_deaths += 1;
                } else {
                    self.enemy_deaths += 1;
                }
            }
            _ => {}
        }
    }
}

/// A legal candidate with deterministic, versioned features and UI evidence.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Candidate {
    pub plan: Plan,
    pub posture: Posture,
    pub evidence: RouteEvidence,
    pub features: [f32; INPUTS],
}

impl Candidate {
    fn new(
        belief: &GameState,
        rules: &Ruleset,
        plan: Plan,
        inferred: Option<Posture>,
    ) -> Option<Self> {
        let active = belief.active()?;
        let mut evidence = RouteEvidence::original(active);
        let mut projected = belief.clone();
        for command in &plan.commands {
            let actor = Actor {
                unit: &active.id,
                expected_revision: projected.revision,
                controller_epoch: projected.controller_epoch,
                source: DecisionSource::Autopilot,
            };
            let step = projected.simulate(rules, &actor, command).ok()?;
            for event in &step.events {
                evidence.record(&event.kind, belief, active);
            }
            projected = step.state;
        }
        let after = projected.unit(&active.id)?;
        evidence.destination = after.cell;
        evidence.survives = after.alive;
        if after.alive && projected.status == SessionStatus::Active {
            evidence.incoming_threat =
                u16::try_from(planner::threat(&projected, rules, after)).unwrap_or(u16::MAX);
        }
        let posture = inferred.unwrap_or_else(|| {
            if plan.commands == [Command::EndTurn] {
                return Posture::EndTurn;
            }
            let safer =
                i64::from(evidence.incoming_threat) < planner::threat(belief, rules, active);
            let away = nearest_enemy(belief, active.team, after.cell)
                > nearest_enemy(belief, active.team, active.cell);
            if evidence.survives && evidence.enemy_damage == 0 && (safer || away) {
                Posture::Retreat
            } else {
                Posture::Advance
            }
        });
        Some(Self {
            features: features::encode(belief, rules, active, &plan, posture, evidence),
            plan,
            posture,
            evidence,
        })
    }
}

fn nearest_enemy(state: &GameState, team: Team, cell: Cell) -> u8 {
    state
        .units
        .iter()
        .filter(|unit| unit.alive && unit.team != team)
        .map(|unit| unit.cell.distance(cell))
        .min()
        .unwrap_or(0)
}

/// Generate offensive, defensive and End Turn routes together. The first candidate
/// is the deterministic choice, with the recorded V1/V2 planner retained for old games.
#[must_use]
pub fn candidates(state: &GameState) -> Vec<Candidate> {
    let Some(unit) = state
        .active()
        .filter(|_| state.status == SessionStatus::Active)
    else {
        return Vec::new();
    };
    let Some(rules) = Ruleset::for_version(state.ruleset) else {
        return Vec::new();
    };
    let belief = perspective::belief_state(state, unit.team);
    let open = planner::policy_routes(&belief, rules);
    let end = Plan {
        commands: vec![Command::EndTurn],
        score: planner::end_turn_value(&belief, rules).unwrap_or_default(),
    };
    let (fallback, fallback_posture) = if rules.version < 3 {
        let (posture, advance, retreat, _) = planner::best_posture(&belief, rules);
        let legacy = match posture {
            Posture::Advance => advance.routes.into_iter().next(),
            Posture::Retreat => retreat.routes.into_iter().next(),
            Posture::EndTurn => Some(end.clone()),
        };
        (legacy.unwrap_or_else(|| end.clone()), Some(posture))
    } else {
        let top = open
            .first()
            .filter(|(plan, _)| plan.score > end.score)
            .map(|(plan, _)| plan.clone())
            .unwrap_or_else(|| end.clone());
        (top, None)
    };
    let mut result = Vec::with_capacity(MAX_CANDIDATES);
    push_candidate(&mut result, &belief, rules, &fallback, fallback_posture);
    push_candidate(&mut result, &belief, rules, &end, Some(Posture::EndTurn));

    let mut defense: Vec<_> = open.iter().collect();
    defense.sort_by_cached_key(|(_, projected)| {
        std::cmp::Reverse(planner::withdrawal_value(projected, rules, unit))
    });
    for (plan, _) in defense.into_iter().take(4) {
        if result
            .iter()
            .filter(|entry| entry.posture == Posture::Retreat)
            .count()
            >= 2
        {
            break;
        }
        let candidate = Candidate::new(&belief, rules, plan.clone(), None);
        if let Some(entry) = candidate.filter(|value| value.posture == Posture::Retreat) {
            push_distinct(&mut result, entry);
        }
    }

    // Retain one high-impact sacrifice if the beam found one. This gives both search
    // and the policy a chance to compare immediate damage with lost material.
    let mut risky = open
        .iter()
        .filter(|(_, projected)| {
            let ally_defeated = belief.units.iter().any(|ally| {
                ally.alive
                    && ally.team == unit.team
                    && projected.unit(&ally.id).is_some_and(|after| !after.alive)
            });
            ally_defeated
                || projected.unit(&unit.id).is_some_and(|after| {
                    after.alive
                        && projected.status == SessionStatus::Active
                        && planner::threat(projected, rules, after)
                            >= i64::from(after.health + after.shield)
                })
        })
        .map(|(plan, _)| plan)
        .filter_map(|plan| Candidate::new(&belief, rules, plan.clone(), None))
        .filter(|entry| entry.evidence.enemy_damage > 0 || entry.evidence.allied_ghosts > 0);
    if let Some(risky) = risky.next() {
        push_distinct(&mut result, risky);
    }

    for (plan, _) in &open {
        if result.len() >= MAX_CANDIDATES {
            break;
        }
        if let Some(entry) = Candidate::new(&belief, rules, plan.clone(), None) {
            push_distinct(&mut result, entry);
        }
    }
    result
}

fn push_candidate(
    result: &mut Vec<Candidate>,
    belief: &GameState,
    rules: &Ruleset,
    plan: &Plan,
    posture: Option<Posture>,
) {
    if let Some(candidate) = Candidate::new(belief, rules, plan.clone(), posture) {
        if !result
            .iter()
            .any(|other| other.plan.commands == plan.commands)
        {
            result.push(candidate);
        }
    }
}

fn push_distinct(result: &mut Vec<Candidate>, candidate: Candidate) {
    let unique = result.iter().all(|other| {
        other.plan.commands != candidate.plan.commands
            && (other.evidence != candidate.evidence
                || other.posture != candidate.posture
                || other.plan.commands.len() != candidate.plan.commands.len()
                || non_move(&other.plan).ne(non_move(&candidate.plan)))
    });
    if unique {
        result.push(candidate);
    }
}

fn non_move(plan: &Plan) -> impl Iterator<Item = &Command> {
    plan.commands
        .iter()
        .filter(|cmd| !matches!(cmd, Command::Move { .. }))
}

/// A candidate's stable index and optional neural ranking score.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ScoredCandidate {
    pub index: usize,
    pub score: Option<f32>,
}

/// Score all routes in a single pool before deriving their posture. Ties preserve
/// deterministic order. A missing model or invalid score keeps planner order.
#[must_use]
pub fn rank(candidates: &[Candidate], model: Option<&Policy>) -> Vec<ScoredCandidate> {
    let neural = model.and_then(|model| {
        candidates
            .iter()
            .enumerate()
            .map(|(index, candidate)| {
                let score = model.score(&candidate.features);
                score.is_finite().then_some(ScoredCandidate {
                    index,
                    score: Some(score),
                })
            })
            .collect::<Option<Vec<_>>>()
    });
    match neural {
        Some(mut ranked) => {
            ranked.sort_by(|a, b| {
                b.score
                    .partial_cmp(&a.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            ranked
        }
        None => (0..candidates.len())
            .map(|index| ScoredCandidate { index, score: None })
            .collect(),
    }
}
