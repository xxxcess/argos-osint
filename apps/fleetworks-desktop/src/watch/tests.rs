use super::*;

fn runtime(scene: &str, size: (f32, f32)) -> rune::Runtime<State> {
    let mut state = crate::tests::registered_fixture();
    state.seed_studio_vigil_fixture(scene == "detail");
    let mut runtime = rune::Runtime::new(
        state,
        crate::app::view,
        size,
        rune::Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.set_system_reduced_motion(true);
    runtime.frame(0.0);
    runtime.frame(0.1);
    runtime
}

fn press(runtime: &mut rune::Runtime<State>, key: &str) {
    runtime.update(|_, tx| {
        tx.scroll_into_view(key.to_owned());
        tx.focus(key.to_owned(), true);
    });
    runtime.frame(0.5);
    assert!(
        runtime
            .elements()
            .iter()
            .any(|element| element.key.as_deref() == Some(key) && element.focused),
        "{key}"
    );
    runtime.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    runtime.frame(0.5);
}

#[test]
fn studio_history_is_read_only_and_keeps_its_selection_on_return() {
    for size in [(640.0, 480.0), (1280.0, 800.0)] {
        let mut app = runtime("history", size);
        let before = app.state.watch_snapshot().unwrap().observations.clone();
        assert_eq!(app.state.workspace_route(), WorkspaceRoute::Studio);
        assert!(app.find("studio-vigil-back").is_some());
        press(&mut app, "studio-vigil-record-21");
        assert!(app.find("studio-observation-jump-back").is_some());
        let tree = app.accessibility_json().to_string();
        assert!(tree.contains("Catalog sync") && tree.contains("Recorded finding"));
        for forbidden in [
            "Start Vigil",
            "Stop Vigil",
            "Mark reviewed",
            "Open in Vigil",
            "Check file hash",
            "Ask Assistant about observation",
        ] {
            assert!(!tree.contains(forbidden), "{forbidden}");
        }
        press(&mut app, "studio-observation-jump-back");
        assert!(app.find("studio-vigil-record-21").is_some());
        assert_eq!(before, app.state.watch_snapshot().unwrap().observations);
        press(&mut app, "studio-vigil-back");
        assert!(app.find("studio-source-vigil").is_some());
        assert!(!app.state.studio_app_data_open());
    }
}

#[test]
fn loss_of_record_or_registration_cannot_leave_an_evidence_copy_in_studio() {
    let mut app = runtime("detail", (1280.0, 800.0));
    assert!(app.state.studio_vigil_open());
    assert!(app.state.retained_watch_observation(21).is_some());
    app.update(|state, _| {
        state
            .watch
            .snapshot
            .as_mut()
            .unwrap()
            .observations
            .retain(|row| row.id != 21);
    });
    app.frame(0.2);
    assert!(app
        .accessibility_json()
        .to_string()
        .contains("This observation is no longer available."));
    assert!(app.state.retained_watch_observation(21).is_none());
    app.update(|state, tx| {
        state.registration.context = None;
        assert!(!state.studio_vigil_open());
        assert!(state.watch_snapshot().is_none());
        assert!(!state.open_studio_observation(22, "test", tx));
        assert!(state.poll_watch(0.3, tx));
        assert!(state.watch.snapshot.is_none());
    });
}

#[test]
fn read_access_allows_studio_without_maintenance_but_revocation_hides_records() {
    let mut state = crate::tests::registered_fixture();
    state.seed_watch_fixture("denied");
    assert!(state.watch_supported());
    assert!(!state.watch_can_write());
    assert!(state.retained_watch_observation(21).is_some());
    let mut tx = Tx::default();
    state.open_workspace_route(WorkspaceRoute::Studio, &mut tx);
    state.open_studio_vigil(&mut tx);
    assert!(state.open_studio_observation(21, "test", &mut tx));
    state
        .connection
        .capabilities
        .as_mut()
        .unwrap()
        .permissions
        .retain(|p| *p != Permission::ReadWorkstationActivity);
    assert!(!state.studio_vigil_open());
    assert!(state.retained_watch_observation(21).is_none());
    assert!(state.watch_snapshot().is_none());
}

#[test]
fn standalone_handoff_opens_only_read_only_studio_even_without_assistant_access() {
    let mut state = crate::tests::registered_fixture();
    state.seed_watch_fixture("denied");
    let mut tx = Tx::default();
    state.open_workspace_route(WorkspaceRoute::Today, &mut tx);
    state
        .connection
        .capabilities
        .as_mut()
        .unwrap()
        .permissions
        .retain(|p| *p != Permission::SubmitInteractive);
    state.open_vigil_handoff(0, &mut tx);
    assert_eq!(state.workspace_route(), WorkspaceRoute::Today);
    state.open_vigil_handoff(21, &mut tx);
    assert_eq!(state.workspace_route(), WorkspaceRoute::Studio);
    assert_eq!(state.studio_vigil_selection(), Some(21));
    assert!(!state.inbox.open);
    state.registration.context = None;
    state.open_vigil_handoff(22, &mut tx);
    assert!(!state.studio_vigil_open());
    assert!(state.retained_watch_observation(22).is_none());
}
