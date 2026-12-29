//! The engine owns legality, observation boundaries, action costs and randomness.
use anyhow::{bail, ensure, Context, Result};
use fleetworks_bbk_contracts::telemetry::Decision;
use fleetworks_bbk_contracts::{
    Command, Controller, DecisionSource, EventRecord, GameMode, RosterEntry, Ruleset,
    SessionCreateRequest, SessionStatus, SimulationConfig, UnitKind, RULESET_V4,
};
use fleetworks_bbk_engine::{
    decision, observed_policy, perspective, planner, Actor, GameState, Step,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pilot {
    Human,
    Planner,
    Neural,
}

impl Pilot {
    pub fn label(self) -> &'static str {
        match self {
            Self::Human => "Human",
            Self::Planner => "Local planner",
            Self::Neural => "BBK neural net",
        }
    }
}

pub struct Setup {
    pub neural_slots: std::collections::BTreeSet<(usize, usize)>,
    pub teams: [Vec<RosterEntry>; 2],
}

impl Setup {
    pub fn new(opponent: bool) -> Self {
        Self {
            neural_slots: Default::default(),
            teams: [false, opponent].map(|auto| {
                [UnitKind::Knight, UnitKind::Bomber, UnitKind::Banner]
                    .map(|kind| RosterEntry::new(kind, auto))
                    .to_vec()
            }),
        }
    }

    pub fn pilot(&self, team: usize, slot: usize) -> Pilot {
        if !self.teams[team][slot].autopilot {
            Pilot::Human
        } else if self.neural_slots.contains(&(team, slot)) {
            Pilot::Neural
        } else {
            Pilot::Planner
        }
    }

    pub fn set_pilot(&mut self, team: usize, slot: usize, pilot: Pilot) {
        self.teams[team][slot].autopilot = pilot != Pilot::Human;
        if pilot == Pilot::Neural {
            self.neural_slots.insert((team, slot));
        } else {
            self.neural_slots.remove(&(team, slot));
        }
    }

    pub fn start(&self, seed: u64) -> Result<Frame> {
        let request = SessionCreateRequest {
            request_id: seed.to_string(),
            name: None,
            p1: self.teams[0].clone(),
            p2: self.teams[1].clone(),
            simulation: Some(SimulationConfig::default()),
        };
        request
            .validate(&RULESET_V4)
            .map_err(|err| anyhow::anyhow!("{err}"))?;
        let (state, events) = GameState::new(&RULESET_V4, &request.p1, &request.p2, seed);
        Ok(Frame {
            state,
            events,
            actor: None,
            command: None,
            receipt: None,
            closed: None,
        })
    }
}

pub enum Input {
    Play(Command),
    Plan,
    Resume,
}

pub struct Frame {
    pub state: GameState,
    pub events: Vec<EventRecord>,
    pub actor: Option<String>,
    pub command: Option<Command>,
    pub receipt: Option<String>,
    pub closed: Option<GameState>,
}

pub fn transition(state: &GameState, expected: u64, input: Input) -> Result<Frame> {
    scored_transition(state, expected, input, false).map(|(frame, _)| frame)
}

