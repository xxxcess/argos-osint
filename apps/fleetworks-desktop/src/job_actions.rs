//! Confirmed actions over server-advertised job availability.

use fleetworks_contracts::context::Permission;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::Client;
use fleetworks_contracts::JOB_CANCEL_PATH;
use fleetworks_contracts::JOB_DELETE_PATH;
use fleetworks_contracts::JOB_RESUME_PATH;
use fleetworks_contracts::JOB_RETRY_PATH;
use fleetworks_contracts::JOB_STOP_PATH;
use serde::Deserialize;
use serde::Serialize;

use crate::app::Intent;
use crate::app::Load;
use crate::app::State;
use crate::connection::GatewayEffects;
use crate::connection::RequestTask;
use crate::jobs_query::JobsEvent;
use crate::platform;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobAction {
    Cancel,
    Resume,
    Retry,
    Stop,
    Delete,
}

impl JobAction {
    fn permission(self) -> Permission {
        match self {
            Self::Cancel => Permission::CancelJob,
            Self::Resume => Permission::ResumeJob,
            Self::Retry => Permission::RetryJob,
            Self::Stop => Permission::StopJob,
            Self::Delete => Permission::DeleteJob,
        }
    }
    fn route(self) -> &'static str {
        match self {
            Self::Cancel => JOB_CANCEL_PATH,
            Self::Resume => JOB_RESUME_PATH,
            Self::Retry => JOB_RETRY_PATH,
            Self::Stop => JOB_STOP_PATH,
            Self::Delete => JOB_DELETE_PATH,
        }
    }
}

