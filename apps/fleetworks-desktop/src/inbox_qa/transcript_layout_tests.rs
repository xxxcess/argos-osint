use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::chat::ChatSourceReference;
use fleetworks_contracts::chat::QaFinding;
use fleetworks_contracts::chat::QaPhase;
use fleetworks_contracts::chat::QaSettings;
use fleetworks_contracts::chat::QaThinkingTrace;
use fleetworks_contracts::chat::QaThread;
use fleetworks_contracts::chat::QaThreadScope;
use fleetworks_contracts::chat::QaTurn;
use fleetworks_contracts::chat::QaTurnState;
use fleetworks_contracts::chat::QA_TRIAGE_FEATURE;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::job_display_name;
use fleetworks_contracts::qa_worker::QaContextUsage;
use fleetworks_workstation::native::BackendKind;
use rune::ElementInfo;
use rune::Env;
use rune::Key;
use rune::KeyEvent;
use rune::Mods;
use rune::Runtime;
use rune::TextEdit;

use super::threads::THREAD_TITLE;
use super::COMPOSER;
use super::CONTEXT_DIAL;
use super::EXPLAIN_PREVIEW;
use super::RESPONSE_TIME;
use super::SOURCES_TOGGLE;
use super::TRACE_CONTENT;
use super::TRACE_TOGGLE;
use super::TRANSCRIPT_COLLAPSED;
use super::TRANSCRIPT_FOOTER;
use super::TRANSCRIPT_METRICS;
use super::TRANSCRIPT_TOGGLE;
use crate::inbox::NOTIFICATIONS_SCROLL;
use crate::inbox::SCROLL;
use crate::State;

const DRAWER: &str = "inbox-body";
const JOB_ID: &str = "fixture-actor-seed-progress";

fn ready_workstation() -> State {
    let mut state = crate::tests::registered_fixture();
    state.backend_kind = BackendKind::Local;
    state.connection.origin = TextEdit::new("local://embedded");
    let capabilities = state
        .connection
        .capabilities
        .as_mut()
        .expect("capabilities");
    capabilities.permissions.push(Permission::SubmitInteractive);
    capabilities.features.push(QA_TRIAGE_FEATURE.into());
    state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 1, 1, true), None);
    state
}

fn actor_seed_source() -> ChatSourceReference {
    ChatSourceReference::new(ChatSourceKind::Job, JOB_ID.into()).expect("fixture source")
}

fn actor_seed_title() -> String {
    job_display_name("actor_seed", "Actor catalog seed job")
}

fn opened_drawer(state: State, size: (f32, f32)) -> Runtime<State> {
    let mut runtime = Runtime::new(
        state,
        crate::app::view,
        size,
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.reduced_motion = true;
    runtime.frame(0.0);
    runtime.frame(0.25);
    runtime
}

fn visible(runtime: &Runtime<State>, key: &str) -> ElementInfo {
    let element = runtime
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(key) && !element.exiting)
        .unwrap_or_else(|| panic!("missing {key}"));
    assert_eq!(element.visible, element.rect, "clipped {key}");
    assert!(
        element.rect[2] > 0.0 && element.rect[3] > 0.0,
        "empty {key}"
    );
    element
}

fn press(runtime: &mut Runtime<State>, key: &str) {
    let [x, y, width, height] = visible(runtime, key).rect;
    runtime.pointer_down(x + width * 0.5, y + height * 0.5);
    runtime.pointer_up(x + width * 0.5, y + height * 0.5);
    runtime.frame(0.25);
    runtime.frame(0.25);
}

