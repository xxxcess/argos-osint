use fleetworks_contracts::capabilities::Capabilities;
use fleetworks_contracts::connect::RegistrationReceipt;
use fleetworks_contracts::context::ActivityScope;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::context::RegisteredContext;
use rune::Env;
use rune::Key;
use rune::KeyEvent;
use rune::Mods;
use rune::Runtime;

use super::JobAction;
use super::JobActionReceipt;
use super::JobActionRequest;
use super::JobActionResponse;
use crate::app;
use crate::app::Intent;
use crate::app::Load;
use crate::app::Page;
use crate::app::State;
use crate::backend::ActivityJob;
use crate::backend::ActivityJobs;
use crate::backend::JobDetail;
use crate::backend::ReadKind;
use crate::backend::ReadResult;
use crate::connection::ConnectionStatus;

fn fixture() -> State {
    let mut state = State::fixture();
    state.page = Page::Jobs;
    state.connection.status = ConnectionStatus::Connected;
    let mut capabilities = Capabilities::default();
    capabilities.permissions = vec![
        Permission::ReadBackend,
        Permission::ReadWorkstationActivity,
        Permission::CancelJob,
        Permission::ResumeJob,
        Permission::RetryJob,
        Permission::StopJob,
        Permission::DeleteJob,
    ];
    state.connection.capabilities = Some(capabilities);
    let registration = RegistrationReceipt::new(
        "synthetic-deployment".into(),
        "synthetic-node".into(),
        "synthetic-registration".into(),
        Some("192.0.2.42".parse().expect("synthetic IP")),
        1,
    );
    let context = RegisteredContext::new(
        registration,
        1,
        1,
        "synthetic-config".into(),
        "synthetic-access".into(),
    )
    .expect("synthetic registered proof");
    state.registration.context = Some(context.clone());
    state.sync_jobs_binding();
    let job = ActivityJob {
        id: "synthetic-job".into(),
        app: "atlas".into(),
        title: "Synthetic queued collection".into(),
        operation: "atlas_cycle".into(),
        state: "queued".into(),
        phase: "queued".into(),
        active_since: String::new(),
        finished_at: String::new(),
        progress_done: None,
        progress_total: None,
        error_summary: String::new(),
        private_details_available: true,
        activity_actions_available: true,
        status_only: false,
        can_cancel: true,
        can_retry: false,
        can_stop: false,
        stop_pauses: false,
        can_resume: false,
        can_delete: false,
        action_reason_code: "supported".into(),
    };
    state.backend.jobs = Load::Ready(ActivityJobs {
        rows: vec![job.clone()],
        activity_scope: ActivityScope::for_workstation(&context),
        relation_counts_available: false,
        activity_actions_available: true,
    });
    state.backend.detail = Load::Ready(JobDetail {
        job,
        resources: Default::default(),
        maintenance_result: None,
        stages: Vec::new(),
        private_details_available: true,
        activity_actions_available: true,
    });
    state.backend.selected_job = Some("synthetic-job".into());
    state.registration.context = Some(context);
    state.fixture_effect = Some(reply);
    state
}

fn reply(state: &mut State, intent: &Intent) {
    match intent {
        Intent::PrepareJobAction { .. } => {
            let confirmation = state
                .job_actions
                .confirmation
                .clone()
                .expect("confirmed action");
            let request = JobActionRequest::new(
                confirmation.job_id.clone(),
                "synthetic-action-request".into(),
            );
            state.complete_job_action_preparation(
                state.job_actions.revision(),
                Ok((confirmation, request)),
            );
        }
        Intent::PostJobAction { action } => {
            let pauses =
                matches!(&state.backend.detail, Load::Ready(detail) if detail.job.stop_pauses);
            let lifecycle = match action {
                JobAction::Cancel => "cancelled",
                JobAction::Retry | JobAction::Resume => "queued",
                JobAction::Stop if pauses => "paused",
                JobAction::Stop => "cancelled",
                JobAction::Delete => "deleted",
                _ => "cancelled",
            };
            let receipt = JobActionReceipt::new(
                "synthetic-action-receipt".into(),
                "synthetic-job".into(),
                *action,
                lifecycle.into(),
                u64::from(*action != JobAction::Delete),
            );
            state.complete_job_action(
                state.job_actions.revision(),
                Ok(JobActionResponse::from_receipt(receipt)),
            );
        }
        _ => {}
    }
}

