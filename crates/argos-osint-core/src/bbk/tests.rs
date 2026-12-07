//! Rule boundaries, timing, visibility, replay and planning determinism.

use fleetworks_contracts::bbk::AutopilotAvailability;
use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::Controller;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::EventKind;
use fleetworks_contracts::bbk::ExplosionCause;
use fleetworks_contracts::bbk::GhostTrigger;
use fleetworks_contracts::bbk::Outcome;
use fleetworks_contracts::bbk::RejectionCode;
use fleetworks_contracts::bbk::RosterEntry;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::UnitControl;
use fleetworks_contracts::bbk::UnitKind;

use super::autopilot;
use super::graph;
use super::perspective;
use super::planner;
use super::rules::Actor;
use super::rules::Bomb;
use super::rules::GameState;
use super::rules::Rng;
use super::rules::Step;
use super::rules::Unit;

use UnitKind::Banner;
use UnitKind::Bomber;
use UnitKind::Knight;

/// The original v1 rules: the legacy tests below pin v1 behavior for replay.
fn rules() -> &'static Ruleset {
    Ruleset::for_version(1).expect("v1 stays available for replay")
}

fn v2() -> &'static Ruleset {
    Ruleset::for_version(2).expect("v2 stays available for replay")
}

fn game_v2(p1: &[UnitKind], p2: &[UnitKind]) -> GameState {
    GameState::new(v2(), &roster(p1), &roster(p2), seed_for(Team::P1)).0
}

fn rules_of(state: &GameState) -> &'static Ruleset {
    Ruleset::for_version(state.ruleset).expect("known ruleset")
}

fn roster(kinds: &[UnitKind]) -> Vec<RosterEntry> {
    kinds
        .iter()
        .map(|&kind| RosterEntry::new(kind, false))
        .collect()
}

fn seed_for(first: Team) -> u64 {
    (0..64)
        .find(|&seed| {
            GameState::new(rules(), &roster(&[Knight]), &roster(&[Knight]), seed)
                .0
                .first_team
                == first
        })
        .expect("a seed for each first player")
}

fn game(p1: &[UnitKind], p2: &[UnitKind]) -> GameState {
    GameState::new(rules(), &roster(p1), &roster(p2), seed_for(Team::P1)).0
}

fn unit<'a>(state: &'a GameState, id: &str) -> &'a Unit {
    state.unit(id).expect("unit exists")
}

fn unit_mut<'a>(state: &'a mut GameState, id: &str) -> &'a mut Unit {
    state
        .units
        .iter_mut()
        .find(|unit| unit.id == id)
        .expect("unit exists")
}

fn place(state: &mut GameState, id: &str, x: u8, y: u8) {
    unit_mut(state, id).cell = Cell::new(x, y);
}

/// Make `id` the active unit with a fresh turn's AP (test setup only).
fn activate(state: &mut GameState, id: &str) {
    let team = unit(state, id).team;
    state.active_unit = Some(id.to_owned());
    state.active_team = team;
    let unit = unit_mut(state, id);
    unit.ap = 5;
    unit.free_steps = u8::from(unit.kind == Knight);
    unit.damaged_this_turn = false;
}

fn try_act(state: &GameState, command: Command) -> Result<Step, RejectionCode> {
    let id = state.active_unit.clone().expect("an active unit");
    state.apply(
        rules_of(state),
        &Actor {
            unit: &id,
            expected_revision: state.revision,
            controller_epoch: state.controller_epoch,
            source: DecisionSource::Manual,
        },
        &command,
    )
}

fn act(state: &mut GameState, command: Command) -> Step {
    let step =
        try_act(state, command.clone()).unwrap_or_else(|code| panic!("{command:?}: {code:?}"));
    *state = step.state.clone();
    step
}

fn mv(state: &mut GameState, x: u8, y: u8) -> Step {
    act(
        state,
        Command::Move {
            to: Cell::new(x, y),
        },
    )
}

fn seed_with_roll(success: bool) -> Rng {
    (0..10_000)
        .map(Rng::new)
        .find(|rng| (rng.peek_percent() < rules().frighten_percent) == success)
        .expect("a seed for each outcome")
}

fn count(
    events: &[fleetworks_contracts::bbk::EventRecord],
    pred: impl Fn(&EventKind) -> bool,
) -> usize {
    events.iter().filter(|event| pred(&event.kind)).count()
}

#[test]
fn deploy_assigns_stable_duplicate_ids_symmetric_cells_and_records_the_draw() {
    let (state, events) = GameState::new(
        rules(),
        &roster(&[Knight, Knight, Bomber]),
        &roster(&[Banner]),
        seed_for(Team::P2),
    );
    assert_eq!(state.order[0], vec!["P1-K1", "P1-K2", "P1-B1"]);
    assert_eq!(state.order[1], vec!["P2-F1"]);
    for unit in &state.units {
        assert_eq!(unit.health, 5);
        assert_eq!(unit.shield, u8::from(unit.kind == Knight));
    }
    let p1 = unit(&state, "P1-K1").cell;
    assert_eq!(p1.y, 12);
    assert_eq!(unit(&state, "P2-F1").cell, Cell::new(13 - 6, 1));
    assert_eq!(state.first_team, Team::P2);
    assert_eq!(state.active_unit.as_deref(), Some("P2-F1"));
    assert_eq!(state.turn, 1);
    assert_eq!(unit(&state, "P2-F1").ap, 5);
    assert!(matches!(
        events[0].kind,
        EventKind::SessionCreated {
            first_team: Team::P2,
            ..
        }
    ));
    assert_eq!(unit(&state, "P2-F1").ghosts.len(), 2);
}

#[test]
fn schedule_alternates_players_and_skips_defeated_units_in_locked_order() {
    let mut state = game(&[Knight, Knight], &[Bomber]);
    assert_eq!(state.active_unit.as_deref(), Some("P1-K1"));
    act(&mut state, Command::EndTurn);
    assert_eq!(state.active_unit.as_deref(), Some("P2-B1"));
    act(&mut state, Command::EndTurn);
    assert_eq!(state.active_unit.as_deref(), Some("P1-K2"));
    act(&mut state, Command::EndTurn);
    unit_mut(&mut state, "P1-K2").alive = false;
    act(&mut state, Command::EndTurn);
    // K2 is defeated, so P1 cycles back to K1.
    assert_eq!(state.active_unit.as_deref(), Some("P1-K1"));
    assert_eq!(state.upcoming(2), vec!["P2-B1", "P1-K1"]);
}

#[test]
fn movement_costs_one_ap_knight_first_step_is_free_and_ap_limits_steps() {
    let mut state = game(&[Knight], &[Bomber]);
    place(&mut state, "P1-K1", 5, 10);
    let first = mv(&mut state, 5, 9);
    assert!(first.events.iter().any(|event| matches!(
        event.kind,
        EventKind::Moved {
            free_step: true,
            ..
        }
    )));
    assert_eq!(unit(&state, "P1-K1").ap, 5);
    for y in (4..9).rev() {
        mv(&mut state, 5, y);
    }
    assert_eq!(unit(&state, "P1-K1").ap, 0);
    let before = state.clone();
    assert_eq!(
        try_act(
            &state,
            Command::Move {
                to: Cell::new(5, 3)
            }
        ),
        Err(RejectionCode::InsufficientAp)
    );
    assert_eq!(state, before, "a rejection changes nothing");
    let mut bomber = game(&[Bomber], &[Knight]);
    place(&mut bomber, "P1-B1", 5, 10);
    mv(&mut bomber, 5, 9);
    assert_eq!(unit(&bomber, "P1-B1").ap, 4);
}

