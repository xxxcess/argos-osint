//! Finite registered Jobs reads and UI completion fences.

use std::time::Duration;

use chrono::DateTime;
use chrono::Utc;
use fleetworks_contracts::context::ActivityScope;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::Client;
use fleetworks_contracts::ClientError;
use rune::Tx;

use crate::app::Intent;
use crate::app::Load;
use crate::app::State;
use crate::backend::ActivityJobs;
use crate::backend::ReadKind;
use crate::backend::ReadRequest;
use crate::connection::GatewayEffects;
use crate::connection::RequestTask;
use crate::jobs_query;
use crate::jobs_query::JobsBinding;
use crate::jobs_query::JobsEvent;
use crate::jobs_query::JobsLoad;
use crate::jobs_query::JobsPage;
use crate::jobs_query::JobsTicket;
use crate::jobs_query::ACTIVE_PREVIEW_LIMIT;

impl State {
    /// Refresh proof/permission before requests and before accepting a reply.
    /// Logs keeps its own filters, loaded rows, cursor and finite-read owner.
    pub fn sync_jobs_binding(&mut self) -> bool {
        let permitted = self.permission(Permission::ReadWorkstationActivity);
        let context = self.registration.context.as_ref().filter(|_| permitted);
        let connection_epoch = self.connection.epoch;
        let origin_revision = self.origin_revision();
        if context.is_some_and(|context| {
            self.scoped_jobs
                .bound_to(context, connection_epoch, origin_revision)
                && self.workstation_status.active_jobs.bound_to(
                    context,
                    connection_epoch,
                    origin_revision,
                )
        }) {
            self.scoped_jobs.draft.selected_workspace_only = self.backend.selected_workspace_only;
            return false;
        }
        let binding = context.cloned().map(|context| JobsBinding {
            context,
            connection_epoch,
            origin_revision,
        });
        let preview_changed = self.workstation_status.bind(binding.clone(), permitted);
        let revision = self.scoped_jobs.revision();
        self.scoped_jobs.bind(binding, permitted);
        self.scoped_jobs.draft.selected_workspace_only = self.backend.selected_workspace_only;
        let changed = revision != self.scoped_jobs.revision();
        if changed {
            self.clear_jobs_selection();
        }
        changed || preview_changed
    }

    fn clear_jobs_selection(&mut self) {
        self.backend.invalidate_activity();
        self.job_actions.confirmation = None;
        // Pending/uncertain action attempts retain their exact identity. This
        // view change neither cancels a backend job nor replaces an action.
    }

    pub(crate) fn refresh_scoped_jobs(&mut self) {
        self.request_jobs(JobsEvent::Apply);
    }

    pub fn jobs_event(&mut self, event: JobsEvent, _: &mut Tx) {
        self.request_jobs(event);
    }

    /// The list's end sentinel changed visibility. Coming on screen continues once through the
    /// same single-flight path as Load more; a failed tail waits for its explicit Retry, so an
    /// auto-load never loops on an error.
    pub fn jobs_near_end(&mut self, on_screen: bool) {
        if on_screen && self.scoped_jobs.tail_error().is_none() && self.scoped_jobs.can_load_more()
        {
            self.request_jobs(JobsEvent::More);
        }
    }

    pub fn request_jobs(&mut self, event: JobsEvent) {
        self.sync_jobs_binding();
        let now = if self.fixture {
            DateTime::parse_from_rfc3339("2026-11-12T12:00:00Z")
                .expect("fixed synthetic fixture clock")
                .with_timezone(&Utc)
        } else {
            Utc::now()
        };
        let effect = self.scoped_jobs.handle(event, now);
        if effect.clear_selection {
            self.clear_jobs_selection();
        }
        let Some(ticket) = effect.read else {
            self.project_jobs_page();
            return;
        };
        let keep_visible_jobs = matches!(event, JobsEvent::Poll | JobsEvent::More)
            && !effect.clear_selection
            && matches!(self.scoped_jobs.status, JobsLoad::Ready | JobsLoad::Failed);
        if !keep_visible_jobs {
            self.backend.jobs = Load::Loading;
        }
        self.record(Intent::BackendRead {
            kind: ReadKind::Jobs,
        });
        if self.fixture {
            return;
        }
        let (Some(services), Some(client)) = (&self.services, &self.client) else {
            self.complete_scoped_jobs(ticket, Err(ClientError::Transport));
            return;
        };
        self.scoped_jobs.request =
            services.scoped_jobs(client.clone(), ticket, State::complete_scoped_jobs);
    }