#[test]
fn queued_state_does_not_grant_an_action_without_server_availability_and_permission() {
    let mut state = fixture();
    if let Load::Ready(detail) = &mut state.backend.detail {
        detail.job.can_cancel = false;
    }
    state.preview_job_action(JobAction::Cancel);
    assert!(state.job_actions.confirmation.is_none());
    if let Load::Ready(detail) = &mut state.backend.detail {
        detail.job.can_cancel = true;
        detail.job.state = "running".into();
    }
    state.preview_job_action(JobAction::Cancel);
    assert!(state.job_actions.confirmation.is_none());
    if let Load::Ready(detail) = &mut state.backend.detail {
        detail.job.state = "queued".into();
    }
    state
        .connection
        .capabilities
        .as_mut()
        .expect("fixture permissions")
        .permissions
        .retain(|permission| *permission != Permission::CancelJob);
    state.preview_job_action(JobAction::Cancel);
    assert!(
        state.job_actions.confirmation.is_none(),
        "mere job visibility cannot grant cancellation"
    );
    assert!(state.intents.is_empty());
}

fn job_fixture(job_state: &str) -> State {
    let mut state = fixture();
    if let Load::Ready(detail) = &mut state.backend.detail {
        detail.job.state = job_state.into();
        detail.job.can_cancel = matches!(job_state, "queued" | "paused");
        detail.job.can_stop = job_state == "running";
        detail.job.can_resume = job_state == "paused";
        detail.job.can_delete = matches!(job_state, "completed" | "failed" | "cancelled");
    }
    state.sync_log_binding();
    state.scoped_logs.rows.push(
        serde_json::from_value(serde_json::json!({
            "id": "synthetic-job-event",
            "ts": "2026-11-12T12:00:00Z",
            "severity": "info",
            "app": "atlas",
            "event_type": "phase",
            "message": "Synthetic operational summary",
            "job_id": "synthetic-job",
            "task_id": "",
            "attempt_id": "",
            "run_id": "",
        }))
        .expect("synthetic scoped log summary"),
    );
    state
}

fn assert_job_toolbar_action(runtime: &Runtime<State>, key: &str) {
    let elements = runtime.elements();
    let element = |key: &str| {
        elements
            .iter()
            .find(|element| element.key.as_deref() == Some(key) && !element.exiting)
            .unwrap_or_else(|| panic!("expected {key}"))
    };
    let bounds = |key: &str| element(key).target;
    let [back_left, back_top, back_width, back_height] = bounds("jobs-back-to-list");
    let [action_left, action_top, action_width, action_height] = bounds(key);
    let [toolbar_left, toolbar_top, toolbar_width, toolbar_height] = bounds("job-logs-toolbar");
    let [group_left, _, group_width, _] = bounds("job-logs-actions");
    let [_, logs_top, _, _] = bounds("jobs-logs-body");
    let [_, progress_top, _, progress_height] = bounds("job-recorded-progress");
    if progress_top < logs_top {
        assert!(back_top + back_height <= progress_top);
        assert!(progress_top + progress_height <= action_top + 1.0);
        assert!(action_left >= group_left);
        assert!(group_left + group_width <= toolbar_left + toolbar_width + 1.0);
    } else {
        assert!(back_left + back_width <= action_left);
        assert!((action_top + action_height / 2.0 - back_top - back_height / 2.0).abs() <= 1.0);
        assert!((group_left + group_width - toolbar_left - toolbar_width).abs() <= 1.0);
    }
    assert!(action_left + action_width <= group_left + group_width + 1.0);
    assert!(toolbar_top + toolbar_height <= logs_top + 1.0);
    assert_eq!(action_height, 44.0);
    let action_path = format!("{}/", element(key).path);
    assert!(elements.iter().any(|element| {
        element.key.as_deref() == Some("rock-texture") && element.path.starts_with(&action_path)
    }));
}

