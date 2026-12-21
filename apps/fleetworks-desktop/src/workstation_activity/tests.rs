use super::*;
use fleetworks_contracts::readiness::ReadinessCheck;
use fleetworks_contracts::readiness::ReadinessState;
use fleetworks_contracts::readiness::WorkstationReadiness;
use rune::Env;
use rune::KeyEvent;
use rune::Runtime;
use rune::WheelEvent;

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_786_800_000 + seconds, 0).expect("synthetic observation time")
}

fn tool_job(state: &str, active: i64, finished: Option<i64>) -> ActivityJob {
    serde_json::from_value(serde_json::json!({
        "id": "synthetic-tool",
        "app": "tools",
        "title": "Private title not copied into activity",
        "operation": "manual_tool",
        "state": state,
        "phase": "",
        "active_since": at(active).to_rfc3339(),
        "finished_at": finished.map(|time| at(time).to_rfc3339()).unwrap_or_default(),
        "progress_done": null,
        "progress_total": null,
        "error_summary": "",
        "private_details_available": true,
        "activity_actions_available": false,
        "status_only": false
    }))
    .expect("synthetic tool job")
}

#[test]
fn job_transitions_reject_duplicate_and_stale_reads_and_project_tools_once() {
    let mut observations = JobObservations::default();
    let running = tool_job("running", 1, None);
    let completed = tool_job("completed", 1, Some(3));
    assert!(observations.observe(&running, Some(at(2))).is_some());
    assert!(observations.observe(&running, Some(at(2))).is_none());
    let (source, title, _, _) = observations
        .observe(&completed, Some(at(4)))
        .expect("an actual terminal observation");
    assert_eq!(title, "Tool job completed");
    assert!(Filter::Jobs.includes(&source) && Filter::Tools.includes(&source));
    assert!(observations.observe(&completed, Some(at(4))).is_none());
    assert!(observations.observe(&running, Some(at(2))).is_none());
    assert!(observations.observe(&running, Some(at(5))).is_none());
    assert!(observations
        .observe(&tool_job("running", 6, None), Some(at(7)))
        .is_some());
}

#[test]
fn activity_retention_and_assistant_cursor_are_bounded() {
    let mut activity = ActivityState::default();
    activity.observe_assistant(
        "synthetic-turn".into(),
        2,
        QaTurnState::Running,
        Some(QaTurnStage::Writing),
        at(2),
    );
    activity.observe_assistant(
        "synthetic-turn".into(),
        1,
        QaTurnState::Running,
        Some(QaTurnStage::Thinking),
        at(3),
    );
    assert_eq!(activity.events.len(), 1);
    assert_eq!(activity.events[0].title, "Assistant is writing");
    for index in 0..inbox::MAX_ITEMS * 2 {
        activity.observe_assistant(format!("turn-{index}"), 1, QaTurnState::Queued, None, at(4));
    }
    assert_eq!(activity.assistant_cursors.len(), inbox::MAX_ITEMS);
    assert_eq!(activity.events.len(), inbox::MAX_ITEMS);
}

fn readiness(state: &mut State, condition: ReadinessState) {
    state.readiness = Load::Ready(WorkstationReadiness::new(
        "synthetic-deployment".into(),
        at(0).to_rfc3339(),
        vec![ReadinessCheck::new(
            ReadinessCheckId::Gateway,
            condition,
            "synthetic_check".into(),
            "Synthetic check message.".into(),
            at(0).to_rfc3339(),
        )],
    ));
}

fn status_runtime(mut state: State, size: (f32, f32)) -> Runtime<State> {
    state.page = crate::Page::Workstation;
    state.workstation_status_checks_open = false;
    state.workstation_status.activity_open = true;
    let mut runtime = Runtime::new(
        state,
        crate::app::view,
        size,
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.set_system_reduced_motion(true);
    runtime.frame(0.0);
    runtime.frame(0.1);
    runtime.update(|_, tx| tx.scroll_into_view("workstation-activity"));
    runtime.frame(0.1);
    let (panel, _) = runtime
        .presented("workstation-activity")
        .expect("Activity panel");
    assert!(
        panel[3] <= size.1 - 48.0,
        "activity fits below the toolbar at {size:?}"
    );
    runtime
}

fn visible_center(runtime: &Runtime<State>, key: &str) -> (f32, f32) {
    let (x, y) = runtime.find(key).unwrap_or_else(|| panic!("missing {key}"));
    assert!(
        runtime.contains("workstation-body", x, y)
            && runtime.contains("workstation-activity", x, y)
            && runtime.contains(key, x, y),
        "{key} is clipped at ({x}, {y})"
    );
    (x, y)
}

fn assert_activity_focus(runtime: &Runtime<State>, key: &str) -> rune::ElementInfo {
    visible_center(runtime, key);
    runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(key) && element.focused && !element.exiting)
        .unwrap_or_else(|| panic!("expected keyboard focus on {key}"))
}

