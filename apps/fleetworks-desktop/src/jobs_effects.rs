//! Finite registered Jobs reads and UI completion fences.

use chrono::DateTime;
use chrono::Utc;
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

impl State {
    /// Refresh proof/permission before requests and before accepting a reply.
    /// Logs keeps its own filters, loaded rows, cursor and finite-read owner.
    pub fn sync_jobs_binding(&mut self) -> bool {
        let permitted = self.permission(Permission::ReadWorkstationActivity);
        let binding = if self.connected() && permitted {
            self.registration
                .context
                .clone()
                .map(|context| JobsBinding {
                    context,
                    connection_epoch: self.connection.epoch,
                    origin_revision: self.origin_revision(),
                })
        } else {
            None
        };
        let revision = self.scoped_jobs.revision();
        self.scoped_jobs.bind(binding, permitted);
        self.scoped_jobs.draft.selected_workspace_only = self.backend.selected_workspace_only;
        let changed = revision != self.scoped_jobs.revision();
        if changed {
            self.clear_jobs_selection();
        }
        changed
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
        let keep_ready_jobs = matches!(event, JobsEvent::Poll | JobsEvent::More)
            && !effect.clear_selection
            && matches!(self.backend.jobs, Load::Ready(_));
        if !keep_ready_jobs {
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
        self.scoped_jobs.request = services.scoped_jobs(client.clone(), ticket);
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
        if self.scoped_jobs.complete(&ticket, result) {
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
    fn scoped_jobs(&self, client: Client, ticket: JobsTicket) -> Option<RequestTask> {
        let ui = self.ui.get()?.clone();
        let task = self.runtime.spawn(async move {
            let result = jobs_query::read(&client, &ticket).await;
            ui.update(move |state, _| state.complete_scoped_jobs(ticket, result));
        });
        Some(RequestTask(task.abort_handle()))
    }
}