#[test]
fn selected_job_log_actions_confirm_with_safe_focus_and_reconcile_the_receipt() {
    const CONFIRM: &str = "job-action-confirm";
    const KEEP: &str = "job-action-keep";
    for (job_state, action, preview, receipt) in [
        (
            "queued",
            JobAction::Cancel,
            "job-cancel-preview",
            "Job cancelled",
        ),
        (
            "running",
            JobAction::Stop,
            "job-stop-preview",
            "Job stopped",
        ),
        (
            "completed",
            JobAction::Delete,
            "job-delete-preview",
            "Job and logs deleted",
        ),
        (
            "failed",
            JobAction::Delete,
            "job-delete-preview",
            "Job and logs deleted",
        ),
        (
            "cancelled",
            JobAction::Delete,
            "job-delete-preview",
            "Job and logs deleted",
        ),
    ] {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime = Runtime::new(
                job_fixture(job_state),
                app::view,
                size,
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.reduced_motion = true;
            let mut clock = 0.0;
            runtime.frame(clock);
            for key in [
                "job-cancel-preview",
                "job-resume-preview",
                "job-stop-preview",
                "job-delete-preview",
            ] {
                assert_eq!(runtime.find(key).is_some(), key == preview);
            }
            assert!(runtime.find(CONFIRM).is_none());
            assert!(runtime.find("job-retry-preview").is_none());
            assert_job_toolbar_action(&runtime, preview);

            click(&mut runtime, preview, &mut clock);
            assert!(runtime.state.intents.is_empty());
            assert!(runtime.find(preview).is_none());
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(KEEP)
                    && element.label.as_deref() == Some("Keep job")
                    && element.focused
            }));
            if action == JobAction::Delete {
                assert!(runtime.accessibility_json().to_string().contains(
                    "This permanently removes the job, its child jobs, and their stored logs."
                ));
            }
            runtime.key(KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            });
            clock += 1.0 / 60.0;
            runtime.frame(clock);
            assert!(runtime.find(CONFIRM).is_none());
            assert!(runtime
                .elements()
                .iter()
                .any(|element| { element.key.as_deref() == Some(preview) && element.focused }));
            assert!(runtime.state.intents.is_empty());

            click(&mut runtime, preview, &mut clock);
            click(&mut runtime, CONFIRM, &mut clock);
            assert!(matches!(runtime.state.job_actions.response, Load::Ready(_)));
            assert!(runtime.find(preview).is_none());
            assert!(runtime.find(CONFIRM).is_none());
            assert!(runtime.find("job-action-receipt").is_some());
            assert!(runtime.accessibility_json().to_string().contains(receipt));
            assert_eq!(
                runtime.state.intents.iter().filter(|intent| {
                    matches!(intent, Intent::PostJobAction { action: posted } if *posted == action)
                }).count(),
                1
            );
            if action == JobAction::Delete {
                assert!(runtime.state.backend.selected_job.is_none());
                assert!(matches!(runtime.state.backend.detail, Load::Idle));
                assert!(runtime.state.scoped_logs.rows.is_empty());
                assert!(runtime.find("activity-job-synthetic-job").is_none());
                assert!(runtime.elements().iter().any(|element| {
                    element.key.as_deref() == Some("job-action-receipt") && element.focused
                }));
            } else {
                assert!(
                    matches!(&runtime.state.backend.detail, Load::Ready(detail) if detail.job.state == job_state),
                    "the receipt leaves the authoritative job row for refresh"
                );
                if action == JobAction::Stop {
                    assert_eq!(runtime.state.scoped_logs.rows.len(), 1);
                }
            }
        }
    }
}

