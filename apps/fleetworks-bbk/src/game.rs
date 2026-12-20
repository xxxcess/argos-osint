//! The engine owns legality, observation boundaries, action costs and randomness.
use anyhow::{bail, ensure, Context, Result};
use fleetworks_bbk_contracts::{
    Command, Controller, DecisionSource, EventRecord, RosterEntry, Ruleset, SessionCreateRequest,
    SessionStatus, SimulationConfig, UnitKind, RULESET_V4,
};
use fleetworks_bbk_engine::{observed_policy, perspective, planner, Actor, GameState, Step};

pub struct Setup {
    pub teams: [Vec<RosterEntry>; 2],
}

impl Setup {
    pub fn new(opponent: bool) -> Self {
        Self {
            teams: [false, opponent].map(|auto| {
                [UnitKind::Knight, UnitKind::Bomber, UnitKind::Banner]
                    .map(|kind| RosterEntry::new(kind, auto))
                    .to_vec()
            }),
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
    ensure!(state.is_classic(), "Legacy objectives are read-only");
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
    let (command, receipt, step) = match input {
        Input::Resume => {
            ensure!(state.status == SessionStatus::Paused, "Match is not paused");
            let (state, events) = state
                .resume(&[])
                .map_err(|code| anyhow::anyhow!(code.message()))?;
            return Ok(Frame {
                state,
                events,
                actor: None,
                command: None,
                receipt: None,
                closed: None,
            });
        }
        Input::Play(command) => {
            ensure!(
                unit.controller == Controller::Manual,
                "The local planner controls this unit"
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
            actor.source = DecisionSource::Fallback;
            plan(state, rules, &actor)?
        }
    };
    Ok(Frame {
        state: step.state,
        events: step.events,
        actor: Some(unit.id.clone()),
        command: Some(command),
        receipt: Some(receipt),
        closed: step.closed.map(|turn| turn.snapshot),
    })
}

fn plan(state: &GameState, rules: &Ruleset, actor: &Actor<'_>) -> Result<(Command, String, Step)> {
    // Check candidates in order, without consulting hidden state or future RNG for scoring.
    if let Some(observation) = perspective::observe(state, actor.unit) {
        for candidate in observed_policy::candidates(&observation) {
            if let Ok(step) = state.apply(rules, actor, &candidate.command) {
                let reason = format!(
                    "Local planner v{} (learned opponent unavailable) · {} · score {}",
                    observed_policy::VERSION,
                    candidate.reason,
                    candidate.score
                );
                return Ok((candidate.command, reason, step));
            }
        }
    } else {
        let belief = perspective::belief_state(state, state.active_team);
        for plan in planner::shortlist(&belief, rules) {
            let Some(command) = plan.commands.first() else {
                continue;
            };
            if let Ok(step) = state.apply(rules, actor, command) {
                return Ok((
                    command.clone(),
                    format!("Local planner · {} · score {}", plan.summary(), plan.score),
                    step,
                ));
            }
        }
    }
    bail!("Planner found no legal action. The saved position has not changed.")
}