#[derive(Clone)]
pub struct JobActionConfirmation {
    pub action: JobAction,
    pub job_id: String,
    pub title: String,
    pub context: RegisteredContext,
    pub origin_revision: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct JobActionRequest {
    pub id: String,
    pub request_id: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct JobActionReceipt {
    pub action_id: String,
    pub job_id: String,
    pub action: JobAction,
    pub state: String,
    pub affected_tasks: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct JobActionResponse {
    pub done: bool,
    pub requeued: u64,
    pub receipt: JobActionReceipt,
}

impl JobActionResponse {
    fn matches(&self, confirmation: &JobActionConfirmation) -> bool {
        if self.receipt.job_id != confirmation.job_id
            || self.receipt.action != confirmation.action
            || self.receipt.action_id.is_empty()
        {
            return false;
        }
        match confirmation.action {
            JobAction::Cancel => {
                self.done
                    && self.requeued == 0
                    && self.receipt.state == "cancelled"
                    && self.receipt.affected_tasks == 1
            }
            JobAction::Retry => {
                !self.done
                    && self.requeued == 1
                    && self.receipt.state == "queued"
                    && self.receipt.affected_tasks == 1
            }
            JobAction::Resume => {
                !self.done
                    && self.receipt.state == "queued"
                    && self.requeued > 0
                    && self.requeued == self.receipt.affected_tasks
            }
            JobAction::Stop => {
                self.done
                    && self.requeued == 0
                    && matches!(self.receipt.state.as_str(), "cancelled" | "paused")
            }
            JobAction::Delete => self.done && self.requeued == 0 && self.receipt.state == "deleted",
        }
    }
}

#[derive(Default)]
pub struct JobActions {
    pub confirmation: Option<JobActionConfirmation>,
    pub attempt: Option<(JobActionConfirmation, JobActionRequest)>,
    pub response: Load<JobActionResponse>,
    pub message: Option<String>,
    restore_jobs_focus: bool,
    refreshed_after_receipt: bool,
    pub(crate) revision: u64,
    pub(crate) request: Option<RequestTask>,
}

impl JobActions {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub(crate) fn invalidate_origin(&mut self) {
        self.confirmation = None;
        self.restore_jobs_focus = false;
        self.refreshed_after_receipt = false;
        self.request = None;
        self.revision = self.revision.wrapping_add(1);
        if self.attempt.is_some() && matches!(self.response, Load::Loading) {
            self.response = Load::Failed("Origin changed before the action receipt was received. Refresh the original job; no replacement action was sent.".into());
        }
    }
}

impl State {
    pub fn job_action_disabled_reason(&self, action: JobAction) -> Option<String> {
        if !self.permission(Permission::ReadWorkstationActivity)
            || !self.permission(action.permission())
        {
            return Some("Permission required for this job action".into());
        }
        if self.registration.context.is_none() {
            return Some("Register this workspace first".into());
        }
        if matches!(self.job_actions.response, Load::Loading)
            || self.job_action_needs_reconciliation()
        {
            return Some("Waiting for the previous action receipt".into());
        }
        let Load::Ready(detail) = &self.backend.detail else {
            return Some("Refresh the selected job first".into());
        };
        if self.backend.selected_job.as_deref() != Some(detail.job.id.as_str())
            || !detail.private_details_available
            || !detail.job.private_details_available
            || detail.job.status_only
        {
            return Some("This job is available as status only".into());
        }
        let allowed = detail.activity_actions_available
            && detail.job.activity_actions_available
            && match action {
                JobAction::Cancel => {
                    matches!(detail.job.state.as_str(), "queued" | "paused")
                        && detail.job.can_cancel
                }
                JobAction::Resume => detail.job.state == "paused" && detail.job.can_resume,
                JobAction::Retry => detail.job.can_retry,
                JobAction::Stop => detail.job.state == "running" && detail.job.can_stop,
                JobAction::Delete => {
                    matches!(
                        detail.job.state.as_str(),
                        "completed" | "failed" | "cancelled"
                    ) && detail.job.can_delete
                }
            };
        if !allowed {
            return Some(
                match detail.job.action_reason_code.as_str() {
                    "action_permission_required" => "Permission required for this job action",
                    "shared_or_unowned_work" => {
                        "This action is unavailable for shared work or another workspace"
                    }
                    "actor_index_settling" => {
                        "Delete will be available after indexing committed actors."
                    }
                    _ => "The backend does not offer this action for the current job state",
                }
                .into(),
            );
        }
        None
    }

    pub fn preview_job_action(&mut self, action: JobAction) {
        self.job_actions.message = None;
        if let Some(reason) = self.job_action_disabled_reason(action) {
            self.job_actions.message = Some(reason);
            return;
        }
        let (Some(context), Load::Ready(detail)) =
            (&self.registration.context, &self.backend.detail)
        else {
            return;
        };
        self.job_actions.response = Load::Idle;
        self.job_actions.attempt = None;
        self.job_actions.confirmation = Some(JobActionConfirmation {
            action,
            job_id: detail.job.id.clone(),
            title: detail.job.title.clone(),
            context: context.clone(),
            origin_revision: self.origin_revision,
        });
        self.reveal_control("job-action-confirmation");
    }

    pub fn confirm_job_action(&mut self) {
        let Some(confirmation) = self.job_actions.confirmation.take() else {
            return;
        };
        if !self.job_action_context_current(&confirmation) {
            self.job_actions.message =
                Some("Origin or selected job changed; review the action again".into());
            return;
        }
        if let Some(reason) = self.job_action_disabled_reason(confirmation.action) {
            self.job_actions.message = Some(reason);
            return;
        }
        self.job_actions.confirmation = Some(confirmation.clone());
        self.job_actions.response = Load::Loading;
        self.job_actions.revision = self.job_actions.revision.wrapping_add(1);
        let revision = self.job_actions.revision;
        self.record(Intent::PrepareJobAction {
            action: confirmation.action,
        });
        if self.fixture {
            return;
        }
        if let Some(services) = &self.services {
            self.job_actions.request =
                services.prepare_job_action(confirmation, self.connection.epoch, revision);
        } else {
            self.job_actions.response =
                Load::Failed("Job action preparation service is unavailable".into());
        }
    }

    pub fn complete_job_action_preparation(
        &mut self,
        revision: u64,
        result: Result<(JobActionConfirmation, JobActionRequest), String>,
    ) {
        if self.job_actions.revision != revision {
            return;
        }
        self.job_actions.request = None;
        let (confirmation, request) = match result {
            Ok(prepared) => prepared,
            Err(error) => {
                self.job_actions.response = Load::Failed(error);
                return;
            }
        };
        if !self.job_action_context_current(&confirmation) {
            self.job_actions.response =
                Load::Failed("Origin changed before the action was sent".into());
            return;
        }
        self.job_actions.confirmation = None;
        self.job_actions.attempt = Some((confirmation, request));
        self.send_job_action();
    }

    pub fn retry_exact_job_action(&mut self) {
        self.send_job_action();
    }

    fn job_action_binding_current(&self, confirmation: &JobActionConfirmation) -> bool {
        self.origin_revision == confirmation.origin_revision
            && self.registration.context.as_ref() == Some(&confirmation.context)
    }

    fn job_action_context_current(&self, confirmation: &JobActionConfirmation) -> bool {
        self.job_action_binding_current(confirmation)
            && self.backend.selected_job.as_deref() == Some(confirmation.job_id.as_str())
    }

    fn job_action_needs_reconciliation(&self) -> bool {
        self.job_actions
            .attempt
            .as_ref()
            .is_some_and(|(attempt, _)| {
                self.job_action_context_current(attempt)
                    && match &self.job_actions.response {
                        Load::Failed(_) => true,
                        Load::Ready(response) => {
                            !self.job_actions.refreshed_after_receipt
                                && !matches!(&self.backend.detail, Load::Ready(detail)
                            if detail.job.state == response.receipt.state)
                        }
                        _ => false,
                    }
            })
    }

    pub(crate) fn reconcile_job_action_on_detail(&mut self) {
        if matches!(self.job_actions.response, Load::Ready(_))
            && self
                .job_actions
                .attempt
                .as_ref()
                .is_some_and(|(attempt, _)| self.job_action_context_current(attempt))
        {
            self.job_actions.refreshed_after_receipt = true;
        }
    }

    pub(crate) fn job_delete_completed(&self) -> bool {
        matches!(&self.job_actions.response, Load::Ready(value) if value.receipt.action == JobAction::Delete)
            && self
                .job_actions
                .attempt
                .as_ref()
                .is_some_and(|(confirmation, _)| self.job_action_binding_current(confirmation))
    }

    pub(crate) fn restore_deleted_job_focus(&mut self, tx: &mut rune::Tx) {
        if std::mem::take(&mut self.job_actions.restore_jobs_focus)
            && self.page == crate::app::Page::Jobs
            && self.backend.selected_job.is_none()
        {
            tx.scroll_into_view("job-action-receipt");
            tx.focus("job-action-receipt", tx.focus_visible());
        }
    }

    fn send_job_action(&mut self) {
        if self.job_actions.request.is_some() && matches!(self.job_actions.response, Load::Loading)
        {
            return;
        }
        let Some((confirmation, request)) = self.job_actions.attempt.clone() else {
            return;
        };
        if !self.job_action_context_current(&confirmation)
            || !self.permission(Permission::ReadWorkstationActivity)
            || !self.permission(confirmation.action.permission())
        {
            self.job_actions.message =
                Some("Select the original registered job context to reconcile this action".into());
            return;
        }
        self.job_actions.response = Load::Loading;
        self.job_actions.revision = self.job_actions.revision.wrapping_add(1);
        let revision = self.job_actions.revision;
        self.record(Intent::PostJobAction {
            action: confirmation.action,
        });
        if self.fixture {
            return;
        }
        let (Some(services), Some(client)) = (&self.services, &self.client) else {
            self.job_actions.response =
                Load::Failed("Gateway job action services are unavailable".into());
            return;
        };
        let client = match client.with_registered_context(&confirmation.context) {
            Ok(client) => client,
            Err(error) => {
                self.job_actions.response = Load::Failed(error.to_string());
                return;
            }
        };
        self.job_actions.request = services.job_action(
            client,
            confirmation,
            request,
            self.connection.epoch,
            revision,
        );
    }

    pub fn complete_job_action(
        &mut self,
        revision: u64,
        result: Result<JobActionResponse, String>,
    ) {
        if self.job_actions.revision != revision {
            return;
        }
        self.job_actions.request = None;
        let Some((confirmation, _)) = &self.job_actions.attempt else {
            return;
        };
        self.job_actions.response = match result {
            Ok(response) if response.matches(confirmation) => Load::Ready(response),
            Ok(_) => Load::Failed("Backend returned an unexpected action receipt; refresh the job before any new action".into()),
            Err(error) => Load::Failed(format!("Action outcome unconfirmed: {error}. Recheck this exact action or refresh the job.")),
        };
        self.job_actions.refreshed_after_receipt = false;
        if !matches!(self.job_actions.response, Load::Ready(_))
            || !self.job_action_binding_current(confirmation)
        {
            return;
        }
        let action = confirmation.action;
        let id = confirmation.job_id.clone();
        let selected = self.backend.selected_job.as_deref() == Some(id.as_str());
        match action {
            JobAction::Delete => {
                if selected {
                    self.back_to_jobs();
                    self.job_actions.restore_jobs_focus = true;
                }
                self.maintenance.forget_operation_job(&id);
                self.scoped_jobs.remove_deleted_job(&id);
                if let Load::Ready(jobs) = &mut self.backend.jobs {
                    jobs.rows.retain(|row| row.id != id);
                }
            }
            JobAction::Cancel | JobAction::Resume | JobAction::Stop => {
                if selected {
                    self.backend_read(crate::backend::ReadRequest::JobDetail { id });
                }
                self.refresh_readiness();
            }
            _ if selected => self.select_job(&id),
            _ => return,
        }
        self.request_jobs(JobsEvent::Poll);
    }
}

impl GatewayEffects {
    fn prepare_job_action(
        &self,
        confirmation: JobActionConfirmation,
        epoch: u64,
        revision: u64,
    ) -> Option<RequestTask> {
        let ui = self.ui.get()?.clone();
        let origin_revision = confirmation.origin_revision;
        let task = self.runtime.spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                platform::request_id()
                    .map(|request_id| {
                        let request = JobActionRequest {
                            id: confirmation.job_id.clone(),
                            request_id,
                        };
                        (confirmation, request)
                    })
                    .map_err(|error| error.to_string())
            })
            .await
            .map_err(|_| "Job action identity worker stopped".to_owned())
            .and_then(|result| result);
            ui.update(move |state, _| {
                if state.connection.epoch == epoch && state.origin_revision == origin_revision {
                    state.complete_job_action_preparation(revision, result);
                }
            });
        });
        Some(RequestTask(task.abort_handle()))
    }

    fn job_action(
        &self,
        client: Client,
        confirmation: JobActionConfirmation,
        request: JobActionRequest,
        epoch: u64,
        revision: u64,
    ) -> Option<RequestTask> {
        let ui = self.ui.get()?.clone();
        let task = self.runtime.spawn(async move {
            let result = client
                .post(confirmation.action.route(), &request)
                .await
                .map_err(|error| error.to_string());
            ui.update(move |state, tx| {
                if state.connection.epoch == epoch
                    && state.origin_revision == confirmation.origin_revision
                {
                    state.complete_job_action(revision, result);
                    state.restore_deleted_job_focus(tx);
                }
            });
        });
        Some(RequestTask(task.abort_handle()))
    }
}

#[cfg(test)]
mod tests;