#[test]
fn movement_rejects_diagonal_occupied_off_board_and_rooted_moves() {
    let mut state = game(&[Knight], &[Knight]);
    place(&mut state, "P1-K1", 0, 0);
    place(&mut state, "P2-K1", 1, 0);
    assert_eq!(
        try_act(
            &state,
            Command::Move {
                to: Cell::new(1, 1)
            }
        )
        .unwrap_err(),
        RejectionCode::NotAdjacent
    );
    assert_eq!(
        try_act(
            &state,
            Command::Move {
                to: Cell::new(1, 0)
            }
        )
        .unwrap_err(),
        RejectionCode::Occupied
    );
    assert_eq!(
        try_act(
            &state,
            Command::Move {
                to: Cell::new(14, 0)
            }
        )
        .unwrap_err(),
        RejectionCode::OutOfBoard
    );
    let mut banner = game(&[Banner], &[Knight]);
    act(&mut banner, Command::FieldOn);
    assert_eq!(unit(&banner, "P1-F1").ap, 2);
    let cell = unit(&banner, "P1-F1").cell;
    assert_eq!(
        try_act(
            &banner,
            Command::Move {
                to: Cell::new(cell.x, cell.y - 1)
            }
        )
        .unwrap_err(),
        RejectionCode::Rooted
    );
    act(&mut banner, Command::FieldOff);
    assert_eq!(unit(&banner, "P1-F1").ap, 1);
    mv(&mut banner, cell.x, cell.y - 1);
    assert_eq!(unit(&banner, "P1-F1").ap, 0);
}

#[test]
fn knight_attack_costs_one_ap_reaches_range_one_and_consumes_shield_first() {
    let mut state = game(&[Knight], &[Knight]);
    place(&mut state, "P1-K1", 5, 5);
    place(&mut state, "P2-K1", 5, 7);
    let target = Command::Attack {
        target: "P2-K1".into(),
    };
    assert_eq!(
        try_act(&state, target.clone()).unwrap_err(),
        RejectionCode::OutOfRange
    );
    mv(&mut state, 5, 6);
    let step = act(&mut state, target.clone());
    assert!(step.events.iter().any(|event| matches!(
        event.kind,
        EventKind::Damage {
            shield_loss: 1,
            health_loss: 0,
            ..
        }
    )));
    act(&mut state, target.clone());
    assert_eq!(
        (unit(&state, "P2-K1").shield, unit(&state, "P2-K1").health),
        (0, 4)
    );
    assert_eq!(unit(&state, "P1-K1").ap, 3);
    assert_eq!(
        try_act(
            &state,
            Command::Attack {
                target: "P1-K1".into()
            }
        )
        .unwrap_err(),
        RejectionCode::InvalidTarget
    );
    let bomber = game(&[Bomber], &[Knight]);
    assert_eq!(
        try_act(&bomber, target).unwrap_err(),
        RejectionCode::WrongUnitKind
    );
}

#[test]
fn throw_hits_target_and_splash_including_allies_at_range_two_for_three_ap() {
    let mut state = game(&[Bomber, Knight], &[Knight, Bomber]);
    place(&mut state, "P1-B1", 5, 5);
    place(&mut state, "P2-K1", 5, 8);
    assert_eq!(
        try_act(
            &state,
            Command::ThrowBomb {
                cell: Cell::new(5, 8)
            }
        )
        .unwrap_err(),
        RejectionCode::OutOfRange
    );
    place(&mut state, "P2-K1", 5, 7);
    place(&mut state, "P2-B1", 6, 7);
    place(&mut state, "P1-K1", 4, 7);
    assert_eq!(
        try_act(
            &state,
            Command::ThrowBomb {
                cell: Cell::new(6, 6)
            }
        )
        .unwrap_err(),
        RejectionCode::InvalidTarget,
        "throws target an occupied cell"
    );
    act(
        &mut state,
        Command::ThrowBomb {
            cell: Cell::new(5, 7),
        },
    );
    assert_eq!(unit(&state, "P1-B1").ap, 2);
    assert_eq!(
        unit(&state, "P2-K1").shield,
        0,
        "target takes 1 (shield first)"
    );
    assert_eq!(unit(&state, "P2-B1").health, 4, "splash hits enemies");
    assert_eq!(unit(&state, "P1-K1").shield, 0, "splash hits allies");
    assert_eq!(
        unit(&state, "P1-B1").health,
        5,
        "thrower outside radius is safe"
    );
    assert_eq!(
        try_act(
            &state,
            Command::ThrowBomb {
                cell: Cell::new(5, 7)
            }
        )
        .unwrap_err(),
        RejectionCode::InsufficientAp
    );
}

#[test]
fn planted_bomb_is_public_on_its_turn_then_owner_only_and_triggers_on_entry() {
    let mut state = game(&[Bomber], &[Knight, Knight]);
    place(&mut state, "P1-B1", 5, 5);
    place(&mut state, "P2-K1", 5, 9);
    place(&mut state, "P2-K2", 6, 7);
    assert_eq!(
        try_act(
            &state,
            Command::PlantBomb {
                cell: Cell::new(5, 8)
            }
        )
        .unwrap_err(),
        RejectionCode::OutOfRange
    );
    act(
        &mut state,
        Command::PlantBomb {
            cell: Cell::new(5, 7),
        },
    );
    let meta = perspective::SessionMeta::default();
    let p2 = perspective::project(&state, Team::P2, &meta, AutopilotAvailability::default());
    assert_eq!(p2.bombs.len(), 1, "both players see the planting turn");
    assert!(p2.bombs[0].public);
    act(&mut state, Command::EndTurn);
    let p2 = perspective::project(&state, Team::P2, &meta, AutopilotAvailability::default());
    let p1 = perspective::project(&state, Team::P1, &meta, AutopilotAvailability::default());
    assert!(
        p2.bombs.is_empty(),
        "hidden from the opponent from the next unit turn"
    );
    assert_eq!(p1.bombs.len(), 1, "owner still sees it");
    assert_eq!(state.active_unit.as_deref(), Some("P2-K1"));
    // Hidden bombs never block or change legality.
    mv(&mut state, 5, 8);
    let step = mv(&mut state, 5, 7);
    assert!(step.interrupted);
    assert_eq!(
        count(&step.events, |kind| matches!(
            kind,
            EventKind::Explosion {
                cause: ExplosionCause::Entry,
                ..
            }
        )),
        1
    );
    let k1 = unit(&state, "P2-K1");
    assert_eq!((k1.shield, k1.health), (0, 4), "center deals 2");
    assert_eq!(unit(&state, "P2-K2").shield, 0, "splash deals 1");
    assert!(state.bombs.is_empty());
}

#[test]
fn bomb_fuse_expires_after_two_completed_turns_excluding_placement() {
    let mut state = game(&[Bomber], &[Knight]);
    place(&mut state, "P1-B1", 5, 5);
    place(&mut state, "P2-K1", 9, 9);
    act(
        &mut state,
        Command::PlantBomb {
            cell: Cell::new(5, 6),
        },
    );
    let planted = state.turn;
    act(&mut state, Command::EndTurn);
    act(&mut state, Command::EndTurn);
    assert_eq!(state.bombs.len(), 1, "still live after one completed turn");
    assert_eq!(state.turn, planted + 2);
    let step = act(&mut state, Command::EndTurn);
    assert_eq!(
        count(&step.events, |kind| matches!(
            kind,
            EventKind::Explosion {
                cause: ExplosionCause::Fuse,
                ..
            }
        )),
        1
    );
    assert!(state.bombs.is_empty());
    assert_eq!(
        unit(&state, "P1-B1").health,
        4,
        "the planter's own blast hits it"
    );
}

