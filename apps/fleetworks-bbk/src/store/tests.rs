use super::*;
use crate::{Screen, State};
use fleetworks_bbk_contracts::{
    Command, DecisionSource, EventKind, Outcome, RosterEntry, Team, UnitKind,
};

fn memory() -> Result<Store> {
    Store::open(Path::new(":memory:"))
}

#[test]
fn two_finished_matches_and_replay_never_move_the_head() -> Result<()> {
    let mut state = State::empty();
    state.db = Some(memory()?);
    state.setup.teams = Team::BOTH.map(|_| vec![RosterEntry::new(UnitKind::Bomber, false)]);
    for (team, seed) in [(Team::P1, 42), (Team::P2, 7)] {
        let id = team.label();
        let opening = state.setup.start(seed)?;
        state.store()?.insert(id, &opening)?;
        state.show(id, None, false)?;
        crate::capture::finish(&mut state, id, team)?;
        let result = state.position.as_ref().unwrap();
        assert_eq!(
            result.frame.state.outcome,
            Some(Outcome::Winner { team: team.other() })
        );
        let last = result.summary.head;
        assert!(result.frame.closed.is_some());
        for revision in 1..=last {
            state.show(id, Some(revision), true)?;
            assert!(state.screen == Screen::Replay);
            assert!(state
                .submit(id, revision, Input::Play(Command::EndTurn))
                .is_err());
        }
        assert_eq!(state.store()?.load(id, None)?.summary.head, last);
    }
    assert_eq!(state.store()?.history(0, false)?.len(), 2);
    assert!(state.store()?.history(0, true)?.is_empty());
    Ok(())
}

#[test]
fn rejected_duplicate_and_mid_turn_restart() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("classic.sqlite3");
    let mut store = Store::open(&path)?;
    let id = store.start(&Setup::new(false))?;
    let before = store.load(&id, None)?;
    let game = before.frame.state;
    let actor = game.active().unwrap();
    let observation = perspective::observe(&game, &actor.id).unwrap();
    let to = actor
        .cell
        .neighbors(14)
        .into_iter()
        .find(|cell| !observation.board.is_structure(*cell) && game.occupant(*cell).is_none())
        .unwrap();
    assert!(store.submit(&id, 1, Input::Play(Command::FieldOn)).is_err());
    assert_eq!(store.load(&id, None)?.frame.state, game);
    store.submit(&id, 1, Input::Play(Command::Move { to }))?;
    assert!(store
        .submit(&id, 1, Input::Play(Command::Move { to }))
        .is_err());
    drop(store);
    let store = Store::open(&path)?;
    let saved = store.load(&id, None)?;
    assert_eq!(saved.summary.head, 2);
    assert_eq!(saved.frame.state.active().unwrap().cell, to);
    assert_eq!(saved.frame.state.turn, 1);
    assert_eq!(saved.frame.state.active().unwrap().free_steps, 0);
    Ok(())
}

#[test]
fn no_partial_turn_when_database_runs_out_of_space() -> Result<()> {
    let mut store = memory()?;
    let id = store.start(&Setup::new(false))?;
    let initial = store.load(&id, None)?.frame.state;
    let pages: u32 = store.0.query_row("PRAGMA page_count", [], |r| r.get(0))?;
    store
        .0
        .execute_batch(&format!("PRAGMA max_page_count = {pages}"))?;
    let err = store
        .submit(&id, 1, Input::Play(Command::EndTurn))
        .unwrap_err();
    assert_eq!(
        err.downcast_ref::<rusqlite::Error>()
            .and_then(|e| e.sqlite_error_code()),
        Some(rusqlite::ErrorCode::DiskFull)
    );
    assert_eq!(store.load(&id, None)?.frame.state, initial);
    assert!(store.load(&id, Some(2)).is_err());
    Ok(())
}

