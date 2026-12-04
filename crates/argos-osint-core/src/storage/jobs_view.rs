//! Jobs dashboard read model and Retry on SurrealDB (`crate::jobs_view`
//! parity). Returns the same `JobRow` / `JobDetail` types as the legacy store.
//!
//! Dashboard metadata (app, title, provider, model, tool, refs, error text,
//! durable timing, attempt caps) lives on `job` / `task` / `attempt` and is
//! written with [`set_job_meta`]; unknown timing stays `None`
//! ("Unavailable"), never zero-filled. The execution window starts at
//! creation or the latest checkpoint action. Paused jobs and pending
//! individual deletions remain visible for recovery.

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use fleetworks_contracts::context::ActivityScope;
use serde::Serialize;
use surrealdb::engine::any::Any;
use surrealdb::types::SurrealValue;
use surrealdb::Surreal;

use super::jobs::{bump, rid, run, take, ts, EXECUTION_WINDOW_HOURS};
use super::tx::{run_tx, RetryPolicy, TxError};
use crate::jobs_view::JobStatusFilter;
use crate::jobs_view::{task_label, AttemptRow, JobCounts, JobDetail, JobFilter, JobRow, TaskRow};

/// Visible jobs (alias-free; `$cutoff` bound by the caller).
pub(crate) const ELIGIBLE: &str =
    "(((state = 'paused' OR (checkpoint_activity_at ?? created_at) >= <datetime>$cutoff) \
    AND !record::exists(type::record('job_retirement', record::id(id)))) \
    OR type::record('job_retirement', record::id(id)).reason = 'operator_delete_pending')";

// Keep the running stack reachable even when active work/history fills the page.
const RANK: &str = "IF kind = 'service' AND state = 'running' AND operation IN ['api_server', 'web_server'] { -1 } \
    ELSE IF state IN ['running', 'queued', 'retry_scheduled'] AND kind != 'service' { 0 } \
    ELSE IF kind = 'service' { 2 } ELSE { 1 }";

pub(crate) const ROW_FIELDS: &str = "record::id(id) AS key,
    IF parent != NONE { record::id(parent) } ELSE { '' } AS parent_id,
    kind, operation, state, phase, cancel_requested, cancellable AS cancellable_flag,
    app, title, provider, model, tool, run_ref, resource_ref, result_ref, error_category,
    error_summary, correlation_id, stage_coverage_json, active_ms, queue_ms, retry_wait_ms,
    attempts_used, attempt_cap, worker_owner, progress_done, progress_total,
    upstream_job ?? '' AS upstream_job,
    IF heartbeat_at != NONE { <string>heartbeat_at } ELSE { '' } AS heartbeat_at,
    IF active_since != NONE { <string>active_since } ELSE { '' } AS active_since,
    <string>created_at AS created_at,
    IF finished_at != NONE { <string>finished_at } ELSE { '' } AS finished_at, updated_at";

// Single-job/detail reads retain their full correlated projection. The list
// loads the same metrics in grouped queries scoped to its selected IDs.
// Event totals cover the job and its immediate children. The child walk is a
// direct subquery of this job: nesting it under `argos_event` rebinds
// `$parent` to the event row and drops the children's events.
const ROW_RELATIONS: &str = "<int>(math::sum((SELECT VALUE \
      count((SELECT VALUE id FROM job_event WHERE job_id = record::id($parent.id))) \
      + count((SELECT VALUE id FROM argos_event WHERE job_id = record::id($parent.id))) \
      FROM job WHERE id = $parent.id OR parent = $parent.id)) ?? 0) AS events,
    count((SELECT VALUE id FROM job WHERE parent = $parent.id)) AS children,
    count((SELECT VALUE id FROM task WHERE job = $parent.id)) AS tasks,
    count((SELECT VALUE id FROM attempt WHERE task.job = $parent.id)) AS attempt_rows,
    (SELECT VALUE <string>started_at FROM attempt
       WHERE task.job = $parent.id AND finished_at = NONE ORDER BY started_at LIMIT 1)[0]
      ?? '' AS open_attempt_started,
    (SELECT VALUE <string>started_at FROM task
       WHERE job = $parent.id AND started_at != NONE ORDER BY started_at LIMIT 1)[0]
      ?? '' AS started_at";

fn row_select() -> String {
    format!("SELECT {ROW_FIELDS}, {RANK} AS rank, {ROW_RELATIONS} FROM job")
}

#[derive(SurrealValue)]
pub(crate) struct Raw {
    pub(crate) key: String,
    parent_id: String,
    kind: String,
    operation: String,
    state: String,
    phase: String,
    cancel_requested: bool,
    cancellable_flag: bool,
    app: String,
    title: String,
    provider: String,
    model: String,
    tool: String,
    run_ref: String,
    resource_ref: String,
    result_ref: String,
    error_category: String,
    error_summary: String,
    correlation_id: String,
    stage_coverage_json: String,
    active_ms: Option<i64>,
    queue_ms: Option<i64>,
    retry_wait_ms: Option<i64>,
    attempts_used: i64,
    attempt_cap: i64,
    worker_owner: String,
    progress_done: Option<i64>,
    progress_total: Option<i64>,
    upstream_job: String,
    heartbeat_at: String,
    active_since: String,
    events: i64,
    created_at: String,
    finished_at: String,
    children: i64,
    tasks: i64,
    attempt_rows: i64,
    open_attempt_started: String,
    started_at: String,
}

