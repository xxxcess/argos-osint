//! Bounded private Jobs context for General Assistant questions.

use std::time::Duration;

use argos_osint_core::jobs_view::JobRow;
use argos_osint_core::provider_diag;
use argos_osint_core::storage::jobs_view;
use argos_osint_core::storage::jobs_view::ActiveActivityJob;
use chrono::DateTime;
use chrono::Utc;
use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::chat::ChatSourceReference;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::job_display_name;
use fleetworks_contracts::qa_worker::valid_dialogue_reply;
use tokio::time::timeout_at;
use tokio::time::Instant;

use super::observation_start;
use super::triage;
use crate::activity;
use crate::request_context::ResolvedRequest;
use crate::ApiState;

const MAX_JOBS: usize = 2;
const READ_BUDGET: Duration = Duration::from_millis(750);

pub(super) struct ActiveJob {
    pub(super) source: ChatSourceReference,
    pub(super) label: String,
    pub(super) text: String,
    pub(super) operation: String,
    pub(super) state: String,
    pub(super) has_progress: bool,
    pub(super) observed_at: DateTime<Utc>,
}

impl ActiveJob {
    pub(super) fn overview_text(&self) -> String {
        let label = if self.label.split_whitespace().count() > 10 {
            "Workstation job"
        } else {
            &self.label
        };
        format!("{label} is {}.", self.state)
    }
}

#[derive(Default)]
pub(super) struct Readings {
    pub(super) jobs: Vec<ActiveJob>,
    /// Some after a verified Jobs read, including an empty cohort.
    pub(super) observed_at: Option<DateTime<Utc>>,
    /// True when the current scope included no additional or redacted active jobs.
    pub(super) complete: bool,
}

/// Collect only current lifecycle state and recorded progress for the scoped active cohort.
/// The caller holds the shared snapshot probe permit.
pub(super) async fn collect(
    state: &ApiState,
    context: &ResolvedRequest,
    boundary: i64,
    deadline: Instant,
) -> Readings {
    if !context.permits(Permission::ReadWorkstationActivity) {
        return Readings::default();
    }
    let deadline = deadline.min(Instant::now() + READ_BUDGET);
    let current_jobs = async {
        let scope = activity::scope_for_request(&state.repo, context, None)
            .await
            .ok()?;
        let observed_at = observation_start(boundary).await;
        if observed_at.timestamp_millis() <= boundary {
            return None;
        }
        let (rows, complete) =
            jobs_view::active_activity_jobs(state.repo.db(), context.scope_id(), &scope, MAX_JOBS)
                .await
                .ok()?;
        context.revalidate(&state.repo).await.ok()?;
        let observed_rows = rows.len();
        let jobs: Vec<_> = rows
            .into_iter()
            .filter_map(|row| project_job(row, observed_at))
            .collect();
        let complete = complete && jobs.len() == observed_rows;
        Some(Readings {
            jobs,
            observed_at: Some(observed_at),
            complete,
        })
    };
    timeout_at(deadline, current_jobs)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn project_job(row: ActiveActivityJob, observed_at: DateTime<Utc>) -> Option<ActiveJob> {
    let source = ChatSourceReference::new(ChatSourceKind::Job, row.job_id).ok()?;
    let job = JobRow {
        operation: row.operation,
        state: row.state,
        progress_done: row.progress_done,
        progress_total: row.progress_total,
        ..JobRow::default()
    };
    let mut label = job_display_name(
        &provider_diag::sanitize(&job.operation),
        &provider_diag::sanitize(&row.title),
    );
    if !valid_dialogue_reply(&label) {
        label = "Workstation Job".into();
    }
    let activity = triage::activity_projection(&job, &label);
    let has_progress = activity.has_progress();
    let text = activity.progress_explanation(false);
    let state = activity.status.to_owned();
    Some(ActiveJob {
        source,
        label,
        text,
        operation: job.operation,
        state,
        has_progress,
        observed_at,
    })
}