#[test]
fn ghost_entry_uses_one_charge_per_crossing_and_ignores_inside_moves() {
    let mut state = game(&[Knight, Knight], &[Banner]);
    place(&mut state, "P2-F1", 5, 9);
    place(&mut state, "P1-K1", 5, 5);
    place(&mut state, "P1-K2", 0, 0);
    unit_mut(&mut state, "P2-F1").field_active = true;
    state.rng = seed_with_roll(false);
    let enter = mv(&mut state, 5, 6);
    let entries = |events: &[_]| {
        count(events, |kind| {
            matches!(
                kind,
                EventKind::GhostAttack {
                    trigger: GhostTrigger::Entry,
                    ..
                }
            )
        })
    };
    assert_eq!(entries(&enter.events), 1);
    assert_eq!(
        count(&enter.events, |kind| matches!(
            kind,
            EventKind::FrightenRoll { .. }
        )),
        1
    );
    assert!(enter.interrupted, "the entrant took damage");
    assert_eq!(
        entries(&mv(&mut state, 5, 7).events),
        0,
        "movement inside does not trigger"
    );
    mv(&mut state, 5, 6);
    mv(&mut state, 4, 6);
    assert_eq!(
        entries(&mv(&mut state, 5, 6).events),
        1,
        "re-entry uses the remaining charge"
    );
    mv(&mut state, 4, 6);
    unit_mut(&mut state, "P1-K1").ap = 5;
    assert_eq!(
        entries(&mv(&mut state, 5, 6).events),
        0,
        "both charges are spent"
    );
    let ghosts = &unit(&state, "P2-F1").ghosts;
    assert!(ghosts.iter().all(|ghost| !ghost.ready));
    act(&mut state, Command::EndTurn);
    assert_eq!(state.active_unit.as_deref(), Some("P2-F1"));
    assert!(
        unit(&state, "P2-F1").ghosts.iter().all(|ghost| ghost.ready),
        "charges reset at the Banner's turn start"
    );
    for ghost in &mut unit_mut(&mut state, "P2-F1").ghosts {
        ghost.ready = false;
    }
    act(&mut state, Command::FieldOff);
    act(&mut state, Command::EndTurn);
    activate(&mut state, "P2-F1");
    unit_mut(&mut state, "P2-F1").ap = 5;
    act(&mut state, Command::FieldOn);
    assert!(
        unit(&state, "P2-F1")
            .ghosts
            .iter()
            .all(|ghost| !ghost.ready),
        "field toggling does not replenish reactions"
    );
}

#[test]
fn activating_around_enemies_is_not_an_entry_and_overlapping_fields_resolve_in_id_order() {
    let mut state = game(&[Banner, Banner], &[Knight]);
    place(&mut state, "P1-F1", 4, 8);
    place(&mut state, "P1-F2", 6, 8);
    place(&mut state, "P2-K1", 5, 7);
    let on = act(&mut state, Command::FieldOn);
    assert_eq!(
        count(&on.events, |kind| matches!(
            kind,
            EventKind::GhostAttack { .. }
        )),
        0
    );
    unit_mut(&mut state, "P1-F2").field_active = true;
    unit_mut(&mut state, "P2-K1").cell = Cell::new(5, 3);
    activate(&mut state, "P2-K1");
    state.rng = seed_with_roll(false);
    let banners = |step: &Step| -> Vec<String> {
        step.events
            .iter()
            .filter_map(|event| match &event.kind {
                EventKind::GhostAttack { banner, .. } => Some(banner.clone()),
                _ => None,
            })
            .collect()
    };
    assert!(banners(&mv(&mut state, 5, 4)).is_empty());
    assert!(banners(&mv(&mut state, 5, 5)).is_empty());
    // (5,6) is distance 3 from both Banners: both fields are entered in one step.
    assert_eq!(banners(&mv(&mut state, 5, 6)), vec!["P1-F1", "P1-F2"]);
}

#[test]
fn banner_turn_end_ghosts_attack_eligible_enemies_and_draw_no_rng_without_targets() {
    let mut state = game(&[Banner], &[Knight, Bomber]);
    place(&mut state, "P1-F1", 5, 9);
    place(&mut state, "P2-K1", 5, 0);
    place(&mut state, "P2-B1", 13, 13);
    act(&mut state, Command::FieldOn);
    let draws = state.rng.draws;
    let quiet = act(&mut state, Command::EndTurn);
    assert_eq!(
        count(&quiet.events, |kind| matches!(
            kind,
            EventKind::GhostAttack { .. }
        )),
        0
    );
    assert_eq!(state.rng.draws, draws, "no eligible target, no draw");
    place(&mut state, "P2-K1", 5, 7);
    place(&mut state, "P2-B1", 6, 8);
    activate(&mut state, "P1-F1");
    state.rng = seed_with_roll(false);
    let step = act(&mut state, Command::EndTurn);
    let targets: Vec<String> = step
        .events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::GhostAttack {
                target,
                trigger: GhostTrigger::TurnEnd,
                ..
            } => Some(target.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        targets,
        vec!["P2-B1", "P2-B1"],
        "both ghosts may pick the same weakest enemy"
    );
    assert_eq!(unit(&state, "P2-B1").health, 3);
}

#[test]
fn frighten_is_pending_then_removes_one_starting_ap_and_expires_at_turn_end() {
    let mut state = game(&[Banner], &[Knight]);
    place(&mut state, "P1-F1", 5, 9);
    place(&mut state, "P2-K1", 5, 7);
    act(&mut state, Command::FieldOn);
    state.rng = seed_with_roll(true);
    let draws = state.rng.draws;
    act(&mut state, Command::EndTurn);
    assert!(state.rng.draws > draws);
    let knight = unit(&state, "P2-K1");
    assert_eq!(state.active_unit.as_deref(), Some("P2-K1"));
    assert!(knight.fright_active && !knight.fright_pending);
    assert_eq!(knight.ap, 4, "one starting AP lost");
    let step = act(&mut state, Command::EndTurn);
    assert_eq!(
        count(&step.events, |kind| matches!(
            kind,
            EventKind::FrightExpired { .. }
        )),
        1
    );
    assert!(!unit(&state, "P2-K1").fright_active);
}

#[test]
fn knight_recovers_one_shield_at_turn_end_only_when_undamaged_up_to_five() {
    let mut state = game(&[Knight], &[Bomber]);
    act(&mut state, Command::EndTurn);
    assert_eq!(unit(&state, "P1-K1").shield, 2);
    act(&mut state, Command::EndTurn);
    unit_mut(&mut state, "P1-K1").damaged_this_turn = true;
    act(&mut state, Command::EndTurn);
    assert_eq!(
        unit(&state, "P1-K1").shield,
        2,
        "damage this turn blocks recovery"
    );
    act(&mut state, Command::EndTurn);
    unit_mut(&mut state, "P1-K1").shield = 5;
    let step = act(&mut state, Command::EndTurn);
    assert_eq!(unit(&state, "P1-K1").shield, 5);
    assert_eq!(
        count(&step.events, |kind| matches!(
            kind,
            EventKind::ShieldRecovered { .. }
        )),
        0
    );
}

#[test]
fn simultaneous_final_elimination_is_a_draw_and_never_starts_another_turn() {
    let mut state = game(&[Bomber], &[Knight]);
    place(&mut state, "P1-B1", 5, 5);
    place(&mut state, "P2-K1", 5, 6);
    unit_mut(&mut state, "P1-B1").health = 1;
    let knight = unit_mut(&mut state, "P2-K1");
    knight.health = 1;
    knight.shield = 0;
    let step = act(
        &mut state,
        Command::ThrowBomb {
            cell: Cell::new(5, 6),
        },
    );
    assert_eq!(state.outcome, Some(Outcome::Draw));
    assert_eq!(state.status, SessionStatus::Finished);
    assert!(state.active_unit.is_none());
    assert!(step.closed.is_some(), "the terminal turn is snapshotted");
    assert_eq!(
        try_act_on(&state, "P1-B1", Command::EndTurn),
        Err(RejectionCode::GameOver)
    );
}

fn try_act_on(state: &GameState, unit: &str, command: Command) -> Result<Step, RejectionCode> {
    state.apply(
        rules_of(state),
        &Actor {
            unit,
            expected_revision: state.revision,
            controller_epoch: state.controller_epoch,
            source: DecisionSource::Manual,
        },
        &command,
    )
}

#[test]
fn bombs_survive_their_planter_and_active_unit_death_closes_the_turn_once() {
    let mut state = game(&[Bomber, Knight, Knight], &[Knight]);
    place(&mut state, "P1-B1", 5, 5);
    place(&mut state, "P2-K1", 9, 9);
    act(
        &mut state,
        Command::PlantBomb {
            cell: Cell::new(5, 7),
        },
    );
    unit_mut(&mut state, "P1-B1").alive = false;
    assert_eq!(state.bombs.len(), 1);
    act(&mut state, Command::EndTurn);
    activate(&mut state, "P1-K1");
    let knight = unit_mut(&mut state, "P1-K1");
    knight.health = 1;
    knight.shield = 0;
    knight.cell = Cell::new(5, 8);
    let turn = state.turn;
    let step = mv(&mut state, 5, 7);
    assert!(!unit(&state, "P1-K1").alive);
    let closed = step.closed.expect("the dead unit's turn closed");
    assert_eq!(closed.turn, turn);
    assert_eq!(
        count(&step.events, |kind| matches!(
            kind,
            EventKind::TurnEnded { .. }
        )),
        1
    );
    assert_eq!(
        count(&step.events, |kind| matches!(
            kind,
            EventKind::ShieldRecovered { .. }
        )),
        0
    );
    assert_eq!(state.outcome, None, "P1-K2 still stands");
    assert_eq!(state.active_unit.as_deref(), Some("P2-K1"));
}