fn row(r: Raw) -> JobRow {
    JobRow {
        priority_class: fleetworks_contracts::PriorityClass::for_operation(&r.operation),
        upstream_job: r.upstream_job,
        cancellable: r.kind != "service" && (r.cancellable_flag || r.tasks > 0),
        app: r.app,
        title: r.title,
        provider: r.provider,
        model: r.model,
        tool: r.tool,
        run_ref: r.run_ref,
        resource_ref: r.resource_ref,
        result_ref: r.result_ref,
        error_category: r.error_category,
        error_summary: r.error_summary,
        correlation_id: r.correlation_id,
        stage_coverage_json: r.stage_coverage_json,
        active_ms: r.active_ms,
        queue_ms: r.queue_ms,
        retry_wait_ms: r.retry_wait_ms,
        attempts_used: r.attempts_used,
        attempt_cap: r.attempt_cap,
        worker_owner: r.worker_owner,
        progress_done: r.progress_done,
        progress_total: r.progress_total,
        heartbeat_at: r.heartbeat_at,
        active_since: r.active_since,
        events: r.events,
        id: r.key,
        parent_id: r.parent_id,
        kind: r.kind,
        operation: r.operation,
        state: r.state,
        phase: r.phase,
        queued_at: r.created_at.clone(),
        created_at: r.created_at,
        started_at: r.started_at,
        finished_at: r.finished_at,
        children: r.children,
        attempt_rows: r.attempt_rows,
        open_attempt_started: r.open_attempt_started,
        cancel_requested: r.cancel_requested,
    }
}

pub(crate) fn cutoff(now: DateTime<Utc>) -> String {
    ts(now - Duration::hours(EXECUTION_WINDOW_HOURS))
}

fn retryable_ops() -> Vec<String> {
    crate::tasks::INDEX_OPERATIONS
        .iter()
        .chain(crate::tasks::SUMMARY_OPERATIONS.iter())
        .map(|s| s.to_string())
        .collect()
}

/// `list_jobs`: top-level visible jobs, active first, then most recently
/// updated, other services last. Running API/Web services stay first. Select
/// the bounded page before loading correlated event/task/attempt details.
pub async fn list_jobs(db: &Surreal<Any>, filter: &JobFilter, limit: usize) -> Result<Vec<JobRow>> {
    // Finished intel briefs used to stay `running` because the job row was
    // never moved off that initial state. Correct them before the page read.
    let _ = super::jobs::settle_running_intel_briefs(db).await;
    let mut sql = format!("SELECT id, record::id(id) AS key, updated_at, {RANK} AS rank FROM job WHERE parent = NONE AND {ELIGIBLE}");
    let states: Vec<String> = filter
        .status
        .states()
        .iter()
        .map(|s| s.to_string())
        .collect();
    if !states.is_empty() {
        sql.push_str(" AND state IN $states");
    }
    if !filter.app.is_empty() {
        sql.push_str(" AND app = $app");
    }
    if !filter.operation.is_empty() {
        sql.push_str(" AND operation = $op");
    }
    let text = filter.text.trim().to_lowercase();
    if !text.is_empty() {
        sql.push_str(
            " AND (string::contains(string::lowercase(operation), $text) \
             OR string::contains(string::lowercase(title), $text) \
             OR string::contains(string::lowercase(error_summary), $text) \
             OR string::contains(string::lowercase(<string>record::id(id)), $text))",
        );
    }
    if !filter.since.is_empty() {
        sql.push_str(" AND created_at >= <datetime>$since");
    }
    sql.push_str(" ORDER BY rank, updated_at DESC, key LIMIT $n");
    let rows_query = format!(
        "SELECT {ROW_FIELDS}, {RANK} AS rank, 0 AS events, 0 AS children,
        0 AS tasks, 0 AS attempt_rows, '' AS open_attempt_started, '' AS started_at FROM job"
    );
    let sql = format!("LET $visible = ({sql}); {rows_query} WHERE id IN $visible.id ORDER BY rank, updated_at DESC, key");
    let mut rows: Vec<Raw> = db
        .query(sql)
        .bind(("cutoff", cutoff(Utc::now())))
        .bind(("states", states))
        .bind(("app", filter.app.clone()))
        .bind(("op", filter.operation.clone()))
        .bind(("text", text))
        .bind(("since", filter.since.clone()))
        .bind(("n", limit.max(1) as i64))
        .await?
        .check()?
        .take(1)?;
    load_page_relations(db, &mut rows).await?;
    Ok(rows.into_iter().map(row).collect())
}

#[derive(SurrealValue)]
struct PageChild {
    job_id: String,
    child_id: String,
}
#[derive(SurrealValue)]
struct PageCount {
    job_id: String,
    n: i64,
}
#[derive(SurrealValue)]
struct PageStart {
    job_id: String,
    at: String,
}

