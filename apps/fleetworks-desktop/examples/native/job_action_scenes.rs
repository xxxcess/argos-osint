use fleetworks_contracts::context::Permission;
use fleetworks_desktop::app::Intent;
use fleetworks_desktop::app::Load;
use fleetworks_desktop::job_actions::JobAction;
use fleetworks_desktop::job_actions::JobActionReceipt;
use fleetworks_desktop::job_actions::JobActionRequest;
use fleetworks_desktop::job_actions::JobActionResponse;
use fleetworks_desktop::logs::LogReply;
use fleetworks_desktop::logs::LogTarget;
use fleetworks_desktop::State;

fn setup(state: &mut State, action: JobAction) {
    super::jobs_ready(state);
    state
        .connection
        .capabilities
        .as_mut()
        .expect("synthetic permissions")
        .permissions
        .extend([
            Permission::CancelJob,
            Permission::ResumeJob,
            Permission::RetryJob,
            Permission::StopJob,
            Permission::DeleteJob,
        ]);
    if let Load::Ready(detail) = &mut state.backend.detail {
        detail.job.operation = "atlas_cycle".into();
        detail.job.title = "Synthetic collection job".into();
        detail.job.state = match action {
            JobAction::Cancel => "queued",
            JobAction::Resume => "paused",
            JobAction::Retry => "failed",
            JobAction::Stop => "running",
            JobAction::Delete => "completed",
        }
        .into();
        detail.job.phase = detail.job.state.clone();
        detail.job.progress_done = None;
        detail.job.progress_total = None;
        detail.job.can_cancel = matches!(action, JobAction::Cancel | JobAction::Resume);
        detail.job.can_resume = action == JobAction::Resume;
        detail.job.can_retry = action == JobAction::Retry;
        detail.job.can_stop = action == JobAction::Stop;
        detail.job.can_delete = action == JobAction::Delete;
        detail.job.action_reason_code = "supported".into();
        detail.job.activity_actions_available = true;
        detail.activity_actions_available = true;
    }
    align_selected_row(state);
    state.backend.logs = Load::Idle;
    if matches!(
        action,
        JobAction::Stop | JobAction::Delete | JobAction::Resume
    ) {
        let message = match action {
            JobAction::Stop => "Collection worker checkpoint recorded",
            JobAction::Resume => "Actor seed checkpoint recorded",
            _ => "Collection finished",
        };
        state.sync_log_binding();
        state.scoped_logs.select_target(LogTarget::Job {
            id: "synthetic-job".into(),
            descendants: false,
        });
        let ticket = state.scoped_logs.refresh().expect("synthetic scoped read");
        let page = serde_json::from_value(serde_json::json!({
            "rows": [{
                "id": "synthetic-job-event",
                "ts": "2026-01-01T00:00:00Z",
                "severity": "info",
                "app": "atlas",
                "event_type": "phase",
                "message": message,
                "job_id": "synthetic-job",
                "task_id": "",
                "attempt_id": "",
                "run_id": "",
            }],
            "counts": {"total": 1, "info": 1, "warn": 0, "error": 0, "debug": 0},
            "apps": ["atlas"],
            "apps_complete": true,
            "next_cursor": null,
            "follow_cursor": null,
            "available": true,
            "private_logs_only": true,
            "shared_private_logs_available": false,
            "reason_code": null,
            "narrowing_hint": null,
            "has_more": false,
        }))
        .expect("synthetic scoped log page");
        state
            .scoped_logs
            .complete(&ticket, Ok(LogReply::Page(page)));
        assert_eq!(state.scoped_logs.rows.len(), 1);
    }
}

fn align_selected_row(state: &mut State) {
    if let (Load::Ready(detail), Load::Ready(jobs)) =
        (&state.backend.detail, &mut state.backend.jobs)
    {
        if let Some(row) = jobs.rows.iter_mut().find(|row| row.id == detail.job.id) {
            *row = detail.job.clone();
        }
        jobs.activity_actions_available = detail.activity_actions_available;
    }
}