#[test]
fn replay_of_recorded_commands_reproduces_the_state_hash_and_events() {
    let script = [
        Command::Move {
            to: Cell::new(6, 11),
        },
        Command::EndTurn,
        Command::FieldOn,
        Command::EndTurn,
        Command::Move {
            to: Cell::new(6, 10),
        },
        Command::EndTurn,
    ];
    let run = || {
        let (mut state, mut events) =
            GameState::new(rules(), &roster(&[Knight]), &roster(&[Banner]), 7);
        state.first_team = Team::P1;
        state.active_team = Team::P1;
        state.active_unit = Some("P1-K1".into());
        activate(&mut state, "P1-K1");
        for command in &script {
            events.extend(act(&mut state, command.clone()).events);
        }
        (state.canonical_hash(), events)
    };
    let (hash_a, events_a) = run();
    let (hash_b, events_b) = run();
    assert_eq!(hash_a, hash_b);
    assert_eq!(events_a, events_b);
    assert_eq!(hash_a.len(), 64);
}

#[test]
fn legacy_ghost_replays_match_v1_and_v2_canonical_hashes() {
    // Recorded against PR #110 at ab4e4ea, before V3 introduced pending ghosts.
    let legacy_hashes = [
        (
            1,
            "4bd9a32f7544c37be59e014dad95f04a73560a1a7d4adcec9433ac0d8794a967",
        ),
        (
            2,
            "796fdce8656a90a8497a012cd6ef72457785b9e1babbc2175c6bd74ec23193fb",
        ),
    ];
    for (version, hash) in legacy_hashes {
        let (mut state, _) = GameState::new(
            Ruleset::for_version(version).unwrap(),
            &roster(&[Banner]),
            &roster(&[Knight]),
            seed_for(Team::P1),
        );
        place(&mut state, "P1-F1", 5, 5);
        place(&mut state, "P2-K1", 5, 9);
        act(&mut state, Command::FieldOn);
        act(&mut state, Command::EndTurn);
        mv(&mut state, 5, 8);
        mv(&mut state, 5, 7);
        act(&mut state, Command::EndTurn);
        act(&mut state, Command::EndTurn);
        let snapshot = serde_json::to_string(&state).unwrap();
        let restored: GameState = serde_json::from_str(&snapshot).unwrap();
        assert!(!snapshot.contains("\"pending\""));
        assert_eq!(restored.canonical_hash(), hash, "ruleset V{version}");
    }
}

#[test]
fn stale_revision_and_controller_epoch_are_rejected_without_effect() {
    let state = game(&[Knight], &[Knight]);
    let stale = state.apply(
        rules(),
        &Actor {
            unit: "P1-K1",
            expected_revision: state.revision - 1,
            controller_epoch: state.controller_epoch,
            source: DecisionSource::Manual,
        },
        &Command::EndTurn,
    );
    assert_eq!(stale.unwrap_err(), RejectionCode::StaleRevision);
    let epoch = state.apply(
        rules(),
        &Actor {
            unit: "P1-K1",
            expected_revision: state.revision,
            controller_epoch: state.controller_epoch + 1,
            source: DecisionSource::Manual,
        },
        &Command::EndTurn,
    );
    assert_eq!(epoch.unwrap_err(), RejectionCode::StaleController);
    assert_eq!(
        try_act_on(&state, "P2-K1", Command::EndTurn).unwrap_err(),
        RejectionCode::NotActiveUnit
    );
}

#[test]
fn projection_carries_no_private_rng_or_hash_and_hides_opponent_bombs() {
    let mut state = game(&[Bomber], &[Knight]);
    place(&mut state, "P1-B1", 5, 5);
    act(
        &mut state,
        Command::PlantBomb {
            cell: Cell::new(5, 6),
        },
    );
    act(&mut state, Command::EndTurn);
    let view = perspective::project(
        &state,
        Team::P2,
        &perspective::SessionMeta::default(),
        AutopilotAvailability::default(),
    );
    let text = serde_json::to_string(&view).unwrap();
    for private in ["seed", "draws", "rng", "hash", "BM1"] {
        assert!(!text.contains(private), "{private} leaked: {text}");
    }
}

#[test]
fn identical_observations_give_identical_shortlists_despite_hidden_bombs() {
    let base = || {
        let mut state = game(&[Knight], &[Bomber]);
        place(&mut state, "P1-K1", 5, 8);
        place(&mut state, "P2-B1", 5, 4);
        state
    };
    let clean = base();
    let mut trapped = base();
    trapped.bombs.push(super::rules::Bomb {
        id: "BM9".into(),
        team: Team::P2,
        planter: "P2-B1".into(),
        cell: Cell::new(5, 7),
        planted_turn: 0,
        fuse_ends_turn: 2,
    });
    trapped.next_bomb = 10;
    trapped.rng = Rng::new(99);
    let a = planner::shortlist(&perspective::belief_state(&clean, Team::P1), rules());
    let b = planner::shortlist(&perspective::belief_state(&trapped, Team::P1), rules());
    assert_eq!(a, b);
    assert!(!a.is_empty() && a.len() <= 6);
    assert!(a.iter().any(|plan| plan.commands == [Command::EndTurn]));
    assert_eq!(
        a,
        planner::shortlist(&perspective::belief_state(&clean, Team::P1), rules())
    );
}

#[test]
fn planner_prefers_a_kill_and_only_plans_legal_commands() {
    let mut state = game(&[Knight], &[Bomber, Bomber]);
    place(&mut state, "P1-K1", 5, 8);
    place(&mut state, "P2-B1", 5, 6);
    place(&mut state, "P2-B2", 12, 1);
    unit_mut(&mut state, "P2-B1").health = 1;
    let plans = planner::shortlist(&perspective::belief_state(&state, Team::P1), rules());
    let best = &plans[0];
    assert!(
        best.commands.contains(&Command::Attack {
            target: "P2-B1".into()
        }),
        "{plans:?}"
    );
    let mut replay = state.clone();
    for command in &best.commands {
        act(&mut replay, command.clone());
    }
    assert!(!unit(&replay, "P2-B1").alive);
    assert!(!best.summary().is_empty());
}

#[test]
fn pause_invalidates_decisions_and_resume_keeps_ap_and_applies_controllers() {
    let mut state = game(&[Knight], &[Knight]);
    mv(&mut state, 6, 11);
    let ap = unit(&state, "P1-K1").ap;
    let epoch = state.controller_epoch;
    let (paused, events) = state.pause().unwrap();
    assert_eq!(paused.status, SessionStatus::Paused);
    assert_eq!(paused.controller_epoch, epoch + 1);
    assert_eq!(events.len(), 1);
    assert_eq!(
        try_act(&paused, Command::EndTurn).unwrap_err(),
        RejectionCode::Paused
    );
    let (resumed, events) = paused
        .resume(&[UnitControl {
            unit: "P2-K1".into(),
            controller: Controller::Autopilot,
        }])
        .unwrap();
    assert_eq!(resumed.status, SessionStatus::Active);
    assert_eq!(
        unit(&resumed, "P1-K1").ap,
        ap,
        "resume never grants a new turn"
    );
    assert_eq!(unit(&resumed, "P2-K1").controller, Controller::Autopilot);
    assert_eq!(
        count(&events, |kind| matches!(
            kind,
            EventKind::ControllerChanged { .. }
        )),
        1
    );
    assert_eq!(resumed.turn, state.turn);
}