/// Grouped metadata reads prevent one event/task/attempt scan per display row.
/// Event counts preserve the existing root-plus-immediate-children cohort.
async fn load_page_relations(db: &Surreal<Any>, rows: &mut [Raw]) -> Result<()> {
    use std::collections::HashMap;
    if rows.is_empty() {
        return Ok(());
    }
    let positions: HashMap<String, usize> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r.key.clone(), i))
        .collect();
    let jobs: Vec<_> = rows.iter().map(|r| rid("job", &r.key)).collect();
    let mut result = db.query(
        "SELECT record::id(parent) AS job_id, record::id(id) AS child_id FROM job WHERE parent IN $jobs;
         SELECT job_id, count() AS n FROM (SELECT record::id(job) AS job_id FROM task WHERE job IN $jobs) GROUP BY job_id;
         SELECT job_id, <string>time::min(started_at) AS at FROM
           (SELECT record::id(job) AS job_id, started_at FROM task WHERE job IN $jobs AND started_at != NONE) GROUP BY job_id;
         SELECT job_id, count() AS n FROM
           (SELECT record::id(task.job) AS job_id FROM attempt WHERE task IN (SELECT VALUE id FROM task WHERE job IN $jobs)) GROUP BY job_id;
         SELECT job_id, <string>time::min(started_at) AS at FROM
           (SELECT record::id(task.job) AS job_id, started_at FROM attempt
            WHERE task IN (SELECT VALUE id FROM task WHERE job IN $jobs) AND finished_at = NONE) GROUP BY job_id;"
    ).bind(("jobs", jobs)).await?.check()?;
    let children: Vec<PageChild> = result.take(0)?;
    let tasks: Vec<PageCount> = result.take(1)?;
    let starts: Vec<PageStart> = result.take(2)?;
    let attempts: Vec<PageCount> = result.take(3)?;
    let open: Vec<PageStart> = result.take(4)?;
    let mut parents = HashMap::new();
    for child in children {
        if let Some(&index) = positions.get(&child.job_id) {
            rows[index].children += 1;
        }
        parents.insert(child.child_id, child.job_id);
    }
    for count in tasks {
        if let Some(&i) = positions.get(&count.job_id) {
            rows[i].tasks = count.n;
        }
    }
    for start in starts {
        if let Some(&i) = positions.get(&start.job_id) {
            rows[i].started_at = start.at;
        }
    }
    for count in attempts {
        if let Some(&i) = positions.get(&count.job_id) {
            rows[i].attempt_rows = count.n;
        }
    }
    for start in open {
        if let Some(&i) = positions.get(&start.job_id) {
            rows[i].open_attempt_started = start.at;
        }
    }
    let event_jobs: Vec<_> = positions.keys().chain(parents.keys()).cloned().collect();
    let mut result = db
        .query(
            "SELECT job_id, count() AS n FROM job_event WHERE job_id IN $jobs GROUP BY job_id;
         SELECT job_id, count() AS n FROM argos_event WHERE job_id IN $jobs GROUP BY job_id;",
        )
        .bind(("jobs", event_jobs))
        .await?
        .check()?;
    for counts in [
        result.take::<Vec<PageCount>>(0)?,
        result.take::<Vec<PageCount>>(1)?,
    ] {
        for count in counts {
            let root = parents.get(&count.job_id).unwrap_or(&count.job_id);
            if let Some(&i) = positions.get(root) {
                rows[i].events += count.n;
            }
        }
    }
    Ok(())
}

/// `get_job`: one visible job by id, at any depth.
pub async fn get_job(db: &Surreal<Any>, id: &str) -> Result<Option<JobRow>> {
    let row_query = row_select();
    let rows: Vec<Raw> = db
        .query(format!("{row_query} WHERE id = $j AND {ELIGIBLE}"))
        .bind(("j", rid("job", id)))
        .bind(("cutoff", cutoff(Utc::now())))
        .await?
        .check()?
        .take(0)?;
    Ok(rows.into_iter().next().map(row))
}

#[derive(SurrealValue)]
struct StateCount {
    state: String,
    recent: bool,
}

/// `job_counts`: header counts over visible top-level non-service jobs.
pub async fn job_counts(db: &Surreal<Any>) -> Result<JobCounts> {
    let now = Utc::now();
    let rows: Vec<StateCount> = db
        .query(format!(
            "SELECT state, (finished_at ?? d'1970-01-01T00:00:00Z') >= <datetime>$day AS recent \
             FROM job WHERE parent = NONE AND kind != 'service' AND {ELIGIBLE}"
        ))
        .bind(("cutoff", cutoff(now)))
        .bind(("day", ts(now - Duration::hours(24))))
        .await?
        .check()?
        .take(0)?;
    let mut c = JobCounts::default();
    for r in rows {
        match r.state.as_str() {
            "running" => c.active += 1,
            "queued" => c.queued += 1,
            "retry_scheduled" => c.retrying += 1,
            "failed" | "partial" => c.failed += 1,
            "completed" | "succeeded" if r.recent => c.completed_recent += 1,
            _ => {}
        }
    }
    Ok(c)
}

/// `job_apps`: distinct apps of visible top-level jobs, at most 32.
pub async fn job_apps(db: &Surreal<Any>) -> Result<Vec<String>> {
    let apps: Vec<String> = db
        .query(format!(
            "SELECT VALUE app FROM job WHERE parent = NONE AND app != '' AND {ELIGIBLE}"
        ))
        .bind(("cutoff", cutoff(Utc::now())))
        .await?
        .check()?
        .take(0)?;
    let mut apps: Vec<String> = apps
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    apps.truncate(32);
    Ok(apps)
}

/// A requester-associated row. Membership grants visibility, never control.
///
/// Mixed-origin rows contain lifecycle status only. Child/event/task counts
/// remain unavailable until their owners offer an attribution-aware projection.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct ActivityJobRow {
    #[serde(flatten)]
    pub job: JobRow,
    pub private_details_available: bool,
    pub activity_actions_available: bool,
    pub status_only: bool,
    pub can_cancel: bool,
    pub can_stop: bool,
    pub stop_pauses: bool,
    pub can_resume: bool,
    pub can_retry: bool,
    pub can_delete: bool,
    pub action_reason_code: String,
}

// The inner request lookup is indexed by job/scope/node and bounded to one
// match. A child must have durable causal origin; parent links alone grant no
// visibility. No pre-pagination ID cap can hide an otherwise eligible job.
pub(crate) fn activity_membership() -> &'static str {
    "array::len((SELECT VALUE id FROM job_request WHERE \
      (job_id = record::id($parent.id) OR \
       (job_id = type::record('job_origin', record::id($parent.id)).root_id \
        AND type::record('job_origin', record::id($parent.id)).scope_id = $activity_scope \
        AND type::record('job_origin', record::id($parent.id)).deployment_id = $activity_deployment)) \
      AND scope_id = $activity_scope AND deployment_id = $activity_deployment \
      AND workstation_id = $activity_node \
      LIMIT 1)) > 0"
}

