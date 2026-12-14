//! Unit and player views of the authoritative state.
//!
//! A projection never carries the RNG checkpoint, the canonical hash, or an
//! opponent bomb after its planting turn. The belief state used for planning
//! is built from the same permitted information, so two authoritative states
//! that look the same to a player plan the same way.

use std::collections::BTreeMap;

use fleetworks_contracts::bbk::AutopilotAvailability;
use fleetworks_contracts::bbk::BoardEnvironment;
use fleetworks_contracts::bbk::BombView;
use fleetworks_contracts::bbk::EventKind;
use fleetworks_contracts::bbk::EventRecord;
use fleetworks_contracts::bbk::FieldView;
use fleetworks_contracts::bbk::Fright;
use fleetworks_contracts::bbk::GhostView;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionView;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::UnitKind;
use fleetworks_contracts::bbk::UnitView;
use fleetworks_contracts::bbk::BBK_PROTOCOL_VERSION;
use serde::Serialize;

use super::rules::Bomb;
use super::rules::GameState;
use super::rules::Rng;
use super::rules::Unit;

/// First placeholder bomb number used by planning.
const PLANNED_BOMB_BASE: u32 = 1_000_000;

/// Whether `viewer` may see `bomb` at the state's current turn.
#[must_use]
pub fn bomb_visible(state: &GameState, bomb: &Bomb, viewer: Team) -> bool {
    bomb.team == viewer || bomb.planted_turn == state.turn
}

fn fright(unit: &Unit) -> Fright {
    match (unit.fright_active, unit.fright_pending) {
        (false, false) => Fright::None,
        (false, true) => Fright::Pending,
        (true, false) => Fright::Active,
        (true, true) => Fright::ActiveAndPending,
    }
}

fn unit_view(unit: &Unit, radius: u8) -> UnitView {
    UnitView {
        id: unit.id.clone(),
        team: unit.team,
        kind: unit.kind,
        cell: unit.cell,
        health: unit.health,
        shield: unit.shield,
        ap: unit.ap,
        alive: unit.alive,
        controller: unit.controller,
        fright: fright(unit),
        free_steps: unit.free_steps,
        attacks: unit.attacks_this_turn,
        field: (unit.kind == UnitKind::Banner).then(|| FieldView {
            active: unit.field_active,
            radius,
            ghosts: unit
                .ghosts
                .iter()
                .map(|ghost| GhostView {
                    slot: ghost.slot,
                    ready: ghost.ready,
                    pending: ghost.pending,
                })
                .collect(),
        }),
    }
}

/// Session metadata a projection carries alongside the board.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionMeta {
    pub session: String,
    pub name: String,
    pub created_at: String,
}

/// Unit-local information available to a live or offline simulation policy.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct UnitObservation {
    pub unit: UnitView,
    pub board: BoardEnvironment,
    pub units: Vec<UnitView>,
    pub bombs: Vec<BombView>,
    pub ruleset: u16,
}

/// Observe the selected unit without copying hidden state or ally memories.
#[must_use]
pub fn observe(state: &GameState, observer: &str) -> Option<UnitObservation> {
    let environment = state.environment.as_ref()?;
    let unit = state.unit(observer)?;
    let visible = environment.visible_cells(unit);
    let visible_units: Vec<_> = state
        .units
        .iter()
        .filter(|other| other.id == observer || (other.alive && visible.contains(other.cell)))
        .collect();
    let rules = Ruleset::for_version(state.ruleset)?;
    let radius = state.field_radius(rules);
    let mut bombs = BTreeMap::new();
    for bomb in state
        .bombs
        .iter()
        .filter(|bomb| bomb.planted_turn == state.turn && visible.contains(bomb.cell))
    {
        // Canonical BM numbers reveal unseen planting. Same-team placements in the
        // same cell and turn share a visible hazard with one fuse deadline.
        let id = format!("{}:{}:{}", bomb.team.label(), bomb.planted_turn, bomb.cell);
        bombs.entry(id.clone()).or_insert(BombView {
            id,
            team: bomb.team,
            cell: bomb.cell,
            fuse_ends_turn: bomb.fuse_ends_turn,
            public: true,
        });
    }
    Some(UnitObservation {
        unit: unit_view(unit, radius),
        board: environment.project(
            Some(unit),
            visible,
            &visible_units,
            state.active().map(|active| active.controller),
            state.turn,
        ),
        units: visible_units
            .into_iter()
            .map(|unit| unit_view(unit, radius))
            .collect(),
        bombs: bombs.into_values().collect(),
        ruleset: state.ruleset,
    })
}