#[test]
fn recording_gaps_corrupt_heads_and_unreadable_files_are_preserved() -> Result<()> {
    let mut store = memory()?;
    let id = store.start(&Setup::new(false))?;
    store.submit(&id, 1, Input::Play(Command::EndTurn))?;
    store.0.execute("DELETE FROM frames WHERE revision=1", [])?;
    assert!(store
        .load(&id, Some(1))
        .err()
        .unwrap()
        .to_string()
        .contains("gap"));
    assert_eq!(store.load(&id, None)?.summary.head, 2);
    store.0.execute("UPDATE frames SET hash='damaged'", [])?;
    assert!(store.submit(&id, 2, Input::Play(Command::EndTurn)).is_err());
    assert!(store.load(&id, None).is_err());
    let root = tempfile::tempdir()?;
    let file = root.path().join("broken.sqlite3");
    let bytes = [0xa5; 4096];
    std::fs::write(&file, bytes)?;
    assert!(Store::open(&file).is_err());
    assert_eq!(std::fs::read(file)?, bytes);
    Ok(())
}

#[test]
fn only_committed_planner_choices_return_an_ephemeral_comparison() -> Result<()> {
    use fleetworks_bbk_contracts::telemetry::Mode;

    let mut store = memory()?;
    let setup = Setup {
        neural_slots: Default::default(),
        teams: Team::BOTH.map(|_| vec![RosterEntry::new(UnitKind::Knight, true)]),
    };
    store.insert("planner", &setup.start(42)?)?;
    let signal = store.submit_recorded("planner", 1, Input::Plan)?.unwrap();
    assert_eq!(signal.mode, Mode::Classic);
    assert!(signal.is_valid());
    let frame = store.load("planner", None)?;
    assert_eq!(
        signal.options[usize::from(signal.winner)],
        fleetworks_bbk_engine::decision::choice(frame.frame.command.as_ref().unwrap())
    );
    assert!(frame.project(None)?.2.is_none());
    assert!(store.submit_recorded("planner", 1, Input::Plan).is_err());
    let manual = store.start(&Setup::new(false))?;
    assert!(store
        .submit_recorded(&manual, 1, Input::Play(Command::EndTurn))?
        .is_none());
    Ok(())
}

#[test]
fn planner_receipts_are_scoped_and_record_the_actual_fallback() -> Result<()> {
    let mut store = memory()?;
    let mut setup = Setup::new(true);
    for entry in &mut setup.teams[0] {
        entry.autopilot = true;
    }
    let id = store.start(&setup)?;
    store.submit(&id, 1, Input::Plan)?;
    let recorded = store.load(&id, None)?;
    let actor = recorded.frame.actor.as_deref();
    let (_, events, receipt) = recorded.project(actor)?;
    let receipt = receipt.unwrap();
    assert!(receipt.contains("Local planner"));
    assert!(!receipt.contains("score"));
    assert!(!receipt.contains("learned opponent"));
    assert!(events.iter().any(|event| matches!(
        event.kind,
        EventKind::Action {
            source: DecisionSource::Fallback,
            ..
        }
    )));
    assert!(recorded.project(None)?.2.is_none());
    for saved in [
        "Local planner v1 (learned opponent unavailable) · End turn · score -10",
        "Local planner · End turn · score 0",
    ] {
        store
            .0
            .execute("UPDATE frames SET receipt = ?1 WHERE revision = 2", [saved])?;
        let replay = store.load(&id, Some(2))?;
        assert_eq!(replay.frame.receipt.as_deref(), Some(saved));
        assert!(replay
            .project(actor)?
            .2
            .unwrap()
            .ends_with(" · Local planner · End turn"));
        assert!(replay.project(None)?.2.is_none());
    }
    store.0.execute("UPDATE matches SET perspectives = 0", [])?;
    assert!(store.load(&id, None)?.project(actor).is_err());
    assert!(store.submit(&id, 2, Input::Plan).is_err());
    Ok(())
}

#[test]
fn noon_and_midnight_follow_recorded_vision_without_recomputation() -> Result<()> {
    let mut store = memory()?;
    let id = store.start(&Setup::new(false))?;
    for revision in 1..=6 {
        store.submit(&id, revision, Input::Play(Command::EndTurn))?;
    }
    for (revision, hour, radius) in [(1, 12, 8), (7, 0, 5)] {
        let position = store.load(&id, Some(revision))?;
        let (frame, _, _) = position.project(position.frame.state.active_unit.as_deref())?;
        let env = frame.environment.unwrap();
        assert_eq!((env.hour, env.sight_radius), (hour, radius));
        assert!(frame
            .units
            .iter()
            .all(|u| env.visible_cells.contains(&u.cell)));
    }
    Ok(())
}

