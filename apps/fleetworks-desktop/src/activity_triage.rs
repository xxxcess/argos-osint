//! Scoped Assistant shortcuts for Jobs and Inbox.

use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::chat::ChatSourceReference;
use fleetworks_contracts::context::Permission;
use rune::El;
use rune_kit::ControlSize;
use rune_kit::IconButton;
use rune_kit::IconButtonVariant;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::app::Load;
use crate::app::Page;
use crate::icons;
use crate::inbox_qa::ExplainOrigin;
use crate::logs::ActivityTab;
use crate::material::MetalFinish;
use crate::ui_components::ActionButton;
use crate::workspace_navigation::WorkspaceRoute;
use crate::State;

pub(crate) const JOB_EXPLAIN: &str = "triage-explain";
pub(crate) const THREAD_TOOLTIP: &str = "goto thread";

impl State {
    fn can_explain_activity(&self) -> bool {
        self.supports_workstation_triage()
            && self.assistant_settings_visible()
            && self.permission(Permission::SubmitInteractive)
    }

    pub(crate) fn permits_chat_source(&self, source: &ChatSourceReference) -> bool {
        match source.kind {
            ChatSourceKind::Job => self.permission(Permission::ReadWorkstationActivity),
            ChatSourceKind::Readiness => self.permission(Permission::ReadBackend),
            _ => false,
        }
    }

    fn triage_job_source(&self) -> Option<ChatSourceReference> {
        if !self.can_explain_activity()
            || self.page != Page::Jobs
            || self.activity_tab != ActivityTab::Jobs
            || self.inbox.open
            || self.settings_modal_open()
            || self.setup_gateway
        {
            return None;
        }
        let Load::Ready(detail) = &self.backend.detail else {
            return None;
        };
        if !detail.private_details_available
            || !detail.job.private_details_available
            || detail.job.status_only
            || self.triage_job_is_shared(&detail.job.id)
            || self.backend.selected_job.as_deref() != Some(detail.job.id.as_str())
        {
            return None;
        }
        let source = ChatSourceReference::new(ChatSourceKind::Job, detail.job.id.clone()).ok()?;
        self.permits_chat_source(&source).then_some(source)
    }

    fn explain_notice_source(&self, notice_id: u64) -> Option<(ChatSourceReference, &str)> {
        if !self.can_explain_activity() {
            return None;
        }
        let (source, title) = self.notification_source(notice_id)?;
        self.permits_chat_source(&source).then_some((source, title))
    }

    pub(crate) fn triage_job_is_shared(&self, id: &str) -> bool {
        matches!(&self.backend.detail, Load::Ready(detail) if detail.job.id == id
            && (!detail.private_details_available
                || !detail.job.private_details_available
                || detail.job.status_only))
            || self
                .scoped_jobs
                .find_row(id)
                .is_some_and(|job| !job.private_details_available || job.status_only)
    }
}

pub(crate) fn explain_notice_button(state: &State, notice_id: u64, kit: &Kit) -> Option<El> {
    let (source, _) = state.explain_notice_source(notice_id)?;
    let label = match source.kind {
        ChatSourceKind::Job => "Ask about this job",
        ChatSourceKind::Readiness => "Ask about this readiness check",
        _ => return None,
    };
    Some(
        explain_icon(state, label)
            .on_press_tx(move |state: &mut State, tx| {
                let Some((current, title)) = state
                    .explain_notice_source(notice_id)
                    .filter(|(current, _)| current == &source)
                else {
                    return;
                };
                let title = title.to_owned();
                let previous = state.workspace_route();
                if state.open_activity_assistant_route(
                    &current,
                    &title,
                    ExplainOrigin::Notification,
                    tx,
                ) {
                    state.set_workspace_return(previous, "inbox-toggle".into());
                }
            })
            .build(kit)
            .key(format!("inbox-item-{notice_id}-explain")),
    )
}