/// Project the state for one player.
#[must_use]
pub fn project(
    state: &GameState,
    viewer: Team,
    meta: &SessionMeta,
    autopilot: AutopilotAvailability,
) -> SessionView {
    let observer = state.active().filter(|unit| unit.team == viewer);
    project_board(state, viewer, observer, meta, autopilot)
}

/// Project a neutral board with both rosters and no bombs or player observations.
#[must_use]
pub fn project_public(
    state: &GameState,
    viewer: Team,
    meta: &SessionMeta,
    autopilot: AutopilotAvailability,
) -> SessionView {
    let mut view = project_board(state, viewer, None, meta, autopilot);
    if state.has_unit_observations() {
        let rules = Ruleset::for_version(state.ruleset).unwrap_or(Ruleset::current());
        let radius = state.field_radius(rules);
        view.units = state
            .units
            .iter()
            .map(|unit| unit_view(unit, radius))
            .collect();
    }
    view.public_view = true;
    view.bombs.clear();
    view
}

/// Project a recorded frame from the named unit's perspective.
#[must_use]
pub fn project_for_unit(
    state: &GameState,
    observer: &str,
    meta: &SessionMeta,
    autopilot: AutopilotAvailability,
) -> Option<SessionView> {
    let unit = state.unit(observer)?;
    Some(project_board(state, unit.team, Some(unit), meta, autopilot))
}

fn project_board(
    state: &GameState,
    viewer: Team,
    observer: Option<&Unit>,
    meta: &SessionMeta,
    autopilot: AutopilotAvailability,
) -> SessionView {
    let rules = Ruleset::for_version(state.ruleset).unwrap_or(Ruleset::current());
    let (environment, units, bombs, upcoming) = if state.has_unit_observations() {
        let observation = observer.and_then(|unit| observe(state, &unit.id));
        if let Some(observation) = observation {
            (
                Some(observation.board),
                observation.units,
                observation.bombs,
                Vec::new(),
            )
        } else {
            let environment = state.environment.as_ref().map(|env| {
                env.project(
                    None,
                    Default::default(),
                    &[],
                    state.active().map(|unit| unit.controller),
                    state.turn,
                )
            });
            (environment, Vec::new(), Vec::new(), Vec::new())
        }
    } else {
        let units = state
            .units
            .iter()
            .map(|unit| unit_view(unit, state.field_radius(rules)))
            .collect();
        let bombs = state
            .bombs
            .iter()
            .filter(|bomb| bomb_visible(state, bomb, viewer))
            .map(|bomb| BombView {
                id: bomb.id.clone(),
                team: bomb.team,
                cell: bomb.cell,
                fuse_ends_turn: bomb.fuse_ends_turn,
                public: bomb.planted_turn == state.turn,
            })
            .collect();
        (None, units, bombs, state.upcoming(6))
    };
    SessionView {
        v: BBK_PROTOCOL_VERSION,
        session: meta.session.clone(),
        name: meta.name.clone(),
        created_at: meta.created_at.clone(),
        ruleset_version: state.ruleset,
        revision: state.revision,
        turn: state.turn,
        status: state.status,
        perspective: viewer,
        public_view: false,
        first_team: state.first_team,
        active_unit: state.active_unit.clone(),
        order: state.order.clone(),
        upcoming,
        units,
        bombs,
        outcome: state.outcome,
        controller_epoch: state.controller_epoch,
        autopilot,
        environment,
    }
}

/// Project receipts from one unit's perspective. Version-4 canonical events stay private.
///
/// Fields that need action-time sight or identify a hidden cause remain in private
/// replay. The visible board is reconciled from the following observation snapshot.
#[must_use]
pub fn project_events(
    state: &GameState,
    observer: Option<&str>,
    events: &[EventRecord],
) -> Vec<EventRecord> {
    if !state.has_unit_observations() {
        return events.to_vec();
    }
    project_observed_events(observer, events)
}

/// Withhold private action details and canonical sequence gaps from every Public replay.
#[must_use]
pub fn project_public_events(events: &[EventRecord]) -> Vec<EventRecord> {
    project_observed_events(None, events)
}