fn activate(runtime: &mut Runtime<State>, key: &str) {
    runtime.update(|_, tx| {
        tx.scroll_into_view(key);
        tx.focus(key, true);
    });
    runtime.frame(0.1);
    assert_activity_focus(runtime, key);
    runtime.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    runtime.frame(0.1);
}

fn click_search(runtime: &mut Runtime<State>) {
    runtime.update(|_, tx| tx.scroll_into_view("workstation-activity-search"));
    runtime.frame(0.1);
    let (x, y) = visible_center(runtime, "workstation-activity-search/value/input");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.1);
    assert!(runtime.state.workstation_activity.query.focused);
}

fn activity_fixture(count: u64, source: Source) -> State {
    let mut state = crate::tests::registered_fixture();
    state.fixture_observe_workstation_activity(at(0));
    for index in 1..=count {
        state.workstation_activity.push(
            source.clone(),
            format!("Synthetic transition {index}"),
            "A synthetic transition was observed.",
            at(index as i64),
            StatusTone::Cyan,
        );
    }
    state
}

fn rendered_rows(runtime: &Runtime<State>) -> Vec<u64> {
    runtime
        .elements()
        .into_iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| {
            element
                .key
                .as_deref()?
                .strip_prefix("workstation-activity-event-")?
                .strip_suffix("-toggle")?
                .parse()
                .ok()
        })
        .collect()
}

#[test]
fn activity_fitting_page_waits_for_wheel_or_keyboard_and_caps_the_viewport() {
    let state = activity_fixture(12, Source::Connection);
    let mut runtime = status_runtime(state, (1600.0, 1200.0));
    let (viewport, _) = runtime.presented(FEED_SCROLL).expect("Activity viewport");
    assert!(
        (viewport[3] - FEED_MAX_HEIGHT).abs() < 0.1,
        "tall Activity feed must fit at most five collapsed rows: {viewport:?}"
    );
    assert_eq!(runtime.scroll_at_bottom(FEED_SCROLL), Some(true));
    assert_eq!(rendered_rows(&runtime), [12, 11, 10, 9, 8]);

    activate(&mut runtime, SHOW_OLDER);
    assert_eq!(rendered_rows(&runtime), (3..=12).rev().collect::<Vec<_>>());
    assert_activity_focus(&runtime, "workstation-activity-event-7-toggle");

    activate(&mut runtime, Filter::All.key());
    assert_eq!(rendered_rows(&runtime), [12, 11, 10, 9, 8]);
    let (x, y) = visible_center(&runtime, FEED_SCROLL);
    for _ in 0..3 {
        runtime.wheel_event(WheelEvent::new(0.0, -24.0).at(x, y));
    }
    runtime.frame(0.1);
    runtime.frame(0.1);
    assert_eq!(rendered_rows(&runtime), (3..=12).rev().collect::<Vec<_>>());
    assert_eq!(runtime.scroll_at_bottom(FEED_SCROLL), Some(false));
}

#[test]
fn activity_scroll_appends_five_then_the_remaining_older_rows() {
    // The same height constrains the feed across compact, medium and wide layouts.
    // The separate fitting-page test covers a tall window and its explicit paging.
    for size in [(1280.0, 480.0), (640.0, 480.0), (1100.0, 480.0)] {
        let state = activity_fixture(12, Source::Connection);
        let mut runtime = status_runtime(state, size);
        let (viewport, _) = runtime.presented(FEED_SCROLL).expect("Activity viewport");
        assert!(
            viewport[3] > 0.0 && viewport[3] < FEED_MAX_HEIGHT,
            "{viewport:?} at {size:?}"
        );
        assert_eq!(rendered_rows(&runtime), [12, 11, 10, 9, 8]);
        assert_eq!(runtime.scroll_at_bottom(FEED_SCROLL), Some(false));

        let (x, y) = visible_center(&runtime, FEED_SCROLL);
        runtime.wheel(x, y, -1000.0);
        runtime.frame(0.1);
        let anchor = "workstation-activity-event-8-toggle";
        let (at_boundary, _) = runtime
            .presented(anchor)
            .expect("last event of the first page");
        runtime.frame(0.1);
        assert_eq!(rendered_rows(&runtime), (3..=12).rev().collect::<Vec<_>>());
        assert_eq!(
            runtime.presented(anchor).expect("retained event").0,
            at_boundary
        );
        assert_eq!(runtime.scroll_at_bottom(FEED_SCROLL), Some(false));

        runtime.wheel(x, y, -1000.0);
        runtime.frame(0.1);
        runtime.frame(0.1);
        assert_eq!(rendered_rows(&runtime), (1..=12).rev().collect::<Vec<_>>());
        assert!(runtime.find(SHOW_OLDER).is_none());
    }
}