#[test]
fn classic_history_and_launch_intents_exclude_experiments() -> Result<()> {
    use fleetworks_bbk_contracts::{GameMode, SimulationConfig};
    use fleetworks_launch::{Action, Intent, Product};

    let mut player = State::empty();
    player.db = Some(memory()?);
    let setup = Setup::new(false);
    let [one, two] = &setup.teams;
    for version in 1..=3 {
        let (state, _) = GameState::new(Ruleset::for_version(version).unwrap(), one, two, 42);
        let frame = game::transition(&state, 1, Input::Play(Command::EndTurn))?;
        let id = format!("classic-{version}");
        player.store()?.insert(&id, &frame)?;
        player.show(&id, Some(2), true)?;
        assert_eq!(
            player.position.as_ref().unwrap().frame.state.ruleset,
            version
        );
    }
    player.store()?.insert("classic-4", &setup.start(42)?)?;
    for (mode, name) in [
        (GameMode::Control, "control"),
        (GameMode::Discovery, "discovery"),
    ] {
        let (state, events) = GameState::new_with_simulation(
            one,
            two,
            42,
            SimulationConfig {
                mode,
                initial_hour: 12,
            },
        );
        assert!(game::transition(&state, 1, Input::Play(Command::EndTurn)).is_err());
        let experiment = Frame {
            state,
            events,
            actor: None,
            command: None,
            receipt: None,
            closed: None,
        };
        for index in 0..=PAGE {
            let id = format!("{name}-{index}");
            player.store()?.insert(&id, &experiment)?;
            assert!(player.show(&id, Some(1), true).is_err());
            for action in [Action::Resume, Action::Review, Action::Studio] {
                let intent = Intent::new(Product::Bbk, "local", action, Some(id.clone()))?;
                assert!(player.handle_intent(&intent, "local").is_err());
            }
        }
    }
    for resume_only in [false, true] {
        player.history(0, resume_only)?;
        assert_eq!(player.history.len(), 4);
        assert!(player
            .history
            .iter()
            .all(|entry| entry.id.starts_with("classic-")));
        player.history(3, resume_only)?;
        assert_eq!(player.history[0].id, "classic-1");
    }
    player.home()?;
    assert!(player.featured.is_some());
    let stored: i64 = player
        .store()?
        .0
        .query_row("SELECT count(*) FROM matches", [], |row| row.get(0))?;
    assert_eq!(stored, i64::try_from(4 + 2 * (PAGE + 1))?);
    Ok(())
}

#[test]
fn resume_handoff_restores_only_the_authorized_live_head() -> Result<()> {
    use fleetworks_launch::{Action, Intent, Product};

    let mut state = State::empty();
    state.db = Some(memory()?);
    let mut frame = state.setup.start(42)?;
    (frame.state, frame.events) = frame.state.pause().unwrap();
    let paused = frame.state.revision;
    state.store()?.insert("game-1", &frame)?;
    state.home()?;
    assert!(state.featured.is_some());
    assert_eq!(state.store()?.load("game-1", None)?.summary.head, paused);
    let resume = Intent::new(Product::Bbk, "local", Action::Resume, Some("game-1".into()))?;
    let review = Intent::new(Product::Bbk, "local", Action::Review, Some("game-1".into()))?;
    state.handle_intent(&review, "local")?;
    assert!(state.screen == Screen::Replay);
    assert!(state.handle_intent(&resume, "other").is_err());
    assert_eq!(state.store()?.load("game-1", None)?.summary.head, paused);
    state.handle_intent(&resume, "local")?;
    assert!(state.screen == Screen::Live);
    let head = state.position.as_ref().unwrap();
    assert_eq!(head.frame.state.status, SessionStatus::Active);
    assert_eq!(head.summary.head, paused + 1);
    state.show("game-1", Some(paused), true)?;
    state.handle_intent(&resume, "local")?;
    assert_eq!(
        state.position.as_ref().unwrap().frame.state.revision,
        paused + 1
    );
    state.history(0, false)?;
    state
        .store()?
        .0
        .execute("UPDATE matches SET perspectives=1", [])?;
    assert!(state.handle_intent(&resume, "local").is_err());
    assert!(state.screen == Screen::History);
    state.home()?;
    assert!(state.featured.is_none());
    assert_eq!(
        state.store()?.load("game-1", None)?.summary.head,
        paused + 1
    );
    Ok(())
}