fn project_observed_events(observer: Option<&str>, events: &[EventRecord]) -> Vec<EventRecord> {
    let mut projected = Vec::new();
    let mut sequence = BTreeMap::new();
    let mut offsets = BTreeMap::<(u64, bool), u64>::new();
    for event in events {
        let visible = match &event.kind {
            EventKind::SessionCreated { .. }
            | EventKind::GameOver { .. }
            | EventKind::Paused
            | EventKind::Resumed { .. }
            | EventKind::TurnEnded { .. }
            | EventKind::SuddenDeath { .. } => true,
            EventKind::Action { unit, .. }
            | EventKind::TurnStarted { unit, .. }
            | EventKind::Moved { unit, .. }
            | EventKind::FieldChanged { unit, .. }
            | EventKind::ShieldRecovered { unit, .. }
            | EventKind::FrightExpired { unit }
            | EventKind::UnitDefeated { unit }
            | EventKind::ControllerChanged { unit, .. }
            | EventKind::Damage { target: unit, .. } => observer == Some(unit.as_str()),
            _ => false,
        };
        if visible {
            let parent = event.parent.and_then(|id| sequence.get(&id).copied());
            // A gap in canonical sequence IDs would expose hidden effects. Use only
            // public turn/revision coordinates and the local projected order instead.
            // The following turn's start can share this revision while being read
            // from another replay frame, so allocate it its own sequence range.
            let starts_turn = matches!(
                event.kind,
                EventKind::TurnStarted { .. } | EventKind::SuddenDeath { .. }
            );
            let offset = offsets.entry((event.revision, starts_turn)).or_default();
            *offset += 1;
            let seq = event
                .revision
                .saturating_mul(4096)
                .saturating_add(u64::from(starts_turn) * 2048)
                .saturating_add(*offset);
            sequence.insert(event.seq, seq);
            projected.push(EventRecord {
                seq,
                parent,
                ..event.clone()
            });
        }
    }
    projected
}

/// The state as `viewer` knows it: hidden bombs removed, RNG and counters zeroed.
#[must_use]
pub fn belief_state(state: &GameState, viewer: Team) -> GameState {
    let mut belief = state.clone();
    belief
        .bombs
        .retain(|bomb| bomb_visible(state, bomb, viewer));
    belief.rng = Rng::default();
    belief.event_seq = 0;
    // The planted-bomb counter would reveal hidden bombs; planned bombs get placeholder IDs.
    belief.next_bomb = PLANNED_BOMB_BASE;
    belief
}

#[cfg(test)]
mod public_tests {
    use fleetworks_contracts::bbk::Cell;
    use fleetworks_contracts::bbk::RosterEntry;
    use fleetworks_contracts::bbk::SimulationConfig;

    use super::project_public;
    use super::AutopilotAvailability;
    use super::Bomb;
    use super::GameState;
    use super::SessionMeta;
    use super::Team;
    use super::UnitKind;

    #[test]
    fn public_projection_keeps_both_rosters_and_omits_bombs() {
        let (mut state, _) = GameState::new_with_simulation(
            &[RosterEntry::new(UnitKind::Bomber, false)],
            &[RosterEntry::new(UnitKind::Bomber, false)],
            9,
            SimulationConfig::default(),
        );
        let planter = state.active().unwrap().clone();
        state.bombs.push(Bomb {
            id: "BM1".to_owned(),
            team: planter.team,
            planter: planter.id,
            cell: Cell::new(6, 6),
            planted_turn: state.turn,
            fuse_ends_turn: state.turn + 3,
        });
        for viewer in [Team::P1, Team::P2] {
            let view = project_public(
                &state,
                viewer,
                &SessionMeta::default(),
                AutopilotAvailability::ready(),
            );
            assert!(view.public_view);
            assert_eq!(view.units.len(), state.units.len());
            assert!(view.units.iter().any(|unit| unit.team == Team::P1));
            assert!(view.units.iter().any(|unit| unit.team == Team::P2));
            assert_eq!(view.active_unit, state.active_unit);
            assert!(view.bombs.is_empty());
            let environment = view.environment.unwrap();
            assert!(environment.observer.is_none());
            assert!(environment.visible_cells.is_empty());
            assert!(environment.last_seen_bombs.is_empty());
        }
    }
}