#[test]
fn transcript_collapse_preserves_draft_thread_and_trace_and_expands_notifications() {
    const DRAFT: &str = "Which source had the most recent update?";
    const SUMMARY: &str = "Actor catalog indexing is still running.";
    const TRACE: &str = "Check the saved job and use only its latest available observation.";
    for size in [(640.0, 480.0), (1280.0, 800.0)] {
        let source = actor_seed_source();
        let scope = QaThreadScope::Source {
            source: source.clone(),
        };
        let title = actor_seed_title();
        let heading = format!("{title}: {JOB_ID}");
        let mut answer = QaTurn::queued(
            "fixture-layout-turn".into(),
            "fixture-layout-request".into(),
            "How far along is this job?".into(),
        );
        answer.thread = Some(scope.clone());
        answer.state = QaTurnState::Answered;
        answer.cursor = 4;
        answer.reply = Some(SUMMARY.into());
        answer.context = Some(QaContextUsage::new(800, 480, 1));
        answer.response_time_ms = Some(2_400);
        answer.thinking_trace =
            Some(QaThinkingTrace::new(TRACE.into(), 1_400, 383, 22).with_input_window_tokens(512));
        answer.findings.push(QaFinding::new(
            source,
            title.clone(),
            SUMMARY.into(),
            0,
            SUMMARY.len() as u32,
            "2026-01-01T00:00:00Z".into(),
        ));

        let mut state = ready_workstation();
        state.seed_inbox_qa_overflow_fixture();
        state.seed_inbox_threads_fixture(
            vec![QaThread::new(scope.clone(), title, 1_767_225_600_000)],
            vec![answer],
            scope.clone(),
        );
        let mut runtime = opened_drawer(state, size);
        assert_eq!(
            visible(&runtime, THREAD_TITLE).label.as_deref(),
            Some(heading.as_str())
        );
        assert_eq!(
            visible(&runtime, TRANSCRIPT_TOGGLE).label.as_deref(),
            Some("Collapse transcript")
        );
        assert_transcript_accounting(&runtime);

        runtime.update(|_, tx| tx.focus(COMPOSER, true));
        runtime.frame(0.25);
        runtime.key(KeyEvent {
            key: Key::Text(DRAFT.into()),
            mods: Mods::default(),
        });
        runtime.frame(0.25);
        assert_eq!(runtime.state.inbox_qa.draft.text, DRAFT);
        press(&mut runtime, TRACE_TOGGLE);
        assert!(runtime.find(TRACE_CONTENT).is_some());
        let expanded_notifications = visible(&runtime, NOTIFICATIONS_SCROLL).rect;

        press(&mut runtime, TRANSCRIPT_TOGGLE);
        assert!(runtime.state.inbox.transcript_collapsed);
        let collapsed_notifications = visible(&runtime, NOTIFICATIONS_SCROLL).rect;
        assert!(
            collapsed_notifications[3] > expanded_notifications[3] + 24.0,
            "collapse should give Notifications more space at {size:?}"
        );
        let strip = visible(&runtime, TRANSCRIPT_COLLAPSED).rect;
        let drawer = visible(&runtime, DRAWER).rect;
        let title = visible(&runtime, THREAD_TITLE);
        assert_eq!(title.label.as_deref(), Some(heading.as_str()));
        let toggle = visible(&runtime, TRANSCRIPT_TOGGLE);
        assert_eq!(toggle.label.as_deref(), Some("Expand transcript"));
        assert!(toggle.focusable && toggle.focused);
        let right_gap = strip[0] + strip[2] - toggle.rect[0] - toggle.rect[2];
        assert!(
            (0.0..=16.0).contains(&right_gap),
            "toggle belongs at the right edge"
        );
        assert!(
            title.rect[0] < toggle.rect[0],
            "thread title precedes the toggle"
        );
        assert!((strip[1] + strip[3] - drawer[1] - drawer[3]).abs() < 1.0);
        for key in [SCROLL, COMPOSER, TRACE_CONTENT, CONTEXT_DIAL, RESPONSE_TIME] {
            assert!(
                runtime.find(key).is_none(),
                "{key} must be hidden while collapsed"
            );
        }
        assert_eq!(runtime.state.inbox_qa.selected_thread(), Some(&scope));
        assert_eq!(runtime.state.inbox_qa.draft.text, DRAFT);

        press(&mut runtime, TRANSCRIPT_TOGGLE);
        assert!(!runtime.state.inbox.transcript_collapsed);
        assert!(runtime.find(TRANSCRIPT_COLLAPSED).is_none());
        assert!(runtime.find(SCROLL).is_some());
        assert!(runtime.find(COMPOSER).is_some());
        assert!(runtime.find(TRACE_CONTENT).is_some());
        assert_eq!(
            visible(&runtime, CONTEXT_DIAL).label.as_deref(),
            Some("Thinking context window")
        );
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains(TRACE) && tree.contains(DRAFT));
        assert!(visible(&runtime, TRANSCRIPT_TOGGLE).focused);
        assert_eq!(runtime.state.inbox_qa.selected_thread(), Some(&scope));
        assert_eq!(runtime.state.inbox_qa.draft.text, DRAFT);
        assert!(
            (visible(&runtime, NOTIFICATIONS_SCROLL).rect[3] - expanded_notifications[3]).abs()
                < 1.0
        );
    }
}