pub(crate) fn explain_job_button(
    state: &State,
    kit: &Kit,
    preferences: ViewPreferences,
) -> Option<El> {
    let source = state.triage_job_source()?;
    let guided = state.guided_inbox();
    let available = state.can_start_inbox_explanation();
    let button = ActionButton::new("Ask about this job")
        .icon(&icons::ASSISTANT_EXPLAIN)
        .key(JOB_EXPLAIN)
        .finish(MetalFinish::Fractured)
        .disabled(!available)
        .on_press_tx(move |state: &mut State, tx| {
            let Load::Ready(detail) = &state.backend.detail else {
                return;
            };
            if state.triage_job_source().as_ref() == Some(&source) {
                let title = detail.job.display_name();
                if state.open_activity_assistant_route(&source, &title, ExplainOrigin::Job, tx) {
                    state.set_workspace_return(
                        WorkspaceRoute::Jobs,
                        format!("activity-job-{}", source.id),
                    );
                }
            }
        })
        .build(
            kit,
            preferences,
            (!preferences.matte()).then_some(&state.pointer_offset),
        )
        .help(if guided {
            "Start a new conversation about this job"
        } else {
            THREAD_TOOLTIP
        });
    // Restore focus to the action's position even while an in-flight request disables it.
    Some(if available {
        button
    } else {
        rune::row()
            .key(JOB_EXPLAIN)
            .role("group")
            .label("Job Assistant action")
            .focusable(true)
            .tab_index(-1)
            .focus_ring(2.0, 2.0, kit.c.border_focus)
            .child(button.key("unavailable-action"))
    })
}

