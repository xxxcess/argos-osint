//! Unit and player views of the authoritative state.
//!
//! A projection never carries the RNG checkpoint, the canonical hash, or an
//! opponent bomb after its planting turn. The belief state used for planning
//! is built from the same permitted information, so two authoritative states
//! that look the same to a player plan the same way.

use fleetworks_contracts::bbk::AutopilotAvailability;
use fleetworks_contracts::bbk::BombView;
use fleetworks_contracts::bbk::FieldView;
use fleetworks_contracts::bbk::Fright;
use fleetworks_contracts::bbk::GhostView;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionView;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::UnitKind;
use fleetworks_contracts::bbk::UnitView;
use fleetworks_contracts::bbk::BBK_PROTOCOL_VERSION;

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

/// Project the state for one player.
#[must_use]
pub fn project(
    state: &GameState,
    viewer: Team,
    meta: &SessionMeta,
    autopilot: AutopilotAvailability,
) -> SessionView {
    let rules = Ruleset::for_version(state.ruleset).unwrap_or(Ruleset::current());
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
        first_team: state.first_team,
        active_unit: state.active_unit.clone(),
        order: state.order.clone(),
        upcoming: state.upcoming(6),
        units: state
            .units
            .iter()
            .map(|unit| unit_view(unit, state.field_radius(rules)))
            .collect(),
        bombs: state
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
            .collect(),
        outcome: state.outcome,
        controller_epoch: state.controller_epoch,
        autopilot,
    }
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