pub(crate) fn activity_private() -> &'static str {
    "type::record('job_origin', record::id(id)).scope_id = $activity_scope \
     AND type::record('job_origin', record::id(id)).deployment_id = $activity_deployment \
     AND type::record('job_origin', record::id(id)).workstation_id = $activity_node \
     AND array::len((SELECT VALUE id FROM job_request \
       WHERE job_id = (type::record('job_origin', record::id($parent.id)).root_id ?? record::id($parent.id)) \
       AND (scope_id != $activity_scope OR deployment_id != $activity_deployment \
         OR workstation_id != $activity_node \
         ) LIMIT 1)) = 0"
}

pub(crate) fn validate_activity_scope(authority_scope: &str, scope: &ActivityScope) -> Result<()> {
    let valid = |value: &str| {
        !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
    };
    anyhow::ensure!(
        valid(authority_scope)
            && valid(&scope.deployment_id)
            && valid(&scope.workstation_id)
            && scope.scope_revision > 0,
        "current activity authority required"
    );
    Ok(())
}

pub(crate) async fn require_activity_schema(db: &Surreal<Any>) -> Result<()> {
    db.query("INFO FOR TABLE job_request; INFO FOR TABLE job_origin;")
        .await?
        .check()?;
    Ok(())
}

pub(crate) const ACTIVITY_RELATIONS_UNAVAILABLE: &str = "0 AS events, 0 AS children, 0 AS tasks, \
    0 AS attempt_rows, '' AS open_attempt_started, '' AS started_at";

#[derive(SurrealValue)]
struct ActivityPrivacy {
    key: String,
    available: bool,
}

pub(crate) fn activity_row(raw: Raw, private: bool) -> ActivityJobRow {
    let mut job = row(raw);
    // Action grants and durable action association are independent of
    // membership. The activity reader cannot assert either one.
    job.cancellable = false;
    if !private {
        job = JobRow {
            id: job.id,
            kind: job.kind,
            app: job.app,
            operation: job.operation,
            state: job.state,
            created_at: job.created_at,
            queued_at: job.queued_at,
            finished_at: job.finished_at,
            // Derived from the operation, which status-only rows already show.
            priority_class: job.priority_class,
            ..JobRow::default()
        };
    }
    ActivityJobRow {
        job,
        private_details_available: private,
        activity_actions_available: false,
        status_only: !private,
        can_cancel: false,
        can_stop: false,
        stop_pauses: false,
        can_resume: false,
        can_retry: false,
        can_delete: false,
        action_reason_code: "durable_action_not_enabled".into(),
    }
}

/// Page eligible workstation jobs after durable requester membership filtering.
/// Native callers can select all local children; browser callers should narrow
/// to their resolved selected child before invoking this storage read.
pub async fn list_activity_jobs(
    db: &Surreal<Any>,
    authority_scope: &str,
    scope: &ActivityScope,
    filter: &JobFilter,
    limit: usize,
) -> Result<Vec<ActivityJobRow>> {
    validate_activity_scope(authority_scope, scope)?;
    require_activity_schema(db).await?;
    let mut sql = format!(
        "SELECT id, record::id(id) AS key, updated_at, {RANK} AS rank FROM job \
        WHERE parent = NONE AND kind != 'service' AND {ELIGIBLE} AND ({})",
        activity_membership()
    );
    let states: Vec<_> = filter
        .status
        .states()
        .iter()
        .map(|value| (*value).to_owned())
        .collect();
    if !states.is_empty() {
        sql.push_str(" AND state IN $states");
    }
    if !filter.app.is_empty() {
        sql.push_str(" AND app = $app");
    }
    if !filter.operation.is_empty() {
        sql.push_str(" AND operation = $op");
    }
    let text = filter.text.trim().to_lowercase();
    if !text.is_empty() {
        // Private title/error text must not become a cross-origin search oracle.
        sql.push_str(&format!(
            " AND (string::contains(string::lowercase(operation), $text) \
            OR string::contains(string::lowercase(<string>record::id(id)), $text) \
            OR (({}) AND (string::contains(string::lowercase(title), $text) \
            OR string::contains(string::lowercase(error_summary), $text))))",
            activity_private()
        ));
    }
    if !filter.since.is_empty() {
        sql.push_str(" AND created_at >= <datetime>$since");
    }
    sql.push_str(" ORDER BY rank, updated_at DESC, key LIMIT $n");
    let query = format!("LET $visible = ({sql}); \
        SELECT {ROW_FIELDS}, {RANK} AS rank, {ACTIVITY_RELATIONS_UNAVAILABLE} FROM job WHERE id IN $visible.id ORDER BY rank, updated_at DESC, key; \
        SELECT record::id(id) AS key, (({}) ?? false) AS available FROM job WHERE id IN $visible.id;", activity_private());
    let mut result = db
        .query(query)
        .bind(("activity_scope", authority_scope.to_owned()))
        .bind(("activity_deployment", scope.deployment_id.clone()))
        .bind(("activity_node", scope.workstation_id.clone()))
        .bind(("cutoff", cutoff(Utc::now())))
        .bind(("states", states))
        .bind(("app", filter.app.clone()))
        .bind(("op", filter.operation.clone()))
        .bind(("text", text))
        .bind(("since", filter.since.clone()))
        .bind(("n", limit.clamp(1, 200) as i64))
        .await?
        .check()?;
    let rows: Vec<Raw> = result.take(1)?;
    let privacy: Vec<ActivityPrivacy> = result.take(2)?;
    let privacy: std::collections::HashMap<_, _> = privacy
        .into_iter()
        .map(|row| (row.key, row.available))
        .collect();
    Ok(rows
        .into_iter()
        .map(|raw| {
            let private = privacy.get(&raw.key).copied().unwrap_or(false);
            activity_row(raw, private)
        })
        .collect())
}