    fn workstation_active_jobs_visible(&self) -> bool {
        !self.startup.active()
            && !self.settings_modal_open()
            && self.scoped_logs.window_focused
            && crate::views::shows_workstation_status(self)
            && self.workstation_status.active_jobs.connected()
    }

    pub(crate) fn poll_workstation_active_jobs(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.fixture {
            return false;
        }
        if !self.workstation_active_jobs_visible() {
            return self.workstation_status.suspend();
        }
        if self.workstation_status.active_jobs.busy() {
            return false;
        }
        let wait = self.workstation_status.next_read_at - now;
        if wait > 0.0 {
            tx.wake_after(Duration::from_secs_f64(wait));
            return false;
        }
        self.request_workstation_active_jobs();
        // A missing transport can complete synchronously and still needs a retry wakeup.
        let wait = self.workstation_status.next_read_at - now;
        if wait > 0.0 {
            tx.wake_after(Duration::from_secs_f64(wait));
        }
        true
    }

    pub(crate) fn retry_workstation_active_jobs(&mut self) {
        self.sync_jobs_binding();
        if self.workstation_active_jobs_visible() || self.fixture {
            self.request_workstation_active_jobs();
        }
    }

    fn request_workstation_active_jobs(&mut self) {
        let Some(ticket) = self.workstation_status.active_jobs.begin_active_preview() else {
            return;
        };
        if self.fixture {
            return;
        }
        let task =
            self.services
                .as_ref()
                .zip(self.client.as_ref())
                .and_then(|(services, client)| {
                    services.scoped_jobs(
                        client.clone(),
                        ticket.clone(),
                        State::complete_workstation_active_jobs,
                    )
                });
        if let Some(task) = task {
            self.workstation_status.active_jobs.request = Some(task);
        } else {
            self.complete_workstation_active_jobs(ticket, Err(ClientError::Transport));
        }
    }

    pub(crate) fn complete_workstation_active_jobs(
        &mut self,
        ticket: JobsTicket,
        result: Result<JobsPage, ClientError>,
    ) {
        self.sync_jobs_binding();
        if !self.fixture && !self.workstation_active_jobs_visible() {
            self.workstation_status.suspend();
            return;
        }
        let preview = &mut self.workstation_status;
        let was_busy = preview.active_jobs.busy();
        preview.active_jobs.complete(&ticket, result);
        if was_busy && !preview.active_jobs.busy() {
            preview.schedule_next_read(self.clock);
        }
    }

    /// Populate Active work by delivering a synthetic scoped read through the real fence.
    #[doc(hidden)]
    pub fn fixture_workstation_active_jobs(&mut self, mut rows: Vec<crate::backend::ActivityJob>) {
        if !self.fixture {
            return;
        }
        self.sync_jobs_binding();
        let Some(ticket) = self.workstation_status.active_jobs.begin_active_preview() else {
            return;
        };
        let matched_total = rows.len() as u64;
        let has_more = rows.len() > usize::from(ACTIVE_PREVIEW_LIMIT);
        rows.truncate(usize::from(ACTIVE_PREVIEW_LIMIT));
        let page = JobsPage {
            rows,
            activity_scope: ActivityScope::for_workstation(&ticket.binding.context),
            relation_counts_available: false,
            activity_actions_available: false,
            counts: None,
            dashboard_counts_scope: "unfiltered_top_level_workstation_activity".into(),
            matched_total: Some(matched_total),
            observed_at: "2026-11-12T12:00:00Z".into(),
            apps: Vec::new(),
            apps_complete: false,
            has_more,
            page_cursor: format!("{:064x}", 1),
            next_cursor: has_more.then(|| format!("{:064x}", 2)),
        };
        self.complete_workstation_active_jobs(ticket, Ok(page));
    }