#[test]
fn tab_from_search_reveals_the_first_event_below_the_toolbar() {
    let mut state = activity_fixture(3, Source::Connection);
    state.backend_kind = fleetworks_workstation::native::BackendKind::Local;
    state.page = crate::app::Page::Workstation;
    let mut runtime = status_runtime(state, (640.0, 480.0));
    runtime.set_full_keyboard_access(false);
    click_search(&mut runtime);
    runtime.update(|_, tx| tx.scroll_to_y("workstation-body", 0.0));
    runtime.frame(0.1);
    runtime.key(KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    });
    runtime.frame(0.1);
    let row = assert_activity_focus(&runtime, "workstation-activity-event-3-toggle");
    assert_eq!(row.visible, row.rect);
}

#[test]
fn compact_activity_keeps_older_events_and_retry_reachable_after_a_failed_refresh() {
    const RETRY: &str = "workstation-activity-retry";
    const ROW: &str = "workstation-activity-event-7-toggle";
    let mut state = activity_fixture(12, Source::Connection);
    state.readiness = Load::Failed("Synthetic refresh failure".into());
    let mut runtime = status_runtime(state, (640.0, 480.0));
    let (x, y) = visible_center(&runtime, RETRY);
    assert!(runtime.contains(FEED_SCROLL, x, y));
    assert_eq!(rendered_rows(&runtime), [12, 11, 10, 9, 8]);

    activate(&mut runtime, SHOW_OLDER);
    assert_eq!(rendered_rows(&runtime), (3..=12).rev().collect::<Vec<_>>());
    let row = assert_activity_focus(&runtime, ROW);
    assert!(row.rect[3] >= ROW_HEIGHT);
    assert_eq!(row.visible, row.rect, "focused row is clipped");

    runtime.update(|state, _| {
        state.workstation_activity.push(
            Source::Connection,
            "New observation",
            "A new event arrived during review.",
            at(13),
            StatusTone::Cyan,
        );
    });
    runtime.frame(0.1);
    assert_eq!(assert_activity_focus(&runtime, ROW).rect, row.rect);
    visible_center(&runtime, SHOW_OLDER);
    activate(&mut runtime, "workstation-activity-return-live");
    assert_activity_focus(&runtime, Filter::All.key());
    assert_eq!(rendered_rows(&runtime), [13, 12, 11, 10, 9]);
    visible_center(&runtime, RETRY);
    activate(&mut runtime, RETRY);
    assert!(matches!(runtime.state.readiness, Load::Loading));
    assert!(runtime.find(RETRY).is_none());
}

#[test]
fn activity_filter_and_search_restart_paging_across_the_retained_events() {
    let mut state = activity_fixture(6, Source::Health(ReadinessCheckId::Gateway));
    for index in 7..=12 {
        state.workstation_activity.push(
            Source::Connection,
            format!("Synthetic transition {index}"),
            "A synthetic transition was observed.",
            at(index),
            StatusTone::Cyan,
        );
    }
    let mut runtime = status_runtime(state, (1280.0, 800.0));
    assert_eq!(rendered_rows(&runtime), [12, 11, 10, 9, 8]);
    activate(&mut runtime, SHOW_OLDER);
    assert_eq!(rendered_rows(&runtime), (3..=12).rev().collect::<Vec<_>>());
    activate(&mut runtime, Filter::Health.key());
    assert_eq!(rendered_rows(&runtime), [6, 5, 4, 3, 2]);
    activate(&mut runtime, SHOW_OLDER);
    assert_eq!(rendered_rows(&runtime), [6, 5, 4, 3, 2, 1]);

    click_search(&mut runtime);
    runtime.key(KeyEvent {
        key: Key::Text("synthetic transition".into()),
        mods: Mods::default(),
    });
    runtime.frame(0.1);
    assert_eq!(rendered_rows(&runtime), [6, 5, 4, 3, 2]);
    activate(&mut runtime, SHOW_OLDER);
    assert_eq!(rendered_rows(&runtime), [6, 5, 4, 3, 2, 1]);
}