/// Keep ephemeral decision data outside both persisted frames and previews.
pub fn scored_transition(
    state: &GameState,
    expected: u64,
    input: Input,
    neural: bool,
) -> Result<(Frame, Option<Decision>)> {
    ensure!(state.is_classic(), "This match is unavailable in Classic");
    ensure!(
        expected == state.revision,
        "Stale move. Resume to reload the saved position."
    );
    let rules = Ruleset::for_version(state.ruleset).context("Unknown recorded rules")?;
    let unit = state.active().context("This match has ended")?;
    let mut actor = Actor {
        unit: &unit.id,
        expected_revision: expected,
        controller_epoch: state.controller_epoch,
        source: DecisionSource::Manual,
    };
    let mut decision = None;
    let (command, receipt, step) = match input {
        Input::Resume => {
            ensure!(state.status == SessionStatus::Paused, "Match is not paused");
            let (state, events) = state
                .resume(&[])
                .map_err(|code| anyhow::anyhow!(code.message()))?;
            return Ok((
                Frame {
                    state,
                    events,
                    actor: None,
                    command: None,
                    receipt: None,
                    closed: None,
                },
                None,
            ));
        }
        Input::Play(command) => {
            ensure!(
                unit.controller == Controller::Manual,
                "Autopilot controls this unit"
            );
            if let Some(visible) = perspective::observe(state, &unit.id) {
                ensure!(
                    observed_policy::observes_target(&visible, &command),
                    "Choose a visible target"
                );
            }
            let step = state
                .apply(rules, &actor, &command)
                .map_err(|code| anyhow::anyhow!(code.message()))?;
            (command, "Chosen by the local player".to_owned(), step)
        }
        Input::Plan => {
            ensure!(
                unit.controller == Controller::Autopilot,
                "This unit is under manual control"
            );
            if neural {
                actor.source = DecisionSource::Autopilot;
            } else {
                actor.source = DecisionSource::Fallback;
            }
            plan(state, rules, &mut actor, &mut decision)?
        }
    };
    Ok((
        Frame {
            state: step.state,
            events: step.events,
            actor: Some(unit.id.clone()),
            command: Some(command),
            receipt: Some(receipt),
            closed: step.closed.map(|turn| turn.snapshot),
        },
        decision,
    ))
}

fn plan(
    state: &GameState,
    rules: &Ruleset,
    actor: &mut Actor<'_>,
    signal: &mut Option<Decision>,
) -> Result<(Command, String, Step)> {
    let neural = actor.source == DecisionSource::Autopilot;
    let planner = if neural {
        "Local planner (neural fallback)"
    } else {
        "Local planner"
    };
    if let Some(observation) = perspective::observe(state, actor.unit) {
        let candidates = observed_policy::candidates(&observation);
        if neural {
            if let Some(scores) = crate::neural::scores(&observation, &candidates)
                .filter(|s| s.len() == candidates.len() && s.iter().all(|v| v.is_finite()))
            {
                let mut order: Vec<_> = (0..scores.len()).collect();
                order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
                for &index in &order {
                    let pick = &candidates[index];
                    if let Ok(step) = state.apply(rules, actor, &pick.command) {
                        use fleetworks_bbk_contracts::telemetry::{Basis, Mode};
                        if let Some(&other) = order.iter().find(|&&i| i != index) {
                            let pair = [other, index];
                            let values = pair.map(|i| f64::from(scores[i]));
                            let rejected = other == order[0];
                            *signal = Some(Decision {
                                mode: Mode::Classic,
                                options: pair.map(|i| decision::choice(&candidates[i].command)),
                                before: rejected.then_some(values),
                                after: (!rejected).then_some(values),
                                initial: rejected.then_some(0),
                                winner: 1,
                                basis: if rejected {
                                    Basis::Legality
                                } else {
                                    Basis::Neural
                                },
                            });
                        }
                        return Ok((
                            pick.command.clone(),
                            format!("BBK neural net · {}", pick.reason),
                            step,
                        ));
                    }
                }
                bail!("No legal neural action. The saved position has not changed.")
            }
            actor.source = DecisionSource::Fallback;
        }
        for (index, candidate) in candidates.iter().enumerate() {
            if let Ok(step) = state.apply(rules, actor, &candidate.command) {
                let reason = format!("{planner} · {}", candidate.reason);
                *signal = decision::planner(GameMode::Classic, &candidates, index);
                return Ok((candidate.command.clone(), reason, step));
            }
        }
    } else {
        actor.source = DecisionSource::Fallback;
        let belief = perspective::belief_state(state, state.active_team);
        let plans = planner::shortlist(&belief, rules);
        for (index, plan) in plans.iter().enumerate() {
            let Some(command) = plan.commands.first() else {
                continue;
            };
            if let Ok(step) = state.apply(rules, actor, command) {
                *signal = decision::legacy(&plans, index);
                return Ok((
                    command.clone(),
                    format!("{planner} · {}", plan.summary()),
                    step,
                ));
            }
        }
    }
    bail!("Planner found no legal action. The saved position has not changed.")
}
