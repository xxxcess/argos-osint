//! Synthetic responses through the real registered Jobs query handlers.

use chrono::DateTime;
use chrono::Utc;
use fleetworks_contracts::context::ActivityScope;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::operational_logs::LogPage;
use fleetworks_contracts::ClientError;
use fleetworks_desktop::app::Intent;
use fleetworks_desktop::app::Load;
use fleetworks_desktop::backend::ActivityJob;
use fleetworks_desktop::backend::JobDetail;
use fleetworks_desktop::backend::JobStage;
use fleetworks_desktop::backend::ReadKind;
use fleetworks_desktop::jobs_query::JobsDashboardCounts;
use fleetworks_desktop::jobs_query::JobsEvent;
use fleetworks_desktop::jobs_query::JobsPage;
use fleetworks_desktop::jobs_query::JobsStatusFilter;
use fleetworks_desktop::jobs_query::JobsTicket;
use fleetworks_desktop::jobs_query::JobsTime;
use fleetworks_desktop::logs::LogReply;
use fleetworks_desktop::logs::LogTarget;
use fleetworks_desktop::Page;
use fleetworks_desktop::State;
use rune::TextEdit;

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-11-12T12:00:00Z")
        .expect("synthetic clock")
        .with_timezone(&Utc)
}
fn cursor(number: usize) -> String {
    format!("{number:064x}")
}
fn row(id: &str, app: &str, operation: &str, state: &str) -> ActivityJob {
    ActivityJob {
        id: id.into(),
        app: app.into(),
        title: "Synthetic eligible work".into(),
        operation: operation.into(),
        state: state.into(),
        phase: state.into(),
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
        action_reason_code: "not_offered".into(),
    }
}
fn response(
    ticket: &JobsTicket,
    rows: Vec<ActivityJob>,
    number: usize,
    total: Option<u64>,
    next: Option<usize>,
) -> JobsPage {
    let scope = ActivityScope::for_workstation(&ticket.binding.context);
    JobsPage {
        apps: rows
            .iter()
            .map(|row| row.app.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect(),
        activity_actions_available: rows.iter().any(|row| row.activity_actions_available),
        rows,
        activity_scope: scope,
        relation_counts_available: false,
        counts: Some(JobsDashboardCounts {
            active: 7,
            queued: 12,
            retrying: 1,
            failed: 2,
            completed_recent: 31,
        }),
        dashboard_counts_scope: "unfiltered_top_level_workstation_activity".into(),
        matched_total: total,
        observed_at: "2026-11-12T12:00:00Z".into(),
        apps_complete: true,
        has_more: next.is_some(),
        page_cursor: cursor(number),
        next_cursor: next.map(cursor),
    }
}

/// Initial scene data still enters through the production controller/completion.
pub fn install(state: &mut State, rows: Vec<ActivityJob>) {
    state.sync_jobs_binding();
    let ticket = state
        .scoped_jobs
        .handle(JobsEvent::Apply, now())
        .read
        .expect("synthetic registered query");
    let count = rows.len() as u64;
    let page = response(&ticket, rows, 1, Some(count), None);
    state.complete_scoped_jobs(ticket, Ok(page));
}

pub fn workstation_updates(state: &mut State) {
    let at = |seconds| now() + chrono::Duration::seconds(seconds);
    let mut indexing = row(
        "synthetic-status-index",
        "Workstation",
        "index_actor_catalog",
        "running",
    );
    indexing.active_since = at(-42).to_rfc3339();
    indexing.phase = "Background indexing".into();
    indexing.progress_done = Some(1_248);
    indexing.progress_total = Some(2_000);
    let mut seed = row(
        "synthetic-status-seed",
        "Workstation",
        "actor_seed",
        "queued",
    );
    seed.phase = "Waiting for worker".into();
    let mut tool = row("synthetic-status-tool", "tools", "manual_tool", "running");
    tool.active_since = at(-45).to_rfc3339();
    state.fixture_workstation_active_jobs(vec![indexing.clone(), tool.clone()]);
    state.fixture_observe_workstation_activity(at(-30));
    tool.state = "completed".into();
    tool.finished_at = at(-28).to_rfc3339();
    install(state, vec![tool]);
    state.fixture_workstation_active_jobs(vec![indexing, seed]);
    state.fixture_observe_workstation_activity(at(-25));
}

pub fn inbox_activity(state: &mut State) {
    install(
        state,
        vec![
            row(
                "synthetic-inbox-index",
                "Workstation",
                "actor_reindex",
                "queued",
            ),
            row(
                "synthetic-inbox-seed",
                "Workstation",
                "actor_seed",
                "running",
            ),
        ],
    );
}

fn setup(state: &mut State) {
    super::registered(state);
    state.page = Page::Jobs;
    state.sync_jobs_binding();
}

pub fn run_monitor(state: &mut State) {
    setup(state);
    let mut job = row("synthetic-monitor-job", "intel", "intel_brief", "running");
    job.title = "Prepare port advisory brief".into();
    job.phase = "Reviewing claims".into();
    job.active_since = "2026-11-12T11:58:00Z".into();
    install(state, vec![job.clone()]);
    state.backend.selected_job = Some(job.id.clone());
    state.scoped_logs.window_focused = true;
    state.select_activity_tab(fleetworks_desktop::logs::ActivityTab::Logs);
    state.scoped_logs.select_target(LogTarget::Job {
        id: job.id.clone(),
        descendants: false,
    });
    let page: LogPage = serde_json::from_value(serde_json::json!({
        "rows": [{
            "id": "synthetic-monitor-event",
            "ts": "2026-11-12T12:00:00Z",
            "severity": "info",
            "app": "intel",
            "event_type": "stage",
            "message": "Saved 12 claims for evidence review.",
            "job_id": job.id.clone(),
            "task_id": "synthetic-monitor-claims",
            "attempt_id": "synthetic-claims-attempt-2",
            "run_id": "synthetic-monitor-run"
        }],
        "counts": {"total": 1, "info": 1, "warn": 0, "error": 0, "debug": 0},
        "apps": ["intel"],
        "apps_complete": true,
        "available": true,
        "private_logs_only": true,
        "shared_private_logs_available": false,
        "has_more": false
    }))
    .expect("synthetic run monitor summaries");
    let ticket = state
        .scoped_logs
        .refresh()
        .expect("fixture registered scope");
    state
        .scoped_logs
        .complete(&ticket, Ok(LogReply::Page(page)));
    state.backend.detail = Load::Ready(JobDetail {
        job,
        stages: vec![
            JobStage {
                operation: "intel_brief_body".into(),
                state: "completed".into(),
            },
            JobStage {
                operation: "intel_brief_claims".into(),
                state: "running".into(),
            },
        ],
        private_details_available: true,
        activity_actions_available: false,
        maintenance_result: None,
        resources: Default::default(),
    });
}

pub fn grouped_list(state: &mut State) {
    setup(state);
    let rows = [
        (
            "synthetic-tools-job",
            "tools",
            "Run tool check",
            "completed",
        ),
        (
            "synthetic-completed",
            "brain",
            "Index actor catalog",
            "completed",
        ),
        ("synthetic-failed", "jobs", "Actor seed", "failed"),
        ("synthetic-queued", "jobs", "Actor seed", "queued"),
        ("synthetic-paused", "jobs", "Actor seed", "paused"),
        (
            "synthetic-running",
            "brain",
            "Index actor catalog",
            "running",
        ),
    ];
    let jobs = rows
        .into_iter()
        .map(|(id, app, title, status)| {
            let mut job = row(id, app, "", status);
            job.title = title.into();
            job
        })
        .collect();
    install(state, jobs);
}

pub fn filters_ready(state: &mut State) {
    setup(state);
    state.scoped_jobs.draft.status = JobsStatusFilter::Failed;
    state.scoped_jobs.draft.app = TextEdit::new("tools");
    state.scoped_jobs.draft.operation = TextEdit::new("manual_tool");
    state.scoped_jobs.draft.kind = TextEdit::new("task");
    state.scoped_jobs.draft.correlation_id = TextEdit::new("synthetic-correlation");
    state.scoped_jobs.draft.text = TextEdit::new("Synthetic");
    state.scoped_jobs.draft.time = JobsTime::Day;
    state.request_jobs(JobsEvent::Apply);
}
pub fn page_two(state: &mut State) {
    setup(state);
    state.request_jobs(JobsEvent::Apply);
    state.request_jobs(JobsEvent::More);
}
pub fn no_matches(state: &mut State) {
    setup(state);
    state.scoped_jobs.draft.text = TextEdit::new("no-match");
    state.request_jobs(JobsEvent::Apply);
}
pub fn expired(state: &mut State) {
    setup(state);
    state.request_jobs(JobsEvent::Apply);
    state.fixture_effect = None;
    state.request_jobs(JobsEvent::More);
    let ticket = state
        .scoped_jobs
        .active_ticket()
        .expect("synthetic pending continuation")
        .clone();
    state.complete_scoped_jobs(ticket, Err(ClientError::Status(409)));
}
pub fn permission_required(state: &mut State) {
    setup(state);
    state
        .connection
        .capabilities
        .as_mut()
        .expect("synthetic metadata")
        .permissions
        .retain(|permission| *permission != Permission::ReadWorkstationActivity);
    state.sync_jobs_binding();
    state.request_jobs(JobsEvent::Apply);
}
pub fn loading(state: &mut State) {
    setup(state);
    state.fixture_effect = None;
    state.request_jobs(JobsEvent::Apply);
}
pub fn error(state: &mut State) {
    loading(state);
    let ticket = state
        .scoped_jobs
        .active_ticket()
        .expect("synthetic pending read")
        .clone();
    state.complete_scoped_jobs(ticket, Err(ClientError::Transport));
}
pub fn status_only(state: &mut State) {
    setup(state);
    state.fixture_effect = None;
    state.request_jobs(JobsEvent::Apply);
    let ticket = state
        .scoped_jobs
        .active_ticket()
        .expect("synthetic pending read")
        .clone();
    let mut shared = row("synthetic-shared-job", "atlas", "atlas_cycle", "running");
    shared.title.clear();
    shared.phase.clear();
    shared.private_details_available = false;
    shared.status_only = true;
    let page = response(&ticket, vec![shared], 1, Some(1), None);
    state.complete_scoped_jobs(ticket, Ok(page));
}

pub fn reply(state: &mut State, intent: &Intent) -> bool {
    if matches!(
        intent,
        Intent::BackendRead {
            kind: ReadKind::JobDetail
        }
    ) {
        let Some(id) = &state.backend.selected_job else {
            return true;
        };
        let job = match &state.backend.jobs {
            Load::Ready(page) => page.rows.iter().find(|row| &row.id == id).cloned(),
            _ => None,
        };
        state.backend.detail = match job {
            Some(job) => Load::Ready(JobDetail {
                private_details_available: job.private_details_available,
                activity_actions_available: job.activity_actions_available,
                job,
                stages: Vec::new(),
                resources: Default::default(),
                maintenance_result: None,
            }),
            None => Load::Failed("This synthetic job is outside the fixture response.".into()),
        };
        return true;
    }
    if !matches!(
        intent,
        Intent::BackendRead {
            kind: ReadKind::Jobs
        }
    ) {
        return false;
    }
    let Some(ticket) = state.scoped_jobs.active_ticket().cloned() else {
        return true;
    };
    let query = state
        .scoped_jobs
        .applied_query()
        .expect("pinned synthetic filter snapshot")
        .clone();
    let number = match ticket.query.cursor.as_deref() {
        None => 1,
        Some(value) if value == cursor(1) => 1,
        Some(value) if value == cursor(2) => 2,
        Some(_) => {
            state.complete_scoped_jobs(ticket, Err(ClientError::Status(409)));
            return true;
        }
    };
    let empty = query.text.as_deref() == Some("no-match");
    let status = match query.status.unwrap_or_default() {
        JobsStatusFilter::Failed => "failed",
        JobsStatusFilter::Completed => "completed",
        JobsStatusFilter::Stopped => "cancelled",
        JobsStatusFilter::Retrying => "retry_scheduled",
        JobsStatusFilter::Paused => "paused",
        JobsStatusFilter::Active => "running",
        JobsStatusFilter::All => "queued",
    };
    let app = query.app.as_deref().unwrap_or("atlas");
    let operation = query.operation.as_deref().unwrap_or("atlas_cycle");
    let rows = if empty {
        Vec::new()
    } else if number == 1 {
        let parent = row("synthetic-query-job", app, operation, status);
        let mut child = row("synthetic-query-causal-child", app, operation, status);
        child.title = "Synthetic causal child stage".into();
        vec![parent, child]
    } else {
        vec![row("synthetic-query-next-job", app, operation, status)]
    };
    let next = (!empty && number == 1).then_some(2);
    let mut page = response(&ticket, rows, number, Some(if empty { 0 } else { 3 }), next);
    page.apps_complete = empty || number == 2;
    state.complete_scoped_jobs(ticket, Ok(page));
    true
}