/// Resolve an eligible attributed job before any stage/result/log payload read.
pub async fn get_activity_job(
    db: &Surreal<Any>,
    authority_scope: &str,
    scope: &ActivityScope,
    id: &str,
) -> Result<Option<ActivityJobRow>> {
    validate_activity_scope(authority_scope, scope)?;
    require_activity_schema(db).await?;
    get_activity_job_checked_schema(db, authority_scope, scope, id).await
}

pub(crate) async fn get_activity_job_checked_schema(
    db: &Surreal<Any>,
    authority_scope: &str,
    scope: &ActivityScope,
    id: &str,
) -> Result<Option<ActivityJobRow>> {
    validate_activity_scope(authority_scope, scope)?;
    anyhow::ensure!(
        !id.is_empty() && id.len() <= 512 && !id.chars().any(char::is_control),
        "bounded job ID required"
    );
    let query = format!("LET $visible = (SELECT VALUE id FROM job WHERE id = $job AND kind != 'service' AND {ELIGIBLE} AND ({})); \
        SELECT {ROW_FIELDS}, {RANK} AS rank, {ACTIVITY_RELATIONS_UNAVAILABLE} FROM job WHERE id IN $visible; \
        SELECT record::id(id) AS key, (({}) ?? false) AS available FROM job WHERE id IN $visible;", activity_membership(), activity_private());
    let mut result = db
        .query(query)
        .bind(("job", rid("job", id)))
        .bind(("activity_scope", authority_scope.to_owned()))
        .bind(("activity_deployment", scope.deployment_id.clone()))
        .bind(("activity_node", scope.workstation_id.clone()))
        .bind(("cutoff", cutoff(Utc::now())))
        .await?
        .check()?;
    let rows: Vec<Raw> = result.take(1)?;
    let privacy: Vec<ActivityPrivacy> = result.take(2)?;
    Ok(rows
        .into_iter()
        .next()
        .map(|raw| activity_row(raw, privacy.first().is_some_and(|row| row.available))))
}

#[derive(SurrealValue)]
struct ActivityCount {
    state: String,
    recent: bool,
    n: i64,
}

/// Counts use the same membership predicate before aggregation, not a page of IDs.
pub async fn activity_job_counts(
    db: &Surreal<Any>,
    authority_scope: &str,
    scope: &ActivityScope,
) -> Result<JobCounts> {
    validate_activity_scope(authority_scope, scope)?;
    require_activity_schema(db).await?;
    let query = format!("SELECT state, (finished_at ?? d'1970-01-01T00:00:00Z') >= <datetime>$day AS recent, count() AS n \
        FROM job WHERE parent = NONE AND kind != 'service' AND {ELIGIBLE} AND ({}) GROUP BY state, recent", activity_membership());
    let now = Utc::now();
    let rows: Vec<ActivityCount> = db
        .query(query)
        .bind(("activity_scope", authority_scope.to_owned()))
        .bind(("activity_deployment", scope.deployment_id.clone()))
        .bind(("activity_node", scope.workstation_id.clone()))
        .bind(("cutoff", cutoff(now)))
        .bind(("day", ts(now - Duration::hours(24))))
        .await?
        .check()?
        .take(0)?;
    let mut counts = JobCounts::default();
    for row in rows {
        match row.state.as_str() {
            "running" => counts.active += row.n,
            "queued" => counts.queued += row.n,
            "retry_scheduled" => counts.retrying += row.n,
            "failed" | "partial" => counts.failed += row.n,
            "completed" | "succeeded" if row.recent => counts.completed_recent += row.n,
            _ => {}
        }
    }
    Ok(counts)
}

/// Name data for a private job in the registered workstation's running cohort.
#[derive(SurrealValue)]
#[non_exhaustive]
pub struct RunningActivityJob {
    pub job_id: String,
    pub title: String,
    pub operation: String,
}

/// A private top-level job's bounded name, status and durable progress.
#[derive(SurrealValue)]
#[non_exhaustive]
pub struct ActiveActivityJob {
    pub job_id: String,
    pub title: String,
    pub operation: String,
    pub state: String,
    pub progress_done: Option<i64>,
    pub progress_total: Option<i64>,
}

/// Observe the newest private active jobs from one authorized snapshot.
/// The second result reports whether the full cohort fits without shared rows.
pub async fn active_activity_jobs(
    db: &Surreal<Any>,
    authority_scope: &str,
    scope: &ActivityScope,
    limit: usize,
) -> Result<(Vec<ActiveActivityJob>, bool)> {
    validate_activity_scope(authority_scope, scope)?;
    require_activity_schema(db).await?;
    let limit = limit.clamp(1, 200);
    let states: Vec<_> = JobStatusFilter::Active
        .states()
        .iter()
        .map(|state| (*state).to_owned())
        .collect();
    let matched = format!(
        "parent = NONE AND kind != 'service' AND state IN $states AND {ELIGIBLE} AND ({})",
        activity_membership()
    );
    let private = activity_private();
    let query = format!(
        "SELECT record::id(id) AS job_id,
           IF string::len(title) <= 256 {{ title }} ELSE {{ '' }} AS title,
           IF string::len(operation) <= 256 {{ operation }} ELSE {{ '' }} AS operation,
           state, progress_done, progress_total, updated_at
         FROM job WHERE {matched} AND ({private}) ORDER BY updated_at DESC, job_id LIMIT $limit;
         SELECT VALUE true FROM job WHERE {matched} AND !(({private}) ?? false) LIMIT 1;"
    );
    let snapshot = run_tx(db, RetryPolicy::default(), |tx| {
        let query = query.clone();
        let states = states.clone();
        async move {
            let mut response = run(
                &tx,
                tx.query(query)
                    .bind(("activity_scope", authority_scope.to_owned()))
                    .bind(("activity_deployment", scope.deployment_id.clone()))
                    .bind(("activity_node", scope.workstation_id.clone()))
                    .bind(("cutoff", cutoff(Utc::now())))
                    .bind(("states", states))
                    .bind(("limit", (limit + 1) as i64)),
            )
            .await?;
            let mut rows: Vec<ActiveActivityJob> = take(&mut response, 0)?;
            let redacted: Vec<bool> = take(&mut response, 1)?;
            let complete = rows.len() <= limit && redacted.is_empty();
            rows.truncate(limit);
            Ok((rows, complete))
        }
    })
    .await?;
    Ok(snapshot.value)
}