fn observe_seed_state(state: &mut State, lifecycle: &str) {
    let Load::Ready(detail) = &state.backend.detail else {
        panic!("synthetic Actor seed detail");
    };
    let mut detail = detail.clone();
    detail.job.operation = "actor_seed".into();
    detail.job.state = lifecycle.into();
    detail.job.can_stop = lifecycle == "running";
    detail.job.stop_pauses = detail.job.can_stop;
    detail.job.can_resume = lifecycle == "paused";
    detail.job.can_cancel = lifecycle == "paused";
    detail.job.progress_done = Some(12);
    detail.job.progress_total = Some(20);
    observe_job_detail(state, detail);
}

fn observe_job_detail(state: &mut State, detail: JobDetail) {
    let revision = state
        .backend
        .revisions
        .entry(ReadKind::JobDetail)
        .or_default();
    *revision += 1;
    let revision = *revision;
    state.complete_backend_read(
        ReadKind::JobDetail,
        revision,
        Ok(ReadResult::JobDetail(Box::new(detail))),
    );
}

#[test]
fn actor_seed_stop_and_resume_keep_progress_logs_and_only_authorized_actions() {
    const STOP: &str = "job-stop-preview";
    const RESUME: &str = "job-resume-preview";
    const CANCEL: &str = "job-cancel-preview";
    const CONFIRM: &str = "job-action-confirm";
    for size in [(640.0, 480.0), (1280.0, 800.0)] {
        let mut state = job_fixture("running");
        observe_seed_state(&mut state, "running");
        let mut runtime = Runtime::new(
            state,
            app::view,
            size,
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.reduced_motion = true;
        let mut clock = 0.0;
        runtime.frame(clock);
        assert!(runtime.find(STOP).is_some());
        assert!(runtime.find(RESUME).is_none());
        assert!(runtime.find(CANCEL).is_none());
        click(&mut runtime, STOP, &mut clock);
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("pauses Actor seed at its saved checkpoint"));
        click(&mut runtime, CONFIRM, &mut clock);
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Job paused"));
        assert!(runtime.find(RESUME).is_none());

        runtime.update(|state, _| observe_seed_state(state, "paused"));
        clock += 1.0 / 60.0;
        runtime.frame(clock);
        assert_job_toolbar_action(&runtime, RESUME);
        assert_job_toolbar_action(&runtime, CANCEL);
        assert!(runtime.find(STOP).is_none());
        assert!(runtime.find("job-delete-preview").is_none());
        assert_eq!(runtime.state.scoped_logs.rows.len(), 1);
        click(&mut runtime, RESUME, &mut clock);
        assert!(runtime
            .elements()
            .iter()
            .any(|element| { element.label.as_deref() == Some("Stay paused") && element.focused }));
        click(&mut runtime, CONFIRM, &mut clock);
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Resume queued"));
        assert!(runtime.find(RESUME).is_none());
        assert!(runtime.find(CANCEL).is_none());

        for lifecycle in ["queued", "running"] {
            runtime.update(move |state, _| observe_seed_state(state, lifecycle));
            clock += 1.0 / 60.0;
            runtime.frame(clock);
        }
        assert!(runtime.find(STOP).is_some());
        assert_eq!(runtime.state.scoped_logs.rows.len(), 1);
        assert!(
            matches!(&runtime.state.backend.detail, Load::Ready(detail) if detail.job.progress_done == Some(12))
        );
    }
}

