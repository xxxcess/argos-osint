use super::*;
use fleetworks_contracts::watch::Action;

fn runtime(scene: &str, size: (f32, f32)) -> rune::Runtime<State> {
    let mut state = crate::tests::registered_fixture();
    state.seed_watch_fixture(scene);
    let mut runtime = rune::Runtime::new(
        state,
        crate::app::view,
        size,
        rune::Env {
            system_dark: true,
            scale: 1.0,
        },
    );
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
fn watch_scenes_expose_navigation_in_both_window_sizes() {
    for size in [(640.0, 480.0), (1280.0, 800.0)] {
        for scene in [
            "app",
            "files",
            "network",
            "investigation",
            "graph",
            "studio",
            "replay",
            "tools",
            "settings",
        ] {
            let app = runtime(scene, size);
            assert!(app.find("watch-back").is_some(), "{scene} {size:?}");
            assert!(app.find("watch-stop").is_some(), "{scene} {size:?}");
        }
    }
}

#[test]
fn keyboard_investigation_keeps_the_record_across_graph_and_replay() {
    let mut app = runtime("app", (1280.0, 800.0));
    press(&mut app, "watch-inspect-21");
    press(&mut app, "watch-graph");
    assert_eq!(app.state.watch.screen, Some(Screen::Graph));
    assert_eq!(app.state.watch.selected, Some(21));
    press(&mut app, "watch-review");
    assert!(app.state.watch.record(21).unwrap().reviewed);
    press(&mut app, "watch-replay");
    assert_eq!(app.state.page, Page::Brain);
    assert_eq!(app.state.watch.selected, Some(21));
    assert_eq!(
        app.state
            .watch
            .record(21)
            .unwrap()
            .decision
            .as_ref()
            .unwrap()
            .selected,
        Action::LinkHost
    );
}

#[test]
fn stopping_and_reopening_does_not_start_collection_without_confirmation() {
    let mut app = runtime("app", (640.0, 480.0));
    press(&mut app, "watch-stop");
    press(&mut app, "watch-files");
    press(&mut app, "watch-start");
    assert!(!app.state.watch.snapshot.as_ref().unwrap().enabled);
    press(&mut app, "watch-cancel");
    assert!(!app.state.watch.snapshot.as_ref().unwrap().enabled);
    press(&mut app, "watch-start");
    press(&mut app, "watch-confirm");
    assert!(app.state.watch.snapshot.as_ref().unwrap().enabled);
}

#[test]
fn preview_is_bound_to_an_exact_digest_and_access_mode() {
    let mut app = runtime("files", (1280.0, 800.0));
    press(&mut app, "watch-inspect-9");
    press(&mut app, "watch-lookup");
    assert!(app.find("watch-digest-preview").is_some());
    let watch = &mut app.state.watch;
    let preview = watch.confirm.clone().unwrap();
    let mut response = watch.snapshot.clone().unwrap();
    response.access = Access::Offline;
    watch.receive(Ok(response.clone()));
    assert!(!watch.valid_confirmation(&preview));
    assert!(watch.confirm.is_none());
    response.access = Access::Review;
    response
        .observations
        .iter_mut()
        .find(|r| r.id == 9)
        .unwrap()
        .sha256 = Some("0".repeat(64));
    watch.receive(Ok(response));
    assert!(!watch.valid_confirmation(&preview));
}

#[test]
fn read_only_access_prevents_mutation_and_scope_loss_hides_the_snapshot() {
    let mut state = crate::tests::registered_fixture();
    assert!(!state.watch_supported());
    state.seed_watch_fixture("app");
    assert!(state.watch_supported());
    state
        .connection
        .capabilities
        .as_mut()
        .unwrap()
        .permissions
        .retain(|p| *p != Permission::MaintainBackend);
    state.watch_command(Command::Run {
        id: 12,
        action: Action::LinkHost,
    });
    assert!(state.watch.result.is_some());
    state.watch_command(Command::Stop);
    assert!(state.watch.snapshot.as_ref().unwrap().enabled);
    state.registration.context = None;
    assert!(!state.watch_scope_matches());
    assert!(!state.watch_supported());
}