/// Read the scoped running total and a bounded page of permitted names from one snapshot.
pub async fn running_activity_jobs(
    db: &Surreal<Any>,
    authority_scope: &str,
    scope: &ActivityScope,
    limit: usize,
) -> Result<(u64, Vec<RunningActivityJob>)> {
    validate_activity_scope(authority_scope, scope)?;
    require_activity_schema(db).await?;
    let matched = format!(
        "parent = NONE AND kind != 'service' AND state = 'running' AND {ELIGIBLE} AND ({})",
        activity_membership()
    );
    let query = format!(
        "SELECT VALUE count() FROM job WHERE {matched} GROUP ALL;
         SELECT record::id(id) AS job_id,
           IF string::len(title) <= 256 {{ title }} ELSE {{ '' }} AS title,
           IF string::len(operation) <= 256 {{ operation }} ELSE {{ '' }} AS operation, updated_at
         FROM job WHERE {matched} AND ({}) ORDER BY updated_at DESC, job_id LIMIT $limit;",
        activity_private()
    );
    let committed = run_tx(db, RetryPolicy::default(), |tx| {
        let query = query.clone();
        async move {
            let mut response = run(
                &tx,
                tx.query(query)
                    .bind(("activity_scope", authority_scope.to_owned()))
                    .bind(("activity_deployment", scope.deployment_id.clone()))
                    .bind(("activity_node", scope.workstation_id.clone()))
                    .bind(("cutoff", cutoff(Utc::now())))
                    .bind(("limit", limit.clamp(1, 200) as i64)),
            )
            .await?;
            let counts: Vec<i64> = take(&mut response, 0)?;
            let rows: Vec<RunningActivityJob> = take(&mut response, 1)?;
            Ok((counts.first().copied().unwrap_or_default(), rows))
        }
    })
    .await?;
    let (count, rows) = committed.value;
    Ok((u64::try_from(count)?, rows))
}

/// Count failed top-level workstation jobs which finished in the 24 hours ending at `at`.
pub async fn activity_failed_jobs(
    db: &Surreal<Any>,
    authority_scope: &str,
    scope: &ActivityScope,
    at: DateTime<Utc>,
) -> Result<i64> {
    validate_activity_scope(authority_scope, scope)?;
    require_activity_schema(db).await?;
    #[derive(SurrealValue)]
    struct Count {
        n: i64,
    }
    let query = format!(
        "SELECT count() AS n FROM job WHERE parent = NONE AND kind != 'service' AND state = 'failed' AND {ELIGIBLE} AND ({}) AND finished_at >= <datetime>$since AND finished_at <= <datetime>$at GROUP ALL;",
        activity_membership()
    );
    let rows: Vec<Count> = db
        .query(query)
        .bind(("activity_scope", authority_scope.to_owned()))
        .bind(("activity_deployment", scope.deployment_id.clone()))
        .bind(("activity_node", scope.workstation_id.clone()))
        .bind(("cutoff", cutoff(at)))
        .bind(("since", ts(at - Duration::hours(24))))
        .bind(("at", ts(at)))
        .await?
        .check()?
        .take(0)?;
    Ok(rows.first().map_or(0, |row| row.n))
}

/// Bounded app facets from the authorized workstation cohort only.
pub async fn activity_job_apps(
    db: &Surreal<Any>,
    authority_scope: &str,
    scope: &ActivityScope,
) -> Result<Vec<String>> {
    validate_activity_scope(authority_scope, scope)?;
    require_activity_schema(db).await?;
    let query = format!("SELECT VALUE app FROM job WHERE parent = NONE AND kind != 'service' AND app != '' AND {ELIGIBLE} AND ({}) GROUP BY app ORDER BY app LIMIT 32", activity_membership());
    Ok(db
        .query(query)
        .bind(("activity_scope", authority_scope.to_owned()))
        .bind(("activity_deployment", scope.deployment_id.clone()))
        .bind(("activity_node", scope.workstation_id.clone()))
        .bind(("cutoff", cutoff(Utc::now())))
        .await?
        .check()?
        .take(0)?)
}

/// Dashboard metadata for a job (`argos_jobs` columns with no executor
/// role). `None` leaves a field unchanged.
#[derive(Clone, Debug, Default)]
pub struct JobMeta {
    pub app: Option<String>,
    pub title: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub tool: Option<String>,
    pub run_ref: Option<String>,
    pub resource_ref: Option<String>,
    pub result_ref: Option<String>,
    pub error_category: Option<String>,
    pub error_summary: Option<String>,
    pub correlation_id: Option<String>,
    pub worker_owner: Option<String>,
    pub progress_done: Option<i64>,
    pub progress_total: Option<i64>,
    pub active_ms: Option<i64>,
    pub queue_ms: Option<i64>,
    pub retry_wait_ms: Option<i64>,
    pub attempts_used: Option<i64>,
    pub attempt_cap: Option<i64>,
    pub cancellable: Option<bool>,
}