#[test]
fn paused_actions_use_independent_permission_and_availability_and_keep_logs_on_cancel() {
    let mut state = job_fixture("paused");
    observe_seed_state(&mut state, "paused");
    let Load::Ready(detail) = &mut state.backend.detail else {
        panic!("paused seed detail")
    };
    detail.job.can_cancel = false;
    assert!(state
        .job_action_disabled_reason(JobAction::Cancel)
        .is_some());
    assert!(state
        .job_action_disabled_reason(JobAction::Resume)
        .is_none());
    let Load::Ready(detail) = &mut state.backend.detail else {
        panic!("paused seed detail")
    };
    detail.job.can_cancel = true;
    state
        .connection
        .capabilities
        .as_mut()
        .expect("synthetic permissions")
        .permissions
        .retain(|permission| *permission != Permission::ResumeJob);
    assert!(state
        .job_action_disabled_reason(JobAction::Resume)
        .is_some());
    assert!(state
        .job_action_disabled_reason(JobAction::Delete)
        .is_some());
    let mut runtime = Runtime::new(
        state,
        app::view,
        (640.0, 480.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    runtime.reduced_motion = true;
    let mut clock = 0.0;
    runtime.frame(clock);
    assert!(runtime.find("job-resume-preview").is_none());
    assert!(runtime.find("job-delete-preview").is_none());
    click(&mut runtime, "job-cancel-preview", &mut clock);
    assert!(!runtime.state.intents.iter().any(|intent| matches!(
        intent,
        Intent::PrepareJobAction { .. } | Intent::PostJobAction { .. }
    )));
    click(&mut runtime, "job-action-confirm", &mut clock);
    assert!(
        matches!(&runtime.state.job_actions.response, Load::Ready(receipt) if receipt.receipt.state == "cancelled")
    );
    assert!(runtime
        .accessibility_json()
        .to_string()
        .contains("Job cancelled"));
    assert_eq!(runtime.state.scoped_logs.rows.len(), 1);

    runtime.update(|state, _| {
        let Load::Ready(detail) = &state.backend.detail else {
            panic!("selected Actor seed detail");
        };
        let mut cancelled = detail.clone();
        cancelled.job.state = "cancelled".into();
        cancelled.job.can_cancel = false;
        cancelled.job.can_resume = false;
        cancelled.job.action_reason_code = "actor_index_settling".into();
        observe_job_detail(state, cancelled);
    });
    clock += 1.0 / 60.0;
    runtime.frame(clock);
    assert!(runtime.find("job-delete-preview").is_none());
    assert!(runtime
        .accessibility_json()
        .to_string()
        .contains("Delete will be available after indexing committed actors."));

    runtime.update(|state, _| {
        let Load::Ready(detail) = &state.backend.detail else {
            panic!("cancelled Actor seed detail");
        };
        let mut settled = detail.clone();
        settled.job.can_delete = true;
        settled.job.action_reason_code = "supported".into();
        observe_job_detail(state, settled);
    });
    clock += 1.0 / 60.0;
    runtime.frame(clock);
    assert_job_toolbar_action(&runtime, "job-delete-preview");
    assert_eq!(runtime.state.scoped_logs.rows.len(), 1);
}

#[test]
fn permanent_delete_confirmation_is_fenced_by_permission_and_private_terminal_availability() {
    let mut state = job_fixture("completed");
    let Load::Ready(detail) = &mut state.backend.detail else {
        panic!("job detail")
    };
    detail.job.private_details_available = false;
    state.preview_job_action(JobAction::Delete);
    assert!(state.job_actions.confirmation.is_none());
    let Load::Ready(detail) = &mut state.backend.detail else {
        panic!("job detail")
    };
    detail.job.private_details_available = true;
    state.preview_job_action(JobAction::Delete);
    assert!(state.job_actions.confirmation.is_some());

    state
        .connection
        .capabilities
        .as_mut()
        .expect("fixture capabilities")
        .permissions
        .retain(|permission| *permission != Permission::DeleteJob);
    state.confirm_job_action();
    assert!(state.job_actions.confirmation.is_none());
    assert!(state.intents.is_empty());
    assert!(state.backend.selected_job.is_some());
    assert_eq!(state.scoped_logs.rows.len(), 1);
}

fn click(runtime: &mut Runtime<State>, key: &str, clock: &mut f64) {
    runtime.update(|_, tx| tx.scroll_into_view(key));
    *clock += 1.0 / 60.0;
    runtime.frame(*clock);
    let (x, y) = runtime
        .find(key)
        .unwrap_or_else(|| panic!("{key} presented"));
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    *clock += 1.0 / 60.0;
    runtime.frame(*clock);
}

#[test]
fn failed_retryable_job_exposes_confirmed_native_retry_flow() {
    let mut state = fixture();
    if let Load::Ready(detail) = &mut state.backend.detail {
        detail.job.state = "failed".into();
        detail.job.phase = "Failed".into();
        detail.job.can_cancel = false;
        detail.job.can_retry = true;
        detail.job.can_delete = true;
    }
    let mut runtime = Runtime::new(
        state,
        app::view,
        (1180.0, 780.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    let mut clock = 0.0;
    runtime.frame(clock);
    assert!(
        runtime.find("job-cancel-preview").is_none(),
        "failed jobs do not offer cancellation"
    );
    assert!(
        runtime.find("job-retry-preview").is_some(),
        "failed retryable job exposes native retry button"
    );

    assert_job_toolbar_action(&runtime, "job-retry-preview");
    assert_job_toolbar_action(&runtime, "job-delete-preview");

    click(&mut runtime, "job-retry-preview", &mut clock);
    assert!(runtime.state.job_actions.confirmation.is_some());
    assert!(!runtime
        .state
        .intents
        .iter()
        .any(|intent| matches!(intent, Intent::PostJobAction { .. })));
    assert!(runtime.find("job-action-confirmation").is_some());
    assert!(runtime.find("job-action-confirm").is_some());

    assert!(runtime.find("job-retry-preview").is_some());
    click(&mut runtime, "job-action-confirm", &mut clock);
    assert!(matches!(runtime.state.job_actions.response, Load::Ready(_)));
    assert!(runtime.find("job-action-receipt").is_some());
    assert!(runtime.state.intents.iter().any(|intent| matches!(
        intent,
        Intent::PostJobAction {
            action: JobAction::Retry
        }
    )));
}

#[test]
fn actor_seed_retry_replaces_the_button_and_keeps_one_row_through_preparation() {
    const RETRY: &str = "job-retry-preview";
    const ROW: &str = "job-action-confirmation";
    const CONFIRM: &str = "job-action-confirm";
    const CANCEL: &str = "job-action-cancel";
    let element = |runtime: &Runtime<State>, key: &str| {
        runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key) && !element.exiting)
            .unwrap_or_else(|| panic!("expected {key}"))
    };
    for (size, operation) in [
        ((1180.0, 780.0), "actor_seed"),
        ((640.0, 480.0), "seed_actors"),
    ] {
        let mut state = fixture();
        let Load::Ready(detail) = &mut state.backend.detail else {
            panic!("fixture job detail");
        };
        detail.job.operation = operation.into();
        detail.job.title = "Actor seed".into();
        detail.job.state = "failed".into();
        detail.job.can_cancel = false;
        detail.job.can_retry = true;
        state.fixture_effect = None;
        let mut runtime = Runtime::new(
            state,
            app::view,
            size,
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.reduced_motion = true;
        let mut clock = 0.0;
        runtime.frame(clock);

        click(&mut runtime, RETRY, &mut clock);
        assert!(runtime.find(ROW).is_some());
        assert!(runtime.find(RETRY).is_none());
        let confirm = element(&runtime, CONFIRM);
        let cancel = element(&runtime, CANCEL);
        let copy = element(&runtime, "actor-seed-retry-copy");
        assert_eq!(confirm.role, "button");
        assert_eq!(confirm.label.as_deref(), Some("Confirm retry"));
        assert_eq!(cancel.role, "button");
        assert_eq!(cancel.label.as_deref(), Some("Cancel retry"));
        assert!(confirm.text.is_none() && cancel.text.is_none());
        assert_eq!((confirm.target[2], confirm.target[3]), (44.0, 44.0));
        assert_eq!((cancel.target[2], cancel.target[3]), (44.0, 44.0));
        assert!(confirm.focused);
        assert!(copy.target[0] + copy.target[2] <= confirm.target[0]);
        assert!(confirm.target[0] < cancel.target[0]);
        assert_eq!(confirm.target[1], cancel.target[1]);
        assert!(cancel.target[0] + cancel.target[2] <= size.0);

        click(&mut runtime, CANCEL, &mut clock);
        assert!(runtime.find(ROW).is_none());
        assert!(element(&runtime, RETRY).focused);

        click(&mut runtime, RETRY, &mut clock);
        runtime.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        clock += 1.0 / 60.0;
        runtime.frame(clock);
        assert!(runtime.find(ROW).is_none());
        assert!(element(&runtime, RETRY).focused);
        assert!(runtime.state.intents.is_empty());

        click(&mut runtime, RETRY, &mut clock);
        click(&mut runtime, CONFIRM, &mut clock);
        assert!(matches!(runtime.state.job_actions.response, Load::Loading));
        assert!(runtime.find(ROW).is_some());
        assert!(runtime.find(RETRY).is_none());
        assert!(!element(&runtime, CONFIRM).focusable);
        assert!(!element(&runtime, CANCEL).focusable);
        assert_eq!(
            runtime.state.intents,
            [Intent::PrepareJobAction {
                action: JobAction::Retry
            }]
        );

        runtime.update(|state, _| {
            state.fixture_effect = Some(reply);
            reply(
                state,
                &Intent::PrepareJobAction {
                    action: JobAction::Retry,
                },
            );
        });
        clock += 1.0 / 60.0;
        runtime.frame(clock);
        assert!(runtime.find(ROW).is_none());
        assert!(runtime.find("job-action-receipt").is_some());
        assert!(runtime.state.intents.iter().any(|intent| matches!(
            intent,
            Intent::PostJobAction {
                action: JobAction::Retry
            }
        )));
    }
}

#[test]
fn uncertain_job_action_replays_the_exact_request_identity() {
    fn lose_response(state: &mut State, intent: &Intent) {
        if matches!(intent, Intent::PostJobAction { .. }) {
            state.complete_job_action(
                state.job_actions.revision(),
                Err("Synthetic response lost".into()),
            );
        } else {
            reply(state, intent);
        }
    }
    for (job_state, action, control) in [
        ("queued", JobAction::Cancel, "job-cancel-preview"),
        ("completed", JobAction::Delete, "job-delete-preview"),
    ] {
        let mut state = job_fixture(job_state);
        state.fixture_effect = Some(lose_response);
        let mut runtime = Runtime::new(
            state,
            app::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.reduced_motion = true;
        let mut clock = 0.0;
        runtime.frame(clock);
        click(&mut runtime, control, &mut clock);
        click(&mut runtime, "job-action-confirm", &mut clock);
        assert!(matches!(
            runtime.state.job_actions.response,
            Load::Failed(_)
        ));
        assert!(runtime.state.backend.selected_job.is_some());
        assert_eq!(runtime.state.scoped_logs.rows.len(), 1);
        assert!(runtime.find(control).is_none());
        assert_job_toolbar_action(&runtime, "job-action-retry-exact");
        let request = runtime
            .state
            .job_actions
            .attempt
            .as_ref()
            .expect("retained action")
            .1
            .clone();
        runtime.update(|state, _| state.fixture_effect = Some(reply));
        click(&mut runtime, "job-action-retry-exact", &mut clock);
        let (_, replay) = runtime
            .state
            .job_actions
            .attempt
            .as_ref()
            .expect("same action");
        assert_eq!(replay.id, request.id);
        assert_eq!(replay.request_id, request.request_id);
        assert!(matches!(runtime.state.job_actions.response, Load::Ready(_)));
        assert!(runtime.find("job-action-retry-exact").is_none());
        assert_eq!(
            runtime
                .state
                .intents
                .iter()
                .filter(|intent| { matches!(intent, Intent::PrepareJobAction { .. }) })
                .count(),
            1,
        );
        assert_eq!(
            runtime
                .state
                .intents
                .iter()
                .filter(|intent| {
                    matches!(intent, Intent::PostJobAction { action: posted } if *posted == action)
                })
                .count(),
            2,
        );
        assert_eq!(
            runtime.state.backend.selected_job.is_none(),
            action == JobAction::Delete
        );
    }
}

#[test]
fn closing_ephemeral_requests_never_invokes_a_job_action() {
    let mut state = fixture();
    state.cancel_requests();
    assert!(state.intents.is_empty());
    assert!(matches!(&state.backend.detail,Load::Ready(detail) if detail.job.state == "queued"));
}

#[test]
fn server_advertised_availability_and_stop_pauses_drive_controls_without_operation_sniffing() {
    let mut state = job_fixture("running");
    if let Load::Ready(detail) = &mut state.backend.detail {
        detail.job.operation = "custom_checkpoint_op".into();
        detail.job.stop_pauses = true;
        detail.job.can_stop = true;
    }
    assert!(state.job_action_disabled_reason(JobAction::Stop).is_none());
    state.preview_job_action(JobAction::Stop);
    let confirmation = state
        .job_actions
        .confirmation
        .as_ref()
        .expect("stop confirmation");
    assert_eq!(confirmation.action, JobAction::Stop);
    state.confirm_job_action();
    assert!(matches!(
        &state.job_actions.response,
        Load::Ready(response) if response.receipt.state == "paused"
    ));
}

#[test]
fn confirmation_card_heading_uses_canonical_job_display_name() {
    for (operation, title, job_state, preview_key, expected_name, expected_heading) in [
        (
            "actor_seed",
            "Actor seed",
            "running",
            "job-stop-preview",
            "Seed Actor Catalog",
            "Stop Seed Actor Catalog?",
        ),
        (
            "actor_seed",
            "Actor seed",
            "failed",
            "job-retry-preview",
            "Seed Actor Catalog",
            "Confirm retry for Seed Actor Catalog",
        ),
        (
            "actor_reindex",
            "",
            "running",
            "job-stop-preview",
            "Rebuild Actor Search Index",
            "Stop Rebuild Actor Search Index?",
        ),
        (
            "actor_reindex",
            "",
            "failed",
            "job-retry-preview",
            "Rebuild Actor Search Index",
            "Confirm retry for Rebuild Actor Search Index",
        ),
    ] {
        let mut state = job_fixture(job_state);
        if let Load::Ready(detail) = &mut state.backend.detail {
            detail.job.operation = operation.into();
            detail.job.title = title.into();
            detail.job.stop_pauses = operation == "actor_seed" && job_state == "running";
            detail.job.can_retry = job_state == "failed";
        }
        let mut runtime = Runtime::new(
            state,
            app::view,
            (1180.0, 780.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.reduced_motion = true;
        let mut clock = 0.0;
        runtime.frame(clock);
        click(&mut runtime, preview_key, &mut clock);

        let confirmation = runtime
            .state
            .job_actions
            .confirmation
            .as_ref()
            .expect("confirmation preview");
        assert_eq!(confirmation.title, expected_name);
        let card = runtime
            .elements()
            .into_iter()
            .find(|element| {
                element.key.as_deref() == Some("job-action-confirmation") && !element.exiting
            })
            .expect("confirmation card");
        assert!(
            runtime.elements().iter().any(|element| {
                !element.exiting
                    && element.path.starts_with(&card.path)
                    && element.text.as_deref() == Some(expected_heading)
            }),
            "confirmation card should display heading `{expected_heading}` for ({operation}, {title:?})"
        );
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains(expected_heading));
    }
}