#[test]
fn live_activity_is_ordered_and_private() -> Result<()> {
    use fleetworks_launch::{Activity, ActivityOperation, Instance, Product};

    // Isolate launch sockets, settings, and locks without mutating the rest
    // of the test process's environment.
    if std::env::var_os("FLEETWORKS_BBK_ACTIVITY_TEST").is_none() {
        let home = tempfile::tempdir()?;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "store::tests::live_activity_is_ordered_and_private",
            ])
            .env("HOME", home.path())
            .env("XDG_DATA_HOME", home.path())
            .env("XDG_CONFIG_HOME", home.path())
            .env("FLEETWORKS_BBK_ACTIVITY_TEST", "1")
            .status()?;
        assert!(status.success());
        return Ok(());
    }

    let mut player = State::empty();
    player.instance = Some(Instance::listen(Product::Bbk, "session")?);
    player.db = Some(memory()?);
    for entry in player.setup.teams.iter_mut().flatten() {
        entry.autopilot = true;
    }
    let frame = player.setup.start(42)?;
    player.store()?.insert("private", &frame)?;
    player.show("private", None, false)?;
    let other = Instance::listen(Product::Venture, "different")?;
    let venture = Instance::listen(Product::Venture, "session")?;
    player.submit("private", 1, Input::Plan)?;
    assert!(player
        .submit("private", 1, Input::Play(Command::EndTurn))
        .is_err());
    player.show("private", Some(1), true)?;
    assert!(player.submit("private", 1, Input::Plan).is_err());
    for operation in [
        ActivityOperation::BbkPlanning,
        ActivityOperation::BbkCommitted,
        ActivityOperation::BbkRejected,
    ] {
        assert_eq!(
            venture.poll_activity(),
            Some(Activity {
                operation,
                units: 1
            })
        );
    }
    assert!(other.poll_activity().is_none());
    assert!(venture.poll_activity().is_none());
    drop(venture);
    player.show("private", None, false)?;
    player.submit("private", 2, Input::Plan)?;
    assert_eq!(player.store()?.load("private", None)?.summary.head, 3);
    Ok(())
}

#[test]
fn neural_choice_follows_only_the_selected_unit_after_reopen() -> Result<()> {
    use crate::game::Pilot;
    use fleetworks_bbk_contracts::telemetry::Basis;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pilots.sqlite3");
    let mut setup = Setup::new(false);
    setup.set_pilot(0, 0, Pilot::Neural);
    setup.set_pilot(0, 1, Pilot::Planner);
    let id = Store::open(&path)?.start(&setup)?;
    let mut store = Store::open(&path)?;
    let before = store.load(&id, None)?;
    let unit = before.frame.state.order[0][0].clone();
    if before.frame.state.active().unwrap().id != unit {
        store.submit(&id, 1, Input::Play(Command::EndTurn))?;
    }
    let head = store.load(&id, None)?.summary.head;
    assert_eq!(before.neural_units, [unit.clone()]);
    assert_eq!(setup.pilot(0, 1), Pilot::Planner);
    assert_eq!(setup.pilot(1, 0), Pilot::Human);
    let comparison = store.submit_recorded(&id, head, Input::Plan)?.unwrap();
    assert_eq!(comparison.basis, Basis::Neural);
    assert!(comparison.is_valid());
    let saved = store.load(&id, None)?;
    assert_eq!(saved.neural_units, before.neural_units);
    assert!(saved
        .frame
        .receipt
        .as_deref()
        .unwrap()
        .starts_with("BBK neural net"));
    assert_eq!(
        comparison.options[usize::from(comparison.winner)],
        fleetworks_bbk_engine::decision::choice(saved.frame.command.as_ref().unwrap())
    );
    assert!(saved.project(None)?.2.is_none());
    assert!(store.submit(&id, 1, Input::Plan).is_err());
    assert_eq!(store.load(&id, Some(1))?.frame.state, before.frame.state);
    Ok(())
}
