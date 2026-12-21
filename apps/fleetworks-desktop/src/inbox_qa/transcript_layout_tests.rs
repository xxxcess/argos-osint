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

use super::local_message_time;
use super::threads::COLLAPSED_THREADS;
use super::threads::THREAD_TITLE;
use super::ANSWER_ROW;
use super::COMPOSER;
use super::CONTEXT_DIAL;
use super::MIN_INLINE_TRACE_WIDTH;
use super::QUESTION_ROW;
use super::REPLY;
use super::RESPONSE_TIME;
use super::SHORTCUT_REQUEST_ID_PREFIX;
use super::SOURCES_TOGGLE;
use super::TRACE_CONTENT;
use super::TRACE_TOGGLE;
use super::TRANSCRIPT_COLLAPSED;
use super::TRANSCRIPT_FOOTER;
use super::TRANSCRIPT_TOGGLE;
use crate::inbox::NOTIFICATIONS_SCROLL;
use crate::inbox::SCROLL;
use crate::State;

const DRAWER: &str = "inbox-body";
const JOB_ID: &str = "fixture-actor-seed-progress";
const ANSWER_CLOCK: &str = "chat-message-inbox-qa-answer-time";
const ANSWER_HEADER: &str = "chat-message-inbox-qa-answer-header";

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
    runtime.set_system_reduced_motion(true);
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
    const COMPLETED_AT: i64 = 1_767_225_600;
    let expected_clock = local_message_time(Some(COMPLETED_AT)).expect("fixture clock time");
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
        answer.accepted_at = Some(COMPLETED_AT - 2);
        answer.completed_at = Some(COMPLETED_AT);
        answer.cursor = 4;
        answer.reply = Some(SUMMARY.into());
        answer.context = Some(QaContextUsage::new(800, 480, 1));
        answer.response_time_ms = Some(2_400);
        answer.thinking_trace =
            Some(QaThinkingTrace::new(TRACE.into(), 182, 383, 22).with_input_window_tokens(512));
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
        assert_reply_timing(&runtime, &expected_clock);
        assert_transcript_controls(&runtime);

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
        assert!(runtime.find(RESPONSE_TIME).is_none());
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
        let shortcut = visible(&runtime, COLLAPSED_THREADS);
        assert_eq!(shortcut.label.as_deref(), Some("Threads: 1"));
        assert!(runtime.find(THREAD_TITLE).is_none());
        let toggle = visible(&runtime, TRANSCRIPT_TOGGLE);
        assert_eq!(toggle.label.as_deref(), Some("Expand transcript"));
        assert!(toggle.focusable && toggle.focused);
        let right_gap = strip[0] + strip[2] - toggle.rect[0] - toggle.rect[2];
        assert!(
            (0.0..=16.0).contains(&right_gap),
            "toggle belongs at the right edge"
        );
        assert!(
            shortcut.rect[0] + shortcut.rect[2] < toggle.rect[0],
            "the Threads shortcut precedes the chevron"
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

#[test]
fn collapsed_threads_shortcut_opens_general_or_the_saved_thread_list() {
    const DRAFT: &str = "Keep my unsent General question";
    for size in [(640.0, 480.0), (1280.0, 800.0)] {
        let mut state = ready_workstation();
        state.seed_inbox_qa_drawer_fixture();
        let general = QaThread::new(QaThreadScope::General, "General".into(), 1);
        state.seed_inbox_threads_fixture(vec![general.clone()], vec![], QaThreadScope::General);
        state.inbox_qa.draft = TextEdit::new(DRAFT);
        let mut runtime = opened_drawer(state, size);
        press(&mut runtime, TRANSCRIPT_TOGGLE);
        assert_eq!(
            visible(&runtime, COLLAPSED_THREADS).label.as_deref(),
            Some("General Chat")
        );
        press(&mut runtime, COLLAPSED_THREADS);
        assert_eq!(
            visible(&runtime, THREAD_TITLE).label.as_deref(),
            Some("General")
        );
        assert!(runtime.find(COMPOSER).is_none());
        assert!(runtime.find("inbox-qa-threads").is_none());
        assert_eq!(runtime.state.inbox_qa.draft.text, DRAFT);

        runtime.update(|state, _| {
            let job = QaThreadScope::Source {
                source: actor_seed_source(),
            };
            let readiness = QaThreadScope::Source {
                source: ChatSourceReference::new(ChatSourceKind::Readiness, "actor_search".into())
                    .unwrap(),
            };
            state.seed_inbox_threads_fixture(
                vec![
                    general,
                    QaThread::new(job, actor_seed_title(), 2),
                    QaThread::new(readiness, "Actor Search".into(), 3),
                ],
                vec![],
                QaThreadScope::General,
            );
        });
        runtime.frame(0.25);
        press(&mut runtime, TRANSCRIPT_TOGGLE);
        assert_eq!(
            visible(&runtime, COLLAPSED_THREADS).label.as_deref(),
            Some("Threads: 2")
        );
        press(&mut runtime, COLLAPSED_THREADS);
        assert!(!runtime.state.inbox.transcript_collapsed);
        assert!(runtime.find("inbox-qa-threads").is_some());
        assert!(runtime
            .find("inbox-qa-thread-general-current-arrow")
            .is_some());
        assert!(runtime.find(COMPOSER).is_none());
    }
}

fn assert_reply_timing(runtime: &Runtime<State>, expected_clock: &str) {
    let reply = visible(runtime, REPLY).rect;
    let header = visible(runtime, ANSWER_HEADER).rect;
    let clock = visible(runtime, ANSWER_CLOCK);
    let elapsed = visible(runtime, RESPONSE_TIME);
    assert_eq!(clock.text.as_deref(), Some(expected_clock));
    assert_eq!(elapsed.label.as_deref(), Some("Response time 2.4 s"));
    for rect in [clock.rect, elapsed.rect] {
        assert!(rect[0] >= header[0] && rect[0] + rect[2] <= header[0] + header[2] + 0.5);
        assert!(rect[1] >= header[1] && rect[1] + rect[3] <= header[1] + header[3] + 0.5);
    }
    let clock_center = clock.rect[1] + clock.rect[3] / 2.0;
    let elapsed_center = elapsed.rect[1] + elapsed.rect[3] / 2.0;
    assert!((clock_center - elapsed_center).abs() < 0.5);
    assert!(elapsed.rect[0] >= clock.rect[0] + clock.rect[2]);
    let top_gap = elapsed.rect[1] - reply[1];
    let right_gap = reply[0] + reply[2] - elapsed.rect[0] - elapsed.rect[2];
    assert!((0.0..=16.0).contains(&top_gap) && (0.0..=16.0).contains(&right_gap));
    let scroll = visible(runtime, SCROLL).rect;
    assert!(reply[1] >= scroll[1] && reply[1] + reply[3] <= scroll[1] + scroll[3] + 0.5);
}

fn assert_transcript_controls(runtime: &Runtime<State>) {
    let footer = visible(runtime, TRANSCRIPT_FOOTER).rect;
    let scroll = visible(runtime, SCROLL).rect;
    assert!(footer[1] >= scroll[1] + scroll[3] - 0.5);
    let context = visible(runtime, CONTEXT_DIAL);
    let cited = visible(runtime, SOURCES_TOGGLE);
    let thinking = visible(runtime, TRACE_TOGGLE);
    assert_eq!(context.label.as_deref(), Some("Model context window"));
    assert_eq!(
        thinking.label.as_deref(),
        Some("View thinking trace, 0.182 seconds")
    );
    assert!(runtime.elements().iter().any(|element| {
        !element.exiting
            && element.path.starts_with(&thinking.path)
            && element.text.as_deref() == Some("0.182 s")
            && element.visible == element.rect
    }));
    assert_eq!(cited.label.as_deref(), Some("Sources (1)"));
    for rect in [cited.rect, thinking.rect, context.rect] {
        assert!(rect[1] >= footer[1] && rect[1] + rect[3] <= footer[1] + footer[3] + 0.5);
    }
    let left_gap = cited.rect[0] - footer[0];
    assert!(
        (0.0..=16.0).contains(&left_gap),
        "Cited is the leftmost control"
    );
    let footer_center = footer[0] + footer[2] / 2.0;
    let thinking_center = thinking.rect[0] + thinking.rect[2] / 2.0;
    assert!((thinking_center - footer_center).abs() < 1.0);
    if footer[2] < MIN_INLINE_TRACE_WIDTH {
        assert!(cited.rect[0] + cited.rect[2] <= context.rect[0]);
        assert!(cited.rect[1] + cited.rect[3] <= thinking.rect[1] + 0.5);
        assert!(context.rect[1] + context.rect[3] <= thinking.rect[1] + 0.5);
    } else {
        assert!(cited.rect[0] + cited.rect[2] <= thinking.rect[0]);
        assert!(thinking.rect[0] + thinking.rect[2] <= context.rect[0]);
    }
    let right_gap = footer[0] + footer[2] - context.rect[0] - context.rect[2];
    assert!((0.0..=16.0).contains(&right_gap));
}

#[test]
fn compact_ask_assistant_reopens_a_collapsed_transcript_and_focuses_its_composer() {
    const QUESTION: &str = "What happened with this job?";
    let source = actor_seed_source();
    let scope = QaThreadScope::Source {
        source: source.clone(),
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
    assert!(runtime.find(ANSWER_ROW).is_some());
    assert!(runtime.find(QUESTION_ROW).is_some());
    assert!(runtime.accessibility_json().to_string().contains(QUESTION));
    assert!(runtime.find(COMPOSER).is_some());
    assert!(runtime
        .elements()
        .iter()
        .any(|element| element.focused && element.path.contains(COMPOSER)));
    let submitted = &runtime.state.inbox_qa.pending.as_ref().unwrap().request;
    assert_eq!(submitted.question, QUESTION);
    assert_eq!(submitted.thread.as_ref(), Some(&scope));
    assert_eq!(submitted.source.as_ref(), Some(&source));
    assert!(submitted.request_id.starts_with(SHORTCUT_REQUEST_ID_PREFIX));
}