#[test]
fn relations_stay_bounded_and_scope_bomb_edges_to_the_owner() {
    let mut state = game(&[Knight, Bomber, Banner], &[Knight, Bomber, Banner]);
    place(&mut state, "P1-B1", 5, 5);
    activate(&mut state, "P1-B1");
    act(
        &mut state,
        Command::PlantBomb {
            cell: Cell::new(5, 6),
        },
    );
    let relations = graph::relations(&state, rules());
    let pairs = relations
        .iter()
        .filter(|relation| relation.kind == "relative_to")
        .count();
    assert_eq!(pairs, 30);
    assert!(relations
        .iter()
        .filter(|relation| relation.kind == "blast_exposure")
        .all(|relation| relation.visibility == graph::Visibility::Team(Team::P1)));
    assert!(graph::entities(&state)
        .iter()
        .any(|entity| entity.kind == "ghost"));
}

#[test]
fn numerical_candidates_and_teacher_use_only_the_actors_observation() {
    use super::policy::Policy;
    use super::policy::PARAMETERS;
    use super::search;
    use super::search::SearchConfig;

    let rules = Ruleset::current();
    let mut clean = GameState::new(
        rules,
        &roster(&[Knight, Banner]),
        &roster(&[Bomber]),
        seed_for(Team::P1),
    )
    .0;
    clean.turn = 3;
    place(&mut clean, "P1-K1", 5, 8);
    place(&mut clean, "P1-F1", 2, 10);
    place(&mut clean, "P2-B1", 5, 4);
    activate(&mut clean, "P1-K1");
    let mut trapped = clean.clone();
    trapped.bombs.push(Bomb {
        id: "BM9".into(),
        team: Team::P2,
        planter: "P2-B1".into(),
        cell: Cell::new(5, 7),
        planted_turn: 2,
        fuse_ends_turn: 5,
    });
    trapped.next_bomb = 10;
    trapped.rng = Rng { seed: 77, draws: 4 };

    let offered = autopilot::candidates(&clean);
    let masked = autopilot::candidates(&trapped);
    assert_eq!(
        offered, masked,
        "hidden bombs and live RNG cannot change routes or features"
    );
    assert!(offered
        .iter()
        .any(|route| route.plan.commands == [Command::EndTurn]));
    assert!(offered
        .iter()
        .flat_map(|route| &route.features)
        .all(|value| (-1.0..=1.0).contains(value)));

    // An identical neural score retains the deterministic plan order.
    let equal = Policy::from_parameters(&vec![0.0; PARAMETERS]).unwrap();
    let neural = autopilot::rank(&offered, Some(&equal));
    assert_eq!(neural[0].index, 0);
    assert!(neural.iter().all(|entry| entry.score == Some(0.0)));
    let fallback = autopilot::rank(&offered, None);
    assert_eq!(fallback[0].index, 0);
    assert!(fallback.iter().all(|entry| entry.score.is_none()));

    let config = SearchConfig {
        rollouts: 12,
        max_turns: 2,
    };
    let clean_scores = search::score_candidates(&clean, &offered, 301, config);
    let trapped_scores = search::score_candidates(&trapped, &masked, 301, config);
    assert_eq!(
        clean_scores, trapped_scores,
        "same observation and independent search seed"
    );
    assert_eq!(
        clean_scores.len(),
        offered.len(),
        "teacher grades every route"
    );
    assert!(clean_scores
        .iter()
        .all(|score| (-1.0..=1.0).contains(score)));
}

#[test]
fn search_teacher_prefers_a_forced_win_to_ending_the_turn() {
    use super::search;
    use super::search::SearchConfig;

    let rules = Ruleset::current();
    let mut state = GameState::new(
        rules,
        &roster(&[Knight]),
        &roster(&[Banner]),
        seed_for(Team::P1),
    )
    .0;
    place(&mut state, "P1-K1", 5, 5);
    place(&mut state, "P2-F1", 6, 5);
    unit_mut(&mut state, "P2-F1").health = 1;
    let routes = autopilot::candidates(&state);
    let scores = search::score_candidates(
        &state,
        &routes,
        117,
        SearchConfig {
            rollouts: 20,
            max_turns: 1,
        },
    );
    let win = routes
        .iter()
        .position(|route| route.evidence.enemy_deaths == 1)
        .expect("one attack is a legal immediate win");
    let idle = routes
        .iter()
        .position(|route| route.plan.commands == [Command::EndTurn])
        .expect("End Turn is offered even when the active unit could win");
    assert_eq!(scores[win], 1.0);
    assert!(scores[win] > scores[idle]);
}

#[test]
fn numerical_candidates_keep_sacrifices_that_enable_an_allied_banner() {
    let rules = Ruleset::current();
    let mut state = GameState::new(
        rules,
        &roster(&[Bomber, Knight, Banner]),
        &roster(&[Knight]),
        seed_for(Team::P1),
    )
    .0;
    place(&mut state, "P1-B1", 5, 5);
    place(&mut state, "P1-K1", 5, 7);
    place(&mut state, "P1-F1", 4, 7);
    place(&mut state, "P2-K1", 6, 7);
    unit_mut(&mut state, "P1-K1").health = 1;
    unit_mut(&mut state, "P1-F1").field_active = true;
    activate(&mut state, "P1-B1");
    let offered = autopilot::candidates(&state);
    assert!(
        offered.iter().any(|candidate| {
            candidate.evidence.ally_deaths == 1
                && candidate.evidence.allied_ghosts == 1
                && candidate.evidence.enemy_damage > 0
        }),
        "a legal bomber sacrifice that scales the Banner remains scoreable"
    );
}

#[test]
fn ruleset_v2_caps_knight_attacks_at_two_per_own_turn_and_resets_next_turn() {
    assert_eq!(v2().knight_max_attacks, 2);
    let mut state = game_v2(&[Knight], &[Banner]);
    assert_eq!(state.ruleset, 2);
    place(&mut state, "P1-K1", 5, 5);
    place(&mut state, "P2-F1", 5, 6);
    let attack = Command::Attack {
        target: "P2-F1".into(),
    };
    act(&mut state, attack.clone());
    act(&mut state, attack.clone());
    let before = state.clone();
    assert_eq!(
        try_act(&state, attack.clone()).unwrap_err(),
        RejectionCode::AttackLimit
    );
    assert_eq!(
        state, before,
        "a capped attack spends no AP and draws no RNG"
    );
    assert_eq!(
        unit(&state, "P1-K1").ap,
        1,
        "3 first-turn AP less 2 attacks"
    );
    let view = perspective::project(
        &state,
        Team::P1,
        &perspective::SessionMeta::default(),
        AutopilotAvailability::default(),
    );
    assert_eq!(view.unit("P1-K1").unwrap().attacks, 2);
    let plans = planner::shortlist(&perspective::belief_state(&state, Team::P1), v2());
    assert!(plans.iter().all(|plan| !plan
        .commands
        .iter()
        .any(|command| matches!(command, Command::Attack { .. }))));
    act(&mut state, Command::EndTurn);
    act(&mut state, Command::EndTurn);
    assert_eq!(state.active_unit.as_deref(), Some("P1-K1"));
    assert_eq!(
        unit(&state, "P1-K1").attacks_this_turn,
        0,
        "the cap resets at turn start"
    );
    act(&mut state, attack);
}

#[test]
fn ruleset_v1_sessions_replay_unchanged_without_an_attack_cap() {
    let v1 = Ruleset::for_version(1).unwrap();
    assert_eq!(v1.knight_max_attacks, u8::MAX);
    let (mut state, _) = GameState::new(
        v1,
        &roster(&[Knight]),
        &roster(&[Bomber]),
        seed_for(Team::P1),
    );
    assert_eq!(state.ruleset, 1);
    place(&mut state, "P1-K1", 5, 5);
    place(&mut state, "P2-B1", 5, 6);
    let actor = |state: &GameState| Actor {
        unit: "P1-K1",
        expected_revision: state.revision,
        controller_epoch: state.controller_epoch,
        source: DecisionSource::Manual,
    };
    for _ in 0..4 {
        let step = state
            .apply(
                v1,
                &actor(&state),
                &Command::Attack {
                    target: "P2-B1".into(),
                },
            )
            .expect("v1 has no attack cap");
        state = step.state;
    }
    assert_eq!(unit(&state, "P2-B1").health, 1);
    let text = serde_json::to_string(&state).unwrap();
    assert!(
        !text.contains("attacks_this_turn"),
        "v1 states serialize and hash as before"
    );
}

