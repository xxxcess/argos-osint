//! Bounded private Jobs context for General Assistant questions.

use std::cmp::Reverse;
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
use futures_util::future::join_all;
use tokio::time::timeout_at;
use tokio::time::Instant;

use super::observation_start;
use super::triage;
use crate::activity;
use crate::operational_logs::qa_latest_job_log;
use crate::operational_logs::QaJobLogExcerpt;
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

pub(super) struct ActiveJobLog {
    pub(super) source: ChatSourceReference,
    pub(super) excerpt: QaJobLogExcerpt,
    pub(super) observed_at: DateTime<Utc>,
}

#[derive(Default)]
pub(super) struct Readings {
    pub(super) jobs: Vec<ActiveJob>,
    pub(super) logs: Vec<ActiveJobLog>,
    /// Some after a verified Jobs read, including an empty cohort.
    pub(super) observed_at: Option<DateTime<Utc>>,
    /// True when the current scope included no additional or redacted active jobs.
    pub(super) complete: bool,
}

/// Collect the current private active cohort and one recent excerpt per retained job.
/// The caller holds the shared snapshot probe permit. Optional reads share one deadline.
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
            ..Readings::default()
        })
    };
    let Ok(Some(mut readings)) = timeout_at(deadline, current_jobs).await else {
        return Readings::default();
    };
    let observed_at = Utc::now();
    if observed_at.timestamp_millis() <= boundary {
        return Readings::default();
    }
    let log_reads = readings.jobs.iter().map(|job| async move {
        let read = qa_latest_job_log(state, context, &job.source.id, observed_at);
        let Ok(Ok(Some(excerpt))) = timeout_at(deadline, read).await else {
            return None;
        };
        Some(ActiveJobLog {
            source: job.source.clone(),
            excerpt,
            observed_at,
        })
    });
    readings.logs = join_all(log_reads).await.into_iter().flatten().collect();
    readings
        .logs
        .sort_by_key(|log| Reverse(log.excerpt.recorded_at));
    readings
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
    Some(ActiveJob {
        source,
        label,
        text,
        operation: job.operation,
        state: job.state,
        has_progress,
        observed_at,
    })
}