#[test]
fn activity_shows_local_time_above_age_and_updates_without_new_events() {
    let mut state = crate::tests::registered_fixture();
    state.fixture_observe_workstation_activity(at(179));
    state.workstation_activity.push(
        Source::Connection,
        "Previous transition",
        "An earlier observation.",
        at(-120),
        StatusTone::Cyan,
    );
    state.workstation_activity.push(
        Source::Connection,
        "Current transition",
        "The current observation.",
        at(0),
        StatusTone::Cyan,
    );
    let sequence = state.workstation_activity.sequence;
    let key = format!("workstation-activity-event-{sequence}");
    let clock = at(0).with_timezone(&Local).format("%-I:%M %p").to_string();
    let mut runtime = status_runtime(state, (640.0, 800.0));
    let tree = runtime.accessibility_json().to_string();
    assert!(tree.contains(&format!("{clock}, 2m ago")));

    let toggle = format!("{key}-toggle");
    let (row, _) = runtime.presented(&toggle).expect("Activity row");
    let (time, _) = runtime
        .presented(&format!("{key}-time"))
        .expect("local time");
    let (age, _) = runtime
        .presented(&format!("{key}-age"))
        .expect("elapsed time");
    assert!(
        time[1] + time[3] <= age[1] + 0.01,
        "local time {time:?} should sit above elapsed time {age:?}"
    );
    for bounds in [time, age] {
        assert!(
            bounds[0] >= row[0]
                && bounds[1] >= row[1]
                && bounds[0] + bounds[2] <= row[0] + row[2]
                && bounds[1] + bounds[3] <= row[1] + row[3],
            "timestamp line {bounds:?} should fit in {row:?}"
        );
    }

    runtime.update(|state, tx| {
        assert!(
            observe_at(state, at(180), Some(tx)),
            "the elapsed-minute boundary should request a redraw"
        );
    });
    runtime.frame(0.1);
    assert_eq!(runtime.state.workstation_activity.sequence, sequence);
    assert_eq!(
        runtime.presented(&toggle).expect("existing Activity row").0,
        row
    );
    let tree = runtime.accessibility_json().to_string();
    assert!(tree.contains(&format!("{clock}, 3m ago")));

    activate(&mut runtime, &toggle);
    assert_activity_focus(&runtime, &toggle);
    assert_eq!(runtime.state.workstation_activity.expanded, Some(sequence));
    let previous_time = at(-120)
        .with_timezone(&Local)
        .format("%-I:%M %p")
        .to_string();
    let expanded = runtime.accessibility_json().to_string();
    assert!(expanded.contains(&format!("{previous_time} · Previous transition")));
}

#[test]
fn activity_filter_search_and_expansion_keep_inbox_unread_and_clear_scope() {
    fn filter_state(node: &serde_json::Value, key: &str, expected: &str) -> bool {
        if node["key"].as_str() == Some(key) {
            return node["states"]
                .as_array()
                .is_some_and(|states| states.iter().any(|state| state.as_str() == Some(expected)));
        }
        node["children"].as_array().is_some_and(|children| {
            children
                .iter()
                .any(|child| filter_state(child, key, expected))
        })
    }

    let mut state = crate::tests::registered_fixture();
    readiness(&mut state, ReadinessState::Ready);
    state.fixture_observe_workstation_activity(at(0));
    readiness(&mut state, ReadinessState::Degraded);
    state.fixture_observe_workstation_activity(at(1));
    let mut runtime = status_runtime(state, (1280.0, 800.0));
    assert_eq!(runtime.state.inbox.unread(), 1);
    activate(&mut runtime, Filter::Tools.key());
    assert!(runtime.find("workstation-activity-event-1").is_none());
    activate(&mut runtime, Filter::Health.key());
    let tree = runtime.accessibility_json();
    assert!(filter_state(&tree, Filter::Health.key(), "checked"));
    assert!(filter_state(&tree, Filter::Tools.key(), "unchecked"));
    activate(&mut runtime, "workstation-activity-event-1-toggle");
    assert_activity_focus(&runtime, "workstation-activity-event-1-toggle");
    assert_eq!(runtime.state.workstation_activity.expanded, Some(1));
    assert_eq!(runtime.state.inbox.unread(), 1);

    click_search(&mut runtime);
    runtime.key(KeyEvent {
        key: Key::Text("no such event".into()),
        mods: Mods::default(),
    });
    runtime.frame(0.1);
    assert_eq!(
        runtime.state.workstation_activity.query.text,
        "no such event"
    );
    assert!(runtime.find("workstation-activity-event-1").is_none());
    assert_eq!(runtime.state.inbox.unread(), 1);

    runtime.update(|state, _| {
        state.invalidate_origin();
        state.fixture_observe_workstation_activity(at(3));
    });
    runtime.frame(0.1);
    assert!(runtime.state.workstation_activity.events.is_empty());
    assert_eq!(runtime.state.workstation_activity.expanded, None);
    assert!(runtime.state.workstation_activity.query.text.is_empty());
    assert!(runtime.find("workstation-activity-event-1").is_none());
}