    pub fn complete_scoped_jobs(
        &mut self,
        ticket: JobsTicket,
        result: Result<JobsPage, ClientError>,
    ) {
        self.sync_jobs_binding();
        let active_before: Vec<String> = match &self.backend.jobs {
            Load::Ready(jobs) => jobs
                .rows
                .iter()
                .filter(|job| crate::backend::job_is_active(&job.state))
                .map(|job| job.id.clone())
                .collect(),
            _ => Vec::new(),
        };
        let access_rejected = matches!(result, Err(ClientError::Status(401 | 403)));
        if self.scoped_jobs.complete(&ticket, result) {
            if access_rejected {
                self.clear_jobs_selection();
                self.scoped_logs
                    .select_target(crate::logs::LogTarget::Workstation);
                self.sync_log_visibility();
            }
            self.project_jobs_page();
            let completed_active = match &self.backend.jobs {
                Load::Ready(jobs) => jobs.rows.iter().any(|job| {
                    active_before.iter().any(|id| id == &job.id)
                        && !crate::backend::job_is_active(&job.state)
                }),
                _ => false,
            };
            if completed_active && !self.fixture {
                self.refresh_readiness();
            }
            if let (Some(selected_id), Load::Ready(jobs)) =
                (self.backend.selected_job.clone(), &self.backend.jobs)
            {
                if let Some(updated) = jobs.rows.iter().find(|job| job.id == selected_id).cloned() {
                    // A pause and resume can move in either direction. Refresh the selected
                    // detail before replacing its controls with a list observation.
                    if matches!(&self.backend.detail, Load::Ready(detail)
                        if detail.job.state != updated.state
                            && (detail.job.state == "paused" || updated.state == "paused"))
                    {
                        if !self.fixture && !self.backend.in_flight(ReadKind::JobDetail) {
                            self.backend_read(ReadRequest::JobDetail { id: selected_id });
                        }
                        return;
                    }
                    let transitioned = match &mut self.backend.detail {
                        Load::Ready(detail)
                            if should_reconcile_detail_from_row(&detail.job, &updated) =>
                        {
                            if detail.job.state != updated.state
                                || detail.job.phase != updated.phase
                            {
                                detail.resources = Load::Idle;
                            }
                            detail.job = updated;
                            true
                        }
                        _ => false,
                    };
                    if transitioned {
                        if !self.fixture && !self.backend.in_flight(ReadKind::JobDetail) {
                            self.backend_read(ReadRequest::JobDetail { id: selected_id });
                        }
                        self.sync_operational_logs_with_selected_job(true);
                    }
                }
            }
        }
    }

    /// The existing bounded detail/action consumers see only this validated
    /// head-plus-tail projection. This is never a fallback legacy list request.
    fn project_jobs_page(&mut self) {
        self.backend.jobs = match (&self.scoped_jobs.page, self.scoped_jobs.status) {
            (Some(page), JobsLoad::Ready) => Load::Ready(ActivityJobs {
                rows: self.scoped_jobs.rows(),
                activity_scope: page.activity_scope.clone(),
                relation_counts_available: page.relation_counts_available,
                activity_actions_available: page.activity_actions_available,
            }),
            (_, JobsLoad::Loading) => Load::Loading,
            (_, JobsLoad::Failed | JobsLoad::RestartRequired) => Load::Failed(
                self.scoped_jobs
                    .message
                    .clone()
                    .unwrap_or_else(|| "Jobs could not be loaded.".into()),
            ),
            _ => Load::Idle,
        };
    }
}

fn job_state_rank(state: &str) -> u8 {
    match state {
        "queued" => 1,
        "retry_scheduled" => 2,
        "running" => 3,
        "completed" | "failed" | "cancelled" | "stopped" => 4,
        _ => 0,
    }
}

fn should_reconcile_detail_from_row(
    current: &crate::backend::ActivityJob,
    candidate: &crate::backend::ActivityJob,
) -> bool {
    if current.id != candidate.id {
        return false;
    }
    if current.private_details_available && candidate.status_only {
        return false;
    }
    let current_rank = job_state_rank(&current.state);
    let candidate_rank = job_state_rank(&candidate.state);
    if current_rank == 4 && candidate_rank < 4 {
        return false;
    }
    if candidate_rank > current_rank {
        return true;
    }
    if candidate_rank < current_rank && candidate_rank != 0 {
        return false;
    }
    match (current.progress_done, candidate.progress_done) {
        (Some(cur), Some(cand)) if cand < cur => return false,
        (Some(_), None) => return false,
        _ => {}
    }
    current.state != candidate.state
        || current.phase != candidate.phase
        || current.progress_done != candidate.progress_done
        || current.progress_total != candidate.progress_total
        || current.error_summary != candidate.error_summary
        || current.can_cancel != candidate.can_cancel
        || current.can_stop != candidate.can_stop
        || current.stop_pauses != candidate.stop_pauses
        || current.can_resume != candidate.can_resume
        || current.can_delete != candidate.can_delete
}

impl GatewayEffects {
    fn scoped_jobs(
        &self,
        client: Client,
        ticket: JobsTicket,
        complete: fn(&mut State, JobsTicket, Result<JobsPage, ClientError>),
    ) -> Option<RequestTask> {
        let ui = self.ui.get()?.clone();
        let task = self.runtime.spawn(async move {
            let result = jobs_query::read(&client, &ticket).await;
            ui.update(move |state, _| complete(state, ticket, result));
        });
        Some(RequestTask(task.abort_handle()))
    }
}