/// Write [`JobMeta`] onto `job:id` (merge; absent fields untouched).
pub async fn set_job_meta(db: &Surreal<Any>, id: &str, meta: &JobMeta) -> Result<()> {
    let mut patch = serde_json::Map::new();
    macro_rules! put {
        ($($f:ident),*) => {$(
            if let Some(v) = &meta.$f {
                patch.insert(stringify!($f).into(), serde_json::json!(v));
            }
        )*};
    }
    put!(
        app,
        title,
        provider,
        model,
        tool,
        run_ref,
        resource_ref,
        result_ref,
        error_category,
        error_summary,
        correlation_id,
        active_ms,
        queue_ms,
        retry_wait_ms,
        attempts_used,
        attempt_cap,
        cancellable
    );
    db.query("UPDATE $j MERGE $patch RETURN NONE")
        .bind(("j", rid("job", id)))
        .bind(("patch", serde_json::Value::Object(patch)))
        .await?
        .check()?;
    Ok(())
}

#[derive(SurrealValue)]
struct Head {
    root: String,
    cancel_requested: bool,
}

#[derive(SurrealValue)]
struct RawTask {
    id: String,
    operation: String,
    pool: String,
    state: String,
    attempts: i64,
    max_attempts: i64,
    active_ms: i64,
    queue_ms: Option<i64>,
    retry_wait_ms: i64,
    error_category: String,
    error_message: String,
    result_ref: String,
    next_eligible_at: String,
    updated_at: String,
}

#[derive(SurrealValue)]
struct RawAttempt {
    id: String,
    task_id: String,
    number: i64,
    owner: String,
    started_at: String,
    finished_at: String,
    outcome: String,
    duration_ms: Option<i64>,
    error_category: String,
    error_message: String,
    operation: String,
}

fn ms_between(a: &str, b: &str) -> Option<i64> {
    let a = DateTime::parse_from_rfc3339(a).ok()?;
    let b = DateTime::parse_from_rfc3339(b).ok()?;
    Some((b - a).num_milliseconds().max(0))
}

/// `job_detail`: children (50), the bounded task list (open and failed
/// first), the 20 newest attempts and the retryable count. Brief stage
/// labels, wire requests, warnings and insight progress stay empty (their
/// tables are not on SurrealDB).
pub async fn job_detail(
    db: &Surreal<Any>,
    id: &str,
    task_limit: usize,
) -> Result<Option<JobDetail>> {
    let Some(job) = get_job(db, id).await? else {
        return Ok(None);
    };
    let row_query = row_select();
    let mut r = db
        .query(format!(
            "{row_query} WHERE parent = $j ORDER BY created_at, id LIMIT 50;
             SELECT record::id(id) AS id, operation, pool, state, attempts, max_attempts, active_ms,
               queue_ms, retry_wait_ms, error_category, error_message, result_ref,
               <string>next_eligible_at AS next_eligible_at, <string>updated_at AS updated_at,
               IF state IN ['running', 'queued', 'retry_scheduled', 'failed'] {{ 0 }} ELSE {{ 1 }} AS rank,
               updated_at AS u
             FROM task WHERE job = $j ORDER BY rank, u DESC, id LIMIT $n;
             RETURN count((SELECT VALUE id FROM task WHERE job = $j));
             SELECT record::id(id) AS id, record::id(task) AS task_id, number, owner,
               <string>started_at AS started_at,
               IF finished_at != NONE {{ <string>finished_at }} ELSE {{ '' }} AS finished_at,
               outcome, duration_ms, error_category, error_message,
               task.operation AS operation, started_at AS s
             FROM attempt WHERE task.job = $j ORDER BY s DESC, id LIMIT 20;
             RETURN count((SELECT VALUE id FROM task WHERE job = $j AND state = 'failed'
               AND operation IN $ops));"
        ))
        .bind(("j", rid("job", id)))
        .bind(("n", task_limit.max(1) as i64))
        .bind(("ops", retryable_ops()))
        .await?
        .check()?;
    let children: Vec<Raw> = r.take(0)?;
    let tasks: Vec<RawTask> = r.take(1)?;
    let task_total: Option<i64> = r.take(2)?;
    let attempts: Vec<RawAttempt> = r.take(3)?;
    let retryable: Option<i64> = r.take(4)?;
    Ok(Some(JobDetail {
        job,
        children: children.into_iter().map(row).collect(),
        tasks: tasks
            .into_iter()
            .map(|t| TaskRow {
                id: t.id,
                operation: t.operation,
                pool: t.pool,
                state: t.state,
                attempts: t.attempts,
                max_attempts: t.max_attempts,
                active_ms: t.active_ms,
                queue_ms: t.queue_ms,
                retry_wait_ms: t.retry_wait_ms,
                error_category: t.error_category,
                error_message: t.error_message,
                result_ref: t.result_ref,
                next_eligible_at: t.next_eligible_at,
                updated_at: t.updated_at,
                stage_label: String::new(),
            })
            .collect(),
        task_total: task_total.unwrap_or(0),
        attempts: attempts
            .into_iter()
            .map(|a| AttemptRow {
                duration_ms: a
                    .duration_ms
                    .or_else(|| ms_between(&a.started_at, &a.finished_at)),
                error_category: a.error_category,
                error_message: a.error_message,
                task_label: task_label(&a.operation),
                id: a.id,
                task_id: a.task_id,
                attempt_number: a.number,
                owner: a.owner,
                started_at: a.started_at,
                finished_at: a.finished_at,
                outcome: a.outcome,
            })
            .collect(),
        retryable: retryable.unwrap_or(0),
        ..JobDetail::default()
    }))
}