#[test]
fn v2_throw_reaches_three_and_its_center_strips_every_knight_shield() {
    let mut state = game_v2(&[Bomber], &[Knight, Knight]);
    place(&mut state, "P1-B1", 5, 4);
    place(&mut state, "P2-K1", 5, 8);
    assert_eq!(
        try_act(
            &state,
            Command::ThrowBomb {
                cell: Cell::new(5, 8)
            }
        )
        .unwrap_err(),
        RejectionCode::OutOfRange,
        "range 4 is out"
    );
    place(&mut state, "P1-B1", 5, 5);
    place(&mut state, "P2-K2", 6, 8);
    unit_mut(&mut state, "P2-K1").shield = 3;
    unit_mut(&mut state, "P2-K2").shield = 1;
    act(
        &mut state,
        Command::ThrowBomb {
            cell: Cell::new(5, 8),
        },
    );
    let target = unit(&state, "P2-K1");
    assert_eq!(
        (target.shield, target.health),
        (0, 3),
        "shields stripped, then 2 throw damage"
    );
    let splash = unit(&state, "P2-K2");
    assert_eq!(
        (splash.shield, splash.health),
        (0, 5),
        "splash is absorbed, not stripped"
    );
    assert_eq!(
        unit(&state, "P1-B1").ap,
        0,
        "3 first-turn AP less a 3 AP throw"
    );
}

#[test]
fn v2_plant_costs_two_keeps_range_two_and_its_center_strips_shields_on_entry() {
    let mut state = game_v2(&[Bomber], &[Knight]);
    place(&mut state, "P1-B1", 5, 5);
    place(&mut state, "P2-K1", 5, 9);
    assert_eq!(
        try_act(
            &state,
            Command::PlantBomb {
                cell: Cell::new(5, 8)
            }
        )
        .unwrap_err(),
        RejectionCode::OutOfRange
    );
    act(
        &mut state,
        Command::PlantBomb {
            cell: Cell::new(5, 7),
        },
    );
    assert_eq!(
        unit(&state, "P1-B1").ap,
        1,
        "3 first-turn AP less a 2 AP plant"
    );
    act(&mut state, Command::EndTurn);
    unit_mut(&mut state, "P2-K1").shield = 3;
    mv(&mut state, 5, 8);
    mv(&mut state, 5, 7);
    let knight = unit(&state, "P2-K1");
    assert_eq!(
        (knight.shield, knight.health),
        (0, 3),
        "all 3 shields go, then 2 damage"
    );
}

#[test]
fn v2_bomb_fuse_lasts_three_completed_turns_excluding_placement() {
    let mut state = game_v2(&[Bomber], &[Knight]);
    place(&mut state, "P1-B1", 5, 5);
    place(&mut state, "P2-K1", 9, 9);
    act(
        &mut state,
        Command::PlantBomb {
            cell: Cell::new(5, 6),
        },
    );
    for _ in 0..3 {
        act(&mut state, Command::EndTurn);
        assert_eq!(state.bombs.len(), 1);
    }
    let step = act(&mut state, Command::EndTurn);
    assert_eq!(
        count(&step.events, |kind| matches!(
            kind,
            EventKind::Explosion {
                cause: ExplosionCause::Fuse,
                ..
            }
        )),
        1
    );
}

#[test]
fn v2_knight_recovers_one_shield_unless_it_attacked_and_caps_at_three() {
    let mut state = game_v2(&[Knight], &[Bomber]);
    place(&mut state, "P1-K1", 5, 5);
    place(&mut state, "P2-B1", 5, 6);
    assert_eq!(
        unit(&state, "P1-K1").shield,
        0,
        "v2 Knights start unshielded"
    );
    unit_mut(&mut state, "P1-K1").shield = 1;
    unit_mut(&mut state, "P1-K1").damaged_this_turn = true;
    act(&mut state, Command::EndTurn);
    assert_eq!(
        unit(&state, "P1-K1").shield,
        2,
        "damage no longer blocks recovery"
    );
    act(&mut state, Command::EndTurn);
    act(
        &mut state,
        Command::Attack {
            target: "P2-B1".into(),
        },
    );
    act(&mut state, Command::EndTurn);
    assert_eq!(unit(&state, "P1-K1").shield, 2, "an attack blocks recovery");
    act(&mut state, Command::EndTurn);
    act(&mut state, Command::EndTurn);
    assert_eq!(unit(&state, "P1-K1").shield, 3);
    act(&mut state, Command::EndTurn);
    let step = act(&mut state, Command::EndTurn);
    assert_eq!(unit(&state, "P1-K1").shield, 3, "max shield 3");
    assert_eq!(
        count(&step.events, |kind| matches!(
            kind,
            EventKind::ShieldRecovered { .. }
        )),
        0
    );
}

#[test]
fn v2_frighten_chance_is_forty_percent_and_field_off_is_free() {
    let roll = (0..10_000)
        .map(Rng::new)
        .find(|rng| (30..40).contains(&rng.peek_percent()))
        .expect("a roll between 30 and 39");
    for (version, frightened) in [(1, false), (2, true)] {
        let ruleset = Ruleset::for_version(version).unwrap();
        let mut state = GameState::new(
            ruleset,
            &roster(&[Banner]),
            &roster(&[Knight]),
            seed_for(Team::P1),
        )
        .0;
        place(&mut state, "P1-F1", 5, 9);
        place(&mut state, "P2-K1", 5, 7);
        unit_mut(&mut state, "P1-F1").field_active = true;
        unit_mut(&mut state, "P1-F1").ghosts.truncate(1);
        state.rng = roll;
        act(&mut state, Command::EndTurn);
        assert_eq!(
            unit(&state, "P2-K1").fright_active,
            frightened,
            "ruleset v{version}"
        );
    }
    let mut state = game_v2(&[Banner], &[Knight]);
    act(&mut state, Command::FieldOn);
    act(&mut state, Command::FieldOff);
    assert_eq!(
        unit(&state, "P1-F1").ap,
        0,
        "3 first-turn AP, field on 3 AP, off 0 AP"
    );
}

#[test]
fn v3_banners_start_with_one_ghost_and_frighten_only_below_twenty_five() {
    let rules = Ruleset::current();
    assert_eq!(rules.version, 3);
    assert_eq!(rules.ghost_damage, 1);
    assert_eq!(rules.field_on_cost, 3);
    assert_eq!(rules.field_off_cost, 0);
    assert_eq!(rules.field_radius, 2);
    for (roll, expected) in [(24, true), (25, false)] {
        let mut state = GameState::new(rules, &roster(&[Banner]), &roster(&[Knight]), 0).0;
        place(&mut state, "P1-F1", 5, 9);
        place(&mut state, "P2-K1", 5, 7);
        activate(&mut state, "P1-F1");
        act(&mut state, Command::FieldOn);
        let ghosts = &unit(&state, "P1-F1").ghosts;
        assert_eq!(ghosts.len(), 1);
        assert!(ghosts[0].ready && !ghosts[0].pending);
        state.rng = (0..10_000)
            .map(Rng::new)
            .find(|rng| rng.peek_percent() == roll)
            .expect("a seed for each boundary roll");
        let ended = act(&mut state, Command::EndTurn);
        assert_eq!(
            count(&ended.events, |kind| matches!(
                kind,
                EventKind::FrightenRoll { roll: observed, success, .. }
                    if *observed == roll && *success == expected
            )),
            1,
        );
        assert_eq!(unit(&state, "P2-K1").health, rules.start_health - 1);
        assert_eq!(unit(&state, "P2-K1").fright_active, expected);
    }
}