fn explain_icon(state: &State, label: &'static str) -> IconButton {
    IconButton::new(&icons::ASSISTANT_EXPLAIN)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Large)
        .label(label)
        .help(if state.guided_inbox() {
            "Start a new conversation about this source"
        } else {
            THREAD_TOOLTIP
        })
        .disabled(!state.can_start_inbox_explanation())
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::chat::QaPhase;
    use fleetworks_contracts::chat::QaSettings;
    use fleetworks_contracts::chat::QaThreadScope;
    use fleetworks_contracts::chat::QA_TRIAGE_FEATURE;
    use fleetworks_workstation::native::BackendKind;
    use rune::Env;
    use rune::Key;
    use rune::KeyEvent;
    use rune::Mods;
    use rune::Runtime;
    use rune::TextEdit;

    use super::*;

    fn triage_state() -> State {
        let mut state = crate::tests::registered_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        let capabilities = state
            .connection
            .capabilities
            .as_mut()
            .expect("capabilities");
        capabilities.features.push(QA_TRIAGE_FEATURE.into());
        capabilities.permissions.push(Permission::SubmitInteractive);
        state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Starting, 1, 1, true), None);
        state.page = Page::Workstation;
        state
    }

    fn runtime(initial: State) -> Runtime<State> {
        let mut runtime = Runtime::new(
            initial,
            crate::app::view,
            (640.0, 480.0),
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

    fn press(runtime: &mut Runtime<State>, key: &'static str, now: f64) {
        runtime.update(|_, tx| {
            tx.scroll_into_view(key);
            tx.focus(key, true);
        });
        runtime.frame(now);
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some(key)
                && element.focused
                && element.visible == element.rect
        }));
        runtime.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        runtime.frame(now + 0.1);
    }

    fn assert_shortcut_response(runtime: &Runtime<State>, question: &str) {
        assert!(runtime.find("inbox-qa-exchange").is_some());
        assert!(runtime.find("inbox-qa-live-answer").is_some());
        let (_, question_y) = runtime
            .find("inbox-qa-question-row")
            .expect("submitted question");
        let (_, phase_y) = runtime.find("inbox-qa-phase-queued").expect("queued phase");
        assert!(question_y < phase_y);
        assert!(runtime.find("inbox-qa-explain-preview").is_none());
        assert!(runtime.elements().iter().any(|element| {
            !element.exiting
                && element.text.as_deref() == Some(question)
                && element.visible == element.rect
        }));
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains(question));
        assert!(tree.contains("Waiting for the backend to accept this question."));
    }

    #[test]
    fn readiness_notice_submits_a_question_once_the_generator_is_ready() {
        const EXPLAIN: &str = "inbox-item-1-explain";
        const QUESTION: &str = "What happened with this readiness check?";
        let mut initial = triage_state();
        initial.fixture_show_triage_notice();
        let mut runtime = runtime(initial);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("View status"));
        assert!(tree.contains("Preparing the selected Assistant generator"));
        assert!(!tree.contains(QUESTION));
        assert!(!runtime.elements().iter().any(|element| {
            element.path.contains("inbox-qa-composer") && element.focusable && !element.exiting
        }));
        assert!(runtime.find("inbox-qa-send").is_none());
        assert!(runtime.find("inbox-qa-exchange").is_none());
        assert!(runtime
            .elements()
            .iter()
            .any(|element| { element.key.as_deref() == Some(EXPLAIN) && !element.focusable }));
        press(&mut runtime, "inbox-item-1-row", 0.5);
        assert!(runtime.find("inbox-item-1-detail").is_none());
        let unread = runtime.state.inbox.unread();

        runtime.update(|state, _| {
            state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 2, 1, true), None);
        });
        runtime.frame(0.9);
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some(EXPLAIN)
                && element.help.as_deref() == Some("goto thread")
        }));
        press(&mut runtime, EXPLAIN, 1.0);
        assert_shortcut_response(&runtime, QUESTION);
        assert_eq!(runtime.state.workspace_route(), WorkspaceRoute::Assistant);
        assert!(runtime.find("assistant-start").is_some());
        assert!(runtime.find("inbox-layer").is_none());
        assert!(runtime.find("inbox-item-1-detail").is_none());
        assert_eq!(runtime.state.inbox.unread(), unread);
    }

    fn private_job_state() -> State {
        let mut initial = triage_state();
        initial.page = Page::Jobs;
        let job = crate::backend::ActivityJob {
            id: "private-index-job".into(),
            app: "Workstation".into(),
            title: "Actor index".into(),
            operation: "actor_reindex".into(),
            state: "running".into(),
            phase: "indexing".into(),
            active_since: String::new(),
            finished_at: String::new(),
            progress_done: None,
            progress_total: None,
            error_summary: String::new(),
            private_details_available: true,
            activity_actions_available: false,
            status_only: false,
            can_cancel: false,
            can_retry: false,
            can_stop: false,
            stop_pauses: false,
            can_resume: false,
            can_delete: false,
            action_reason_code: String::new(),
        };
        initial.backend.selected_job = Some(job.id.clone());
        initial.backend.detail = Load::Ready(crate::backend::JobDetail {
            job,
            stages: Vec::new(),
            private_details_available: true,
            activity_actions_available: false,
            resources: Default::default(),
            maintenance_result: None,
        });
        initial
    }

    #[test]
    fn private_job_shortcut_opens_assistant_and_returns_to_jobs() {
        let mut initial = private_job_state();
        initial.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 2, 1, true), None);
        let mut runtime = runtime(initial);
        let buttons: Vec<_> = runtime
            .elements()
            .into_iter()
            .filter(|element| {
                !element.exiting && element.label.as_deref() == Some("Ask about this job")
            })
            .collect();
        assert_eq!(buttons.len(), 1);
        let button = &buttons[0];
        assert_eq!(button.key.as_deref(), Some(JOB_EXPLAIN));
        assert_eq!(button.help.as_deref(), Some("goto thread"));
        assert_eq!(button.role, "button");
        assert!(button.text.is_none());
        assert!(button.rect[2] > button.rect[3]);

        press(&mut runtime, JOB_EXPLAIN, 0.5);
        assert_shortcut_response(&runtime, "How far along is it?");

        assert_eq!(runtime.state.workspace_route(), WorkspaceRoute::Assistant);
        assert!(runtime.find("inbox-layer").is_none());
        press(&mut runtime, "workspace-route-return", 0.9);
        assert!(!runtime.state.inbox.open);
        assert_eq!(runtime.state.workspace_route(), WorkspaceRoute::Jobs);
    }

    #[test]
    fn guided_job_action_announces_and_opens_a_new_conversation() {
        let mut initial = private_job_state();
        initial.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 2, 1, true), None);
        initial.seed_inbox_threads_fixture(Vec::new(), Vec::new(), QaThreadScope::General);
        initial.fixture_enable_guided_inbox();
        let mut runtime = runtime(initial);
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some(JOB_EXPLAIN)
                && element.label.as_deref() == Some("Ask about this job")
                && element.help.as_deref() == Some("Start a new conversation about this job")
        }));

        press(&mut runtime, JOB_EXPLAIN, 0.5);
        assert!(runtime.find("inbox-qa-source-context").is_some());
        assert!(runtime.find("inbox-qa-first-question").is_some());
        assert!(runtime.find("inbox-qa-question-row").is_none());
    }

    #[test]
    fn shared_job_hides_explanation() {
        let mut initial = private_job_state();
        initial.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 2, 1, true), None);
        let mut runtime = runtime(initial);
        assert!(runtime
            .elements()
            .iter()
            .any(|element| { element.key.as_deref() == Some(JOB_EXPLAIN) && element.focusable }));
        runtime.update(|state, _| {
            if let Load::Ready(detail) = &mut state.backend.detail {
                detail.job.status_only = true;
                detail.private_details_available = false;
            }
        });
        runtime.frame(0.8);
        assert!(runtime.find(JOB_EXPLAIN).is_none());
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Private details and logs are unavailable for this shared job."));
    }
}
