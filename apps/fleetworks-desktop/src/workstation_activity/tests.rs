use super::*;
use fleetworks_contracts::readiness::ReadinessCheck;
use fleetworks_contracts::readiness::ReadinessState;
use fleetworks_contracts::readiness::WorkstationReadiness;
use rune::Env;
use rune::KeyEvent;
use rune::Runtime;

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
    runtime
}

fn activate(runtime: &mut Runtime<State>, key: &str) {
    runtime.update(|_, tx| tx.focus(key, true));
    runtime.frame(0.1);
    runtime.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    runtime.frame(0.1);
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
    assert_eq!(runtime.state.workstation_activity.expanded, Some(1));
    assert_eq!(runtime.state.inbox.unread(), 1);

    let (x, y) = runtime
        .find("workstation-activity-search/value/input")
        .expect("visible Activity search editor");
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(0.1);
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
    let mut state = crate::tests::registered_fixture();
    state.fixture_observe_workstation_activity(at(0));
    for i in 1..=24 {
        state.workstation_activity.push(
            Source::Connection,
            format!("Synthetic transition {i}"),
            "A synthetic transition was observed.",
            at(i),
            StatusTone::Cyan,
        );
    }
    let mut runtime = status_runtime(state, (1280.0, 800.0));
    runtime.update(|_, tx| tx.scroll_to_y(FEED_SCROLL, 160.0));
    runtime.frame(0.1);
    runtime.frame(0.1);
    let (viewport, _) = runtime.presented(FEED_SCROLL).expect("activity viewport");
    let anchor = "workstation-activity-event-20-toggle";
    let (before, _) = runtime.presented(anchor).expect("visible activity row");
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
    assert!(runtime.state.workstation_activity.scroll_offset.get() <= LIVE_TOLERANCE);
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
    state.fixture_observe_workstation_activity(at(3));
    assert!(state.workstation_activity.events.is_empty());
}