fn assert_transcript_accounting(runtime: &Runtime<State>) {
    let footer = visible(runtime, TRANSCRIPT_FOOTER).rect;
    let scroll = visible(runtime, SCROLL).rect;
    assert!(footer[1] >= scroll[1] + scroll[3] - 0.5);
    let context = visible(runtime, CONTEXT_DIAL);
    let time = visible(runtime, RESPONSE_TIME);
    let cited = visible(runtime, SOURCES_TOGGLE);
    let metrics = visible(runtime, TRANSCRIPT_METRICS).rect;
    let thinking = visible(runtime, TRACE_TOGGLE).rect;
    assert_eq!(context.label.as_deref(), Some("Model context window"));
    assert_eq!(time.label.as_deref(), Some("Response time 2.4 s"));
    assert_eq!(cited.label.as_deref(), Some("Sources (1)"));
    for rect in [cited.rect, metrics] {
        assert!(rect[1] >= footer[1] && rect[1] + rect[3] <= footer[1] + footer[3] + 0.5);
    }
    let left_gap = cited.rect[0] - footer[0];
    assert!(
        (0.0..=16.0).contains(&left_gap),
        "Cited is the leftmost control"
    );
    assert!(metrics[0] >= cited.rect[0] + cited.rect[2]);
    for rect in [context.rect, time.rect, thinking] {
        assert!(rect[0] >= metrics[0] && rect[0] + rect[2] <= metrics[0] + metrics[2] + 0.5);
        assert!(rect[1] >= metrics[1] && rect[1] + rect[3] <= metrics[1] + metrics[3] + 0.5);
    }
    let right_gap = footer[0] + footer[2] - metrics[0] - metrics[2];
    assert!((0.0..=16.0).contains(&right_gap));
}

#[test]
fn compact_ask_assistant_reopens_a_collapsed_transcript_and_focuses_its_composer() {
    let scope = QaThreadScope::Source {
        source: actor_seed_source(),
    };
    let title = actor_seed_title();
    let heading = format!("{title}: {JOB_ID}");
    let mut state = ready_workstation();
    state.fixture_show_triage_actor_seed_notice();
    state.seed_inbox_threads_fixture(
        vec![QaThread::new(scope.clone(), title, 1_767_225_600_000)],
        vec![],
        QaThreadScope::General,
    );
    let mut runtime = opened_drawer(state, (640.0, 480.0));
    press(&mut runtime, TRANSCRIPT_TOGGLE);
    assert!(runtime.state.inbox.transcript_collapsed);
    assert!(runtime.find(COMPOSER).is_none());
    press(&mut runtime, "inbox-item-1-explain");
    assert!(!runtime.state.inbox.transcript_collapsed);
    assert_eq!(runtime.state.inbox_qa.selected_thread(), Some(&scope));
    assert_eq!(
        visible(&runtime, THREAD_TITLE).label.as_deref(),
        Some(heading.as_str())
    );
    assert!(runtime.find(EXPLAIN_PREVIEW).is_some());
    assert!(runtime.find(COMPOSER).is_some());
    assert!(runtime
        .elements()
        .iter()
        .any(|element| element.focused && element.path.contains(COMPOSER)));
    assert!(runtime.state.inbox_qa.pending.is_none());
}