/// `retry_failed_tasks`: requeue a job's failed tasks that a durable pool
/// owns (index and summary work), under the tree's `job_guard`, and reopen a
/// failed/partial job, resets the requeued tasks' failed index changes and
/// records a `job.retry` event in the same transaction; insight refresh tasks
/// then retry through `insight_retry::retry_extraction`. Brief-chain retries wait for that pipeline. Completed tasks are untouched. A job with a cancel
/// request, a retired or missing job retries nothing.
pub async fn retry_failed_tasks(db: &Surreal<Any>, id: &str) -> Result<usize> {
    if get_job(db, id).await?.is_none() {
        return Ok(0);
    }
    let now = ts(Utc::now());
    let id = id.to_string();
    let n = run_tx(db, RetryPolicy::default(), |tx| {
        let (id, now) = (id.clone(), now.clone());
        async move {
            let mut r = run(
                &tx,
                tx.query("SELECT record::id(root) AS root, cancel_requested FROM ONLY $j")
                    .bind(("j", rid("job", &id))),
            )
            .await?;
            let Some(head): Option<Head> = take(&mut r, 0)? else {
                return Ok(0usize);
            };
            if head.cancel_requested {
                return Ok(0);
            }
            let root = head.root;
            bump(&tx, "job_guard", &root).await?;
            let mut r = run(
                &tx,
                tx.query(
                    "UPDATE task SET state = 'queued', attempts = 0, next_eligible_at = <datetime>$now,
                       lease_owner = '', process_owner = '', lease_until = NONE, finished_at = NONE,
                       error_category = '', error_message = '',
                       updated_at = <datetime>$now
                     WHERE job = $j AND state = 'failed' AND operation IN $ops RETURN VALUE record::id(id);",
                )
                .bind(("j", rid("job", &id)))
                .bind(("ops", retryable_ops()))
                .bind(("now", now.clone())),
            )
            .await?;
            let ids: Vec<String> = take(&mut r, 0)?;
            if !ids.is_empty() {
                run(
                    &tx,
                    tx.query(
                        "UPDATE $j SET state = 'running', finished_at = NONE, updated_at = <datetime>$now
                         WHERE state IN ['failed', 'partial'] RETURN NONE;
                         UPDATE index_change SET state = 'pending', error_category = '',
                           error_message = '', updated_at = <datetime>$now
                         WHERE state = 'failed' AND task_id IN $tasks RETURN NONE;
                         CREATE job_event SET job_id = $key, app = 'jobs', event_type = 'job.retry',
                           severity = 'info', message = $msg, ts = <datetime>$now RETURN NONE;",
                    )
                    .bind(("j", rid("job", &id)))
                    .bind(("key", id.clone()))
                    .bind(("tasks", ids.clone()))
                    .bind((
                        "msg",
                        format!("Retry requested for {} failed task(s)", ids.len()),
                    ))
                    .bind(("now", now)),
                )
                .await?;
            }
            Ok::<usize, TxError>(ids.len())
        }
    })
    .await?
    .value;
    // Insight extraction resumes through its own explicit retry.
    let mut r = db
        .query("SELECT VALUE record::id(id) FROM task WHERE job = $j AND operation = 'insight_refresh'")
        .bind(("j", rid("job", &id)))
        .await?
        .check()?;
    let mut n = n;
    for task in r.take::<Vec<String>>(0usize)? {
        if super::insight_retry::retry_extraction(db, &task).await? {
            n += 1;
        }
    }
    Ok(n)
}

/// `clear_jobs_by_status`: delete terminal visible root trees in the
/// Completed / Stopped / Failed history (running work stays; service roots
/// in the cleared terminal states are removed). Returns the number of jobs cleared.
pub async fn clear_jobs(
    db: &Surreal<Any>,
    status: crate::jobs_view::JobStatusFilter,
) -> Result<usize> {
    use crate::jobs_view::JobStatusFilter as S;
    if !matches!(status, S::Completed | S::Stopped | S::Failed) {
        anyhow::bail!("{} is not a history filter", status.label());
    }
    let counts = super::jobs::clear_jobs_by_status(db, status.states(), Utc::now()).await?;
    Ok(counts.jobs)
}

/// `request_job_cancel`: stop a running, cancellable job and its
/// descendants through `jobs::stop_job` (resumable; a second call finishes).
pub async fn cancel_job(db: &Surreal<Any>, id: &str) -> Result<crate::job_registry::CancelRequest> {
    use crate::job_registry::CancelRequest;
    let Some(job) = get_job(db, id).await? else {
        return Ok(CancelRequest::Missing);
    };
    if !job.cancellable {
        return Ok(CancelRequest::NotCancellable);
    }
    if !job.is_active() {
        return Ok(CancelRequest::NotRunning);
    }
    super::jobs::stop_job(db, id, Utc::now(), 50, None).await?;
    Ok(CancelRequest::Requested)
}

/// Retention sweep for the Jobs dashboard: run `jobs::cleanup_batch` until a
/// batch deletes nothing or `max_batches` ran. Returns the trees deleted.
pub async fn sweep_expired(
    db: &Surreal<Any>,
    now: DateTime<Utc>,
    max_batches: usize,
) -> Result<usize> {
    let mut total = 0;
    for _ in 0..max_batches.max(1) {
        let n = super::jobs::cleanup_batch(db, now).await?.value.jobs;
        total += n;
        if n == 0 {
            break;
        }
    }
    Ok(total)
}