#[test]
fn v3_overlapping_fields_award_each_simultaneous_defeat_to_surviving_banners() {
    let rules = Ruleset::current();
    let (mut state, _) = GameState::new(
        rules,
        &roster(&[Bomber, Banner, Banner]),
        &roster(&[Knight, Banner, Banner]),
        seed_for(Team::P1),
    );
    place(&mut state, "P1-B1", 4, 5);
    place(&mut state, "P1-F1", 5, 4);
    place(&mut state, "P1-F2", 5, 6);
    place(&mut state, "P2-F1", 6, 5);
    place(&mut state, "P2-F2", 13, 13);
    place(&mut state, "P2-K1", 5, 5);
    for banner in ["P1-F1", "P1-F2", "P2-F1", "P2-F2"] {
        unit_mut(&mut state, banner).field_active = true;
    }
    for defeated in ["P1-F1", "P2-K1"] {
        unit_mut(&mut state, defeated).health = 1;
    }
    let meta = perspective::SessionMeta::default();
    let mut frame = perspective::project(&state, Team::P2, &meta, AutopilotAvailability::default());
    let throw = act(
        &mut state,
        Command::ThrowBomb {
            cell: Cell::new(5, 5),
        },
    );
    let last_defeat = throw
        .events
        .iter()
        .rfind(|event| matches!(event.kind, EventKind::UnitDefeated { .. }))
        .expect("both targets were defeated");
    let awards: Vec<_> = throw
        .events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::GhostAcquired {
                banner,
                defeated,
                ghost,
                count,
            } => {
                assert!(event.seq > last_defeat.seq);
                assert!(throw.events.iter().any(|cause| {
                    Some(cause.seq) == event.parent
                        && matches!(&cause.kind, EventKind::UnitDefeated { unit } if unit == defeated)
                }));
                Some((banner.as_str(), defeated.as_str(), *ghost, *count))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        awards,
        [
            ("P1-F2", "P1-F1", 1, 2),
            ("P2-F1", "P1-F1", 1, 2),
            ("P1-F2", "P2-K1", 2, 3),
            ("P2-F1", "P2-K1", 2, 3),
        ]
    );
    assert_eq!(unit(&state, "P1-F1").ghosts.len(), 1);
    assert_eq!(unit(&state, "P2-F2").ghosts.len(), 1);

    for event in &throw.events {
        frame.apply_recorded(&event.kind);
    }
    let projected = perspective::project(&state, Team::P2, &meta, AutopilotAvailability::default());
    for banner in ["P1-F2", "P2-F1"] {
        let field = frame.unit(banner).unwrap().field.as_ref().unwrap();
        assert_eq!(Some(field), projected.unit(banner).unwrap().field.as_ref());
        assert!(field.ghosts[1..]
            .iter()
            .all(|ghost| ghost.pending && !ghost.ready));
    }
    let relations = graph::relations(&state, rules);
    assert!(relations.iter().any(|edge| {
        edge.kind == "controls_ghost"
            && edge.from == "P1-F2"
            && edge.to == "P1-F2/ghost2"
            && edge.props["pending"] == true
    }));
    assert!(relations.iter().any(|edge| {
        edge.kind == "inside_field"
            && edge.from == "P1-B1"
            && edge.to == "P1-F2/field"
            && edge.props["enemy"] == false
    }));
    assert!(graph::entities(&state)
        .iter()
        .any(|entity| entity.id == "P2-F1/ghost2"));
    assert_eq!(
        serde_json::from_value::<GameState>(serde_json::to_value(&state).unwrap()).unwrap(),
        state,
        "acquired and pending ghosts survive canonical persistence",
    );
}

#[test]
fn v3_acquired_ghosts_cannot_chain_attacks_and_activate_on_their_owners_next_turn() {
    let (mut state, _) = GameState::new(
        Ruleset::current(),
        &roster(&[Banner]),
        &roster(&[Knight, Knight]),
        seed_for(Team::P1),
    );
    place(&mut state, "P1-F1", 5, 5);
    place(&mut state, "P2-K1", 5, 6);
    place(&mut state, "P2-K2", 5, 7);
    unit_mut(&mut state, "P2-K1").health = 1;
    act(&mut state, Command::FieldOn);
    let meta = perspective::SessionMeta::default();
    let mut frame = perspective::project(&state, Team::P1, &meta, AutopilotAvailability::default());

    let ended = act(&mut state, Command::EndTurn);
    assert_eq!(
        count(&ended.events, |kind| matches!(
            kind,
            EventKind::GhostAttack { .. }
        )),
        1
    );
    assert_eq!(
        count(&ended.events, |kind| matches!(
            kind,
            EventKind::GhostAcquired { .. }
        )),
        1
    );
    assert_eq!(unit(&state, "P2-K2").health, 5);
    assert!(unit(&state, "P1-F1").ghosts[1].pending);
    for event in &ended.events {
        frame.apply_recorded(&event.kind);
    }
    assert!(frame.unit("P1-F1").unwrap().field.as_ref().unwrap().ghosts[1].pending);

    mv(&mut state, 5, 8);
    assert_eq!(
        count(&mv(&mut state, 5, 7).events, |kind| matches!(
            kind,
            EventKind::GhostAttack { ghost: 0, .. }
        )),
        1
    );
    mv(&mut state, 5, 8);
    assert_eq!(
        count(&mv(&mut state, 5, 7).events, |kind| matches!(
            kind,
            EventKind::GhostAttack { .. }
        )),
        0
    );
    let opponent_ended = act(&mut state, Command::EndTurn);
    for event in &opponent_ended.events {
        frame.apply_recorded(&event.kind);
    }
    assert!(unit(&state, "P1-F1")
        .ghosts
        .iter()
        .all(|ghost| ghost.ready && !ghost.pending));
    assert!(frame
        .unit("P1-F1")
        .unwrap()
        .field
        .as_ref()
        .unwrap()
        .ghosts
        .iter()
        .all(|ghost| ghost.ready && !ghost.pending));

    act(&mut state, Command::FieldOff);
    assert_eq!(unit(&state, "P1-F1").ghosts.len(), 2);
    act(&mut state, Command::FieldOn);
    let attacks = act(&mut state, Command::EndTurn);
    assert_eq!(
        count(&attacks.events, |kind| matches!(
            kind,
            EventKind::GhostAttack { .. }
        )),
        2
    );
}

#[test]
fn v3_banners_killed_by_a_simultaneous_fuse_cannot_gain_earlier_defeats() {
    let (mut state, _) = GameState::new(
        Ruleset::current(),
        &roster(&[Knight, Banner, Bomber]),
        &roster(&[Knight, Banner]),
        seed_for(Team::P1),
    );
    place(&mut state, "P1-K1", 9, 9);
    place(&mut state, "P1-F1", 5, 4);
    place(&mut state, "P2-K1", 5, 6);
    place(&mut state, "P2-F1", 6, 5);
    unit_mut(&mut state, "P1-F1").field_active = true;
    unit_mut(&mut state, "P2-F1").field_active = true;
    for (index, target) in ["P2-K1", "P1-F1"].into_iter().enumerate() {
        unit_mut(&mut state, target).health = 1;
        let cell = unit(&state, target).cell;
        state.bombs.push(Bomb {
            id: format!("BM{index}"),
            team: Team::P1,
            planter: "P1-B1".into(),
            cell,
            planted_turn: 1,
            fuse_ends_turn: state.turn,
        });
    }

    let step = act(&mut state, Command::EndTurn);
    assert_eq!(
        count(&step.events, |kind| matches!(
            kind,
            EventKind::GhostAcquired { .. }
        )),
        2
    );
    assert_eq!(unit(&state, "P1-F1").ghosts.len(), 1);
    assert_eq!(unit(&state, "P2-F1").ghosts.len(), 3);
}

#[test]
fn v2_only_the_first_players_first_unit_starts_with_reduced_ap() {
    assert_eq!(v2().first_turn_ap, 3);
    for first in Team::BOTH {
        let state = GameState::new(
            v2(),
            &roster(&[Knight]),
            &roster(&[Knight]),
            seed_for(first),
        )
        .0;
        assert_eq!(state.first_team, first);
        let opener = state.active_unit.clone().unwrap();
        assert_eq!(unit(&state, &opener).team, first);
        assert_eq!(unit(&state, &opener).ap, 3, "first turn of the match");
        let mut state = state;
        act(&mut state, Command::EndTurn);
        let reply = state.active_unit.clone().unwrap();
        assert_eq!(unit(&state, &reply).ap, 5, "the reply turn has full AP");
        act(&mut state, Command::EndTurn);
        assert_eq!(unit(&state, &opener).ap, 5, "the opener's second turn too");
    }
    let state = game(&[Knight], &[Knight]);
    assert_eq!(unit(&state, "P1-K1").ap, 5, "v1 sessions keep 5 AP");
}