pub fn cancel_available(state: &mut State) {
    setup(state, JobAction::Cancel);
}
pub fn cancel_preview(state: &mut State) {
    cancel_available(state);
    state.preview_job_action(JobAction::Cancel);
}
pub fn stop_available(state: &mut State) {
    setup(state, JobAction::Stop);
}
pub fn stop_preview(state: &mut State) {
    stop_available(state);
    state.preview_job_action(JobAction::Stop);
}
pub fn stop_receipt(state: &mut State) {
    stop_preview(state);
    state.confirm_job_action();
}
fn actor_seed_checkpoint(state: &mut State) {
    if let Load::Ready(detail) = &mut state.backend.detail {
        detail.job.operation = "actor_seed".into();
        detail.job.title = "Actor seed".into();
        detail.job.progress_done = Some(12);
        detail.job.progress_total = Some(20);
        detail.job.stop_pauses = detail.job.can_stop;
    }
    if let Some(row) = state.scoped_logs.rows.first_mut() {
        row.message = "Actor seed checkpoint recorded".into();
    }
    align_selected_row(state);
}
pub fn stop_seed_preview(state: &mut State) {
    stop_available(state);
    actor_seed_checkpoint(state);
    state.preview_job_action(JobAction::Stop);
}
pub fn stop_seed_receipt(state: &mut State) {
    stop_seed_preview(state);
    state.confirm_job_action();
}
pub fn resume_preview(state: &mut State) {
    setup(state, JobAction::Resume);
    actor_seed_checkpoint(state);
    state.preview_job_action(JobAction::Resume);
}
pub fn resume_receipt(state: &mut State) {
    resume_preview(state);
    state.confirm_job_action();
}
pub fn cancel_paused_preview(state: &mut State) {
    setup(state, JobAction::Resume);
    actor_seed_checkpoint(state);
    state.preview_job_action(JobAction::Cancel);
}
pub fn delete_available(state: &mut State) {
    setup(state, JobAction::Delete);
}
pub fn delete_preview(state: &mut State) {
    delete_available(state);
    state.preview_job_action(JobAction::Delete);
}
pub fn delete_cancelled_preview(state: &mut State) {
    delete_available(state);
    if let Load::Ready(detail) = &mut state.backend.detail {
        detail.job.state = "cancelled".into();
        detail.job.phase = "Cancelled".into();
    }
    if let Some(row) = state.scoped_logs.rows.first_mut() {
        row.message = "Collection worker stopped".into();
    }
    align_selected_row(state);
    state.preview_job_action(JobAction::Delete);
}
pub fn delete_receipt(state: &mut State) {
    delete_preview(state);
    state.confirm_job_action();
}
pub fn retry_preview(state: &mut State) {
    setup(state, JobAction::Retry);
    if let Load::Ready(detail) = &mut state.backend.detail {
        detail.job.operation = "actor_seed".into();
        detail.job.title = "Actor seed".into();
        detail.job.progress_done = Some(12);
        detail.job.progress_total = Some(20);
    }
    align_selected_row(state);
    state.preview_job_action(JobAction::Retry);
}
pub fn cancel_receipt(state: &mut State) {
    cancel_preview(state);
    state.confirm_job_action();
}
pub fn retry_receipt(state: &mut State) {
    retry_preview(state);
    state.confirm_job_action();
}

pub fn reply(state: &mut State, intent: &Intent) -> bool {
    match intent {
        Intent::PrepareJobAction { .. } => {
            let confirmation = state
                .job_actions
                .confirmation
                .clone()
                .expect("same-handler confirmation");
            let request = JobActionRequest {
                id: confirmation.job_id.clone(),
                request_id: "synthetic-job-action".into(),
            };
            state.complete_job_action_preparation(
                state.job_actions.revision(),
                Ok((confirmation, request)),
            );
        }
        Intent::PostJobAction { action } => {
            let id = state
                .job_actions
                .attempt
                .as_ref()
                .expect("original action")
                .1
                .id
                .clone();
            let requeues = matches!(action, JobAction::Retry | JobAction::Resume);
            let pauses =
                matches!(&state.backend.detail, Load::Ready(detail) if detail.job.stop_pauses);
            state.complete_job_action(
                state.job_actions.revision(),
                Ok(JobActionResponse {
                    done: !requeues,
                    requeued: u64::from(requeues),
                    receipt: JobActionReceipt {
                        action_id: "synthetic-action-receipt".into(),
                        job_id: id,
                        action: *action,
                        state: match action {
                            JobAction::Cancel => "cancelled",
                            JobAction::Retry | JobAction::Resume => "queued",
                            JobAction::Stop if pauses => "paused",
                            JobAction::Stop => "cancelled",
                            JobAction::Delete => "deleted",
                        }
                        .into(),
                        affected_tasks: u64::from(*action != JobAction::Delete),
                    },
                }),
            );
            match action {
                JobAction::Stop | JobAction::Resume => assert_eq!(state.scoped_logs.rows.len(), 1),
                JobAction::Delete => assert!(state.scoped_logs.rows.is_empty()),
                _ => {}
            }
        }
        Intent::BackendRead {
            kind: fleetworks_desktop::backend::ReadKind::JobDetail,
        } if state.job_actions.attempt.is_some() => {
            if let (Load::Ready(response), Load::Ready(detail)) =
                (&state.job_actions.response, &mut state.backend.detail)
            {
                detail.job.state = response.receipt.state.clone();
                detail.job.phase = detail.job.state.clone();
                let paused = detail.job.state == "paused";
                let resumed =
                    response.receipt.action == JobAction::Resume && detail.job.state == "queued";
                detail.job.can_cancel = paused || resumed;
                detail.job.can_resume = paused;
                detail.job.can_retry = false;
                detail.job.can_stop = false;
                detail.job.stop_pauses = false;
                detail.job.can_delete = false;
                detail.job.activity_actions_available = detail.job.can_cancel;
                detail.activity_actions_available = detail.job.activity_actions_available;
                detail.job.action_reason_code = if detail.job.activity_actions_available {
                    "supported"
                } else {
                    "operation_or_state_not_supported"
                }
                .into();
            }
            align_selected_row(state);
        }
        _ => return false,
    }
    true
}