#[test]
fn activity_preserves_the_scrolled_anchor_when_events_arrive() {
    let state = activity_fixture(24, Source::Connection);
    let mut runtime = status_runtime(state, (1280.0, 800.0));
    activate(&mut runtime, SHOW_OLDER);
    runtime.update(|_, tx| tx.scroll_to_y(FEED_SCROLL, 160.0));
    runtime.frame(0.1);
    runtime.frame(0.1);
    let (viewport, _) = runtime.presented(FEED_SCROLL).expect("activity viewport");
    let anchor = "workstation-activity-event-20-toggle";
    let (before, _) = runtime.presented(anchor).expect("visible activity row");
    visible_center(&runtime, anchor);
    assert!(
        before[1] >= viewport[1] && before[1] < viewport[1] + viewport[3],
        "{before:?} in {viewport:?}"
    );

    runtime.update(|state, _| {
        state.workstation_activity.push(
            Source::Connection,
            "A new observation",
            "An observation arrived during review.",
            at(25),
            StatusTone::Cyan,
        );
    });
    runtime.frame(0.1);
    let (after, _) = runtime.presented(anchor).expect("preserved activity row");
    assert!(
        (after[1] - before[1]).abs() < 1.0,
        "{before:?} moved to {after:?}"
    );
    assert!(runtime.find("workstation-activity-return-live").is_some());
    assert!(runtime.find("workstation-activity-event-25").is_none());

    runtime.update(|state, _| {
        for i in 1..=inbox::MAX_ITEMS + 1 {
            state.workstation_activity.push(
                Source::Connection,
                "Another new observation",
                "",
                at(25 + i as i64),
                StatusTone::Cyan,
            );
        }
    });
    runtime.frame(0.1);
    assert_eq!(
        runtime.state.workstation_activity.pending.len(),
        inbox::MAX_ITEMS
    );
    assert_eq!(runtime.presented(anchor).expect("retained anchor").0, after);
    activate(&mut runtime, "workstation-activity-return-live");
    assert!(runtime.state.workstation_activity.pending.is_empty());
    assert_eq!(
        runtime.state.workstation_activity.events.len(),
        inbox::MAX_ITEMS
    );
    assert!(runtime
        .state
        .workstation_activity
        .scroll
        .get()
        .is_some_and(|at| at.offset <= LIVE_TOLERANCE));
    assert_eq!(rendered_rows(&runtime).len(), PAGE_SIZE);
    assert!(runtime.find("workstation-activity-return-live").is_none());
}

#[test]
fn access_rejection_hides_retained_job_activity_immediately() {
    let mut state = crate::tests::registered_fixture();
    state.fixture_workstation_active_jobs(vec![tool_job("running", 1, None)]);
    state.fixture_observe_workstation_activity(at(2));
    assert_eq!(state.workstation_activity.events.len(), 1);

    let ticket = state
        .workstation_status
        .active_jobs
        .begin_active_preview()
        .expect("scoped refresh ticket");
    state.complete_workstation_active_jobs(
        ticket,
        Err(fleetworks_contracts::ClientError::Status(403)),
    );
    assert!(!state
        .workstation_activity
        .scope
        .as_ref()
        .expect("prior activity scope")
        .matches(&state));
    assert!(recent_events(&state).is_empty());
    assert_eq!(state.workstation_activity.loaded_count(&state), 0);
    state.fixture_observe_workstation_activity(at(3));
    assert!(state.workstation_activity.events.is_empty());
}

#[test]
fn today_preview_shows_three_newest_events_without_mutating_the_feed() {
    let state = activity_fixture(7, Source::Connection);
    let titles: Vec<_> = recent_events(&state)
        .into_iter()
        .map(|event| event.title.as_str())
        .collect();
    assert_eq!(
        titles,
        [
            "Synthetic transition 7",
            "Synthetic transition 6",
            "Synthetic transition 5"
        ]
    );
    assert_eq!(state.workstation_activity.loaded_count(&state), 7);
}