/// Two Banners far apart, so no damage happens while turns pass.
fn quiet_banners() -> GameState {
    let mut state = game_v2(&[Banner], &[Banner]);
    place(&mut state, "P1-F1", 0, 0);
    place(&mut state, "P2-F1", 9, 9);
    state
}

#[test]
fn v2_sudden_death_shrinks_banner_fields_each_round_from_turn_sixty() {
    let mut state = quiet_banners();
    let full = v2().field_radius;
    assert_eq!(full, 2);
    state.turn = 58;
    act(&mut state, Command::EndTurn);
    assert_eq!((state.turn, state.field_radius(v2())), (59, full));
    let step = act(&mut state, Command::EndTurn);
    assert_eq!((state.turn, state.field_radius(v2())), (60, full - 1));
    assert!(step.events.iter().any(|record| record.kind
        == EventKind::SuddenDeath {
            field_radius: full - 1
        }));
    act(&mut state, Command::EndTurn);
    assert_eq!(state.field_shrink, 1, "once per round, not per turn");
    let step = act(&mut state, Command::EndTurn);
    assert_eq!(state.field_shrink, 2, "the next round shrinks again");
    assert!(
        !step
            .events
            .iter()
            .any(|record| matches!(record.kind, EventKind::SuddenDeath { .. })),
        "no event once the radius is at its floor"
    );
    for _ in 0..4 {
        act(&mut state, Command::EndTurn);
    }
    assert_eq!(state.field_radius(v2()), 1, "never below radius 1");
    let view = perspective::project(
        &state,
        Team::P1,
        &perspective::SessionMeta::default(),
        AutopilotAvailability::default(),
    );
    assert_eq!(
        view.unit("P1-F1").unwrap().field.as_ref().unwrap().radius,
        1
    );
    let mut old = game(&[Banner], &[Banner]);
    place(&mut old, "P1-F1", 0, 0);
    place(&mut old, "P2-F1", 9, 9);
    old.turn = 70;
    act(&mut old, Command::EndTurn);
    assert_eq!(
        old.field_radius(rules()),
        rules().field_radius,
        "v1 has no sudden death"
    );
}

#[test]
fn v2_quiet_sudden_death_ends_on_total_health_or_a_draw() {
    let quiet = 2 * u32::from(v2().sudden_death_quiet_rounds);
    for (p1, p2, outcome) in [
        (5, 3, Outcome::Winner { team: Team::P1 }),
        (2, 4, Outcome::Winner { team: Team::P2 }),
        (4, 4, Outcome::Draw),
    ] {
        let mut state = quiet_banners();
        unit_mut(&mut state, "P1-F1").health = p1;
        unit_mut(&mut state, "P2-F1").health = p2;
        state.turn = 59;
        // No damage since before turn 60: the clock starts at 59.
        while state.turn < 59 + quiet {
            act(&mut state, Command::EndTurn);
            assert_eq!(state.outcome, None, "turn {}", state.turn);
        }
        act(&mut state, Command::EndTurn);
        assert_eq!(state.outcome, Some(outcome));
        assert_eq!(state.status, SessionStatus::Finished);
    }
    let mut state = quiet_banners();
    state.turn = 64;
    state.last_damage_turn = 64;
    while state.turn < 64 + quiet {
        act(&mut state, Command::EndTurn);
    }
    assert_eq!(state.outcome, None, "damage restarts the quiet count");
    act(&mut state, Command::EndTurn);
    assert!(state.outcome.is_some());
}

// ---- Two-stage Auto pilot: posture, then distinct routes ---------------------------

fn route_end(route: &planner::Plan, start: Cell) -> Cell {
    route
        .commands
        .iter()
        .rev()
        .find_map(|command| match command {
            Command::Move { to } => Some(*to),
            _ => None,
        })
        .unwrap_or(start)
}

#[test]
fn each_posture_offers_three_or_more_distinct_routes_and_end_turn_stays_separate() {
    use fleetworks_contracts::bbk::Posture;
    let mut state = game_v2(&[Knight], &[Knight]);
    place(&mut state, "P1-K1", 6, 5);
    place(&mut state, "P2-K1", 6, 10);
    activate(&mut state, "P1-K1");
    let belief = perspective::belief_state(&state, Team::P1);
    let start = unit(&belief, "P1-K1").cell;
    for posture in [Posture::Advance, Posture::Retreat] {
        let set = planner::routes(&belief, v2(), posture);
        assert!(
            (planner::MIN_ROUTES..=planner::MAX_ROUTES).contains(&set.routes.len()),
            "{posture:?}: {:?}",
            set.note
        );
        assert_eq!(set.note, None, "open board: no shortage note");
        let ends: std::collections::BTreeSet<(u8, u8)> = set
            .routes
            .iter()
            .map(|route| {
                let end = route_end(route, start);
                (end.x, end.y)
            })
            .collect();
        assert_eq!(
            ends.len(),
            set.routes.len(),
            "{posture:?}: distinct end cells"
        );
        for route in &set.routes {
            assert_ne!(
                route.commands,
                [Command::EndTurn],
                "END_TURN is never a route"
            );
            assert_eq!(
                route.commands.last(),
                Some(&Command::EndTurn),
                "a full turn"
            );
        }
    }
    let retreat = planner::routes(&belief, v2(), Posture::Retreat);
    let enemy = unit(&belief, "P2-K1").cell;
    for route in &retreat.routes {
        assert!(
            route_end(route, start).distance(enemy) >= start.distance(enemy),
            "a retreat never ends closer to the enemy"
        );
    }
    let again = planner::best_posture(&belief, v2());
    assert_eq!(
        again.0,
        planner::best_posture(&belief, v2()).0,
        "deterministic"
    );
}

#[test]
fn boxed_in_units_get_fewer_routes_and_the_reason() {
    use fleetworks_contracts::bbk::Posture;
    let mut state = game_v2(&[Knight, Bomber, Banner], &[Knight]);
    place(&mut state, "P1-K1", 0, 0);
    place(&mut state, "P1-B1", 1, 0);
    place(&mut state, "P1-F1", 0, 1);
    place(&mut state, "P2-K1", 13, 13);
    activate(&mut state, "P1-K1");
    let belief = perspective::belief_state(&state, Team::P1);
    for posture in [Posture::Advance, Posture::Retreat] {
        let set = planner::routes(&belief, v2(), posture);
        assert!(set.routes.len() < planner::MIN_ROUTES);
        let note = set.note.expect("a shortage is explained");
        assert!(
            note.starts_with("no ") || note.starts_with("only "),
            "{note}"
        );
    }
    let (posture, ..) = planner::best_posture(&belief, v2());
    assert_eq!(
        posture,
        Posture::EndTurn,
        "a unit that cannot move ends its turn"
    );
}

#[test]
fn an_advance_never_ends_at_expected_lethal_risk() {
    use fleetworks_contracts::bbk::Posture;
    let mut state = game_v2(&[Bomber], &[Knight]);
    place(&mut state, "P1-B1", 6, 6);
    place(&mut state, "P2-K1", 6, 9);
    activate(&mut state, "P1-B1");
    unit_mut(&mut state, "P1-B1").health = 1;
    let belief = perspective::belief_state(&state, Team::P1);
    let advance = planner::routes(&belief, v2(), Posture::Advance);
    assert!(advance.routes.is_empty(), "{:?}", advance.routes);
    assert!(advance
        .note
        .as_deref()
        .is_some_and(|note| note.contains("lethal")));
    let retreat = planner::routes(&belief, v2(), Posture::Retreat);
    assert!(!retreat.routes.is_empty(), "the unit can still get away");
    assert_ne!(planner::best_posture(&belief, v2()).0, Posture::Advance);
}
