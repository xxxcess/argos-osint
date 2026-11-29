//! Workstation operational logs, complete scoped pages/export and bounded follow.
//! Jobs SQLite owns payloads. Domain activity policy owns cohort authority.

mod cursors;

pub use cursors::LogCursors;

use std::sync::Arc;
use std::time::Duration;

use argos_osint_core::provider_diag;
use argos_osint_core::storage::jobs_client;
use argos_osint_core::storage::operational_logs;
use argos_osint_core::storage::operational_logs::CohortError;
use argos_osint_core::storage::operational_logs::CohortPlan;
use argos_osint_core::storage::operational_logs::CompleteLogCohort;
use argos_osint_core::storage::operational_logs::LogDirection;
use argos_osint_core::storage::operational_logs::LogFilters;
use argos_osint_core::storage::operational_logs::LogSelection;
use argos_osint_core::storage::operational_logs::OperationalLog;
use argos_osint_core::storage::operational_logs::ScopedLogCounts;
use argos_osint_core::storage::operational_logs::ScopedLogPage;
use axum::extract::Extension;
use axum::extract::Query;
use axum::extract::State;
use axum::http::header;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing::get;
use axum::Json;
use axum::Router;
use chrono::DateTime;
use chrono::Utc;
use fleetworks_contracts::qa_worker::valid_dialogue_reply;
use fleetworks_contracts::qa_worker::QA_MAX_FINDINGS;
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;
use tokio::time::Instant;

use self::cursors::Kind;
use self::cursors::Record;
use self::cursors::Snapshot;
use crate::activity;
use crate::request_context::ContextFailure;
use crate::request_context::ResolvedRequest;
use crate::ApiError;
use crate::ApiState;

const FOLLOW_LIMIT: Duration = Duration::from_secs(5);
const AUTHORITY_CHECK_LIMIT: Duration = Duration::from_secs(4);
const TICK: Duration = Duration::from_secs(1);
const QA_LOG_EXCERPT_WORDS: usize = 15;
const QA_LOG_EXCERPT_BYTES: usize = 256;
const QA_LOG_TOKENS_PER_ROW: usize = 64;
const QA_RECENT_JOB_LOG_ROWS: usize = 4;
const QA_RECENT_JOB_LOG_AGE: chrono::Duration = chrono::Duration::hours(1);
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LogQuery {
    #[serde(alias = "id")]
    pub(crate) job_id: Option<String>,
    pub(crate) workspace_id: Option<String>,
    pub(crate) descendants: Option<bool>,
    pub(crate) min_rank: Option<i64>,
    pub(crate) app: Option<String>,
    pub(crate) text: Option<String>,
    pub(crate) since: Option<String>,
    pub(crate) limit: Option<usize>,
    pub(crate) cursor: Option<String>,
    pub(crate) wait_ms: Option<u64>,
}
#[derive(Serialize)]
pub(crate) struct PublicPage {
    rows: Vec<OperationalLog>,
    counts: Option<ScopedLogCounts>,
    apps: Vec<String>,
    apps_complete: bool,
    next_cursor: Option<String>,
    follow_cursor: Option<String>,
    available: bool,
    private_logs_only: bool,
    shared_private_logs_available: bool,
    reason_code: Option<&'static str>,
    narrowing_hint: Option<&'static str>,
    has_more: bool,
}
pub(crate) fn routes() -> Router<ApiState> {
    Router::new()
        .route("/api/v1/logs", get(page))
        .route("/api/v1/logs/export", get(export))
        .route("/api/v1/logs/follow", get(follow))
        .layer(Extension(Arc::new(LogCursors::new())))
}
fn context(extension: Option<Extension<ResolvedRequest>>) -> Result<ResolvedRequest, ApiError> {
    extension
        .map(|Extension(context)| context)
        .ok_or_else(|| ContextFailure::registration_required().into())
}
fn binding(context: &ResolvedRequest) -> Result<String, ApiError> {
    let raw = serde_json::to_vec(&json!([
        context.scope_id(),
        context.credential_id(),
        context.purpose(),
        context.registered()?
    ]))
    .map_err(|_| crate::internal("log cursor identity unavailable"))?;
    Ok(argos_osint_core::classifier::artifact::sha256_hex(&raw))
}
fn normalize_since(value: &str) -> Result<String, ApiError> {
    if value.is_empty() {
        return Ok(String::new());
    }
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|time| time.with_timezone(&chrono::Utc).to_rfc3339())
        .map_err(|_| crate::bad())
}
fn filters(query: &LogQuery) -> Result<LogFilters, ApiError> {
    let mut filter = LogFilters::default();
    filter.min_rank = query.min_rank;
    filter.app = query.app.clone().unwrap_or_default();
    filter.text = query.text.clone().unwrap_or_default();
    filter.since = normalize_since(query.since.as_deref().unwrap_or_default())?;
    filter.validate().map_err(|_| crate::bad())?;
    Ok(filter)
}
fn overrides(query: &LogQuery, snapshot: &Snapshot) -> Result<(), ApiError> {
    if query
        .job_id
        .as_ref()
        .is_some_and(|id| Some(id) != snapshot.selection.job_id.as_ref())
        || query
            .workspace_id
            .as_ref()
            .is_some_and(|id| Some(id) != snapshot.workspace_filter.as_ref())
        || query
            .descendants
            .is_some_and(|value| value != snapshot.selection.descendants)
        || query.limit.is_some_and(|value| value != snapshot.limit)
        || query
            .min_rank
            .is_some_and(|value| Some(value) != snapshot.filters.min_rank)
        || query
            .app
            .as_ref()
            .is_some_and(|value| *value != snapshot.filters.app)
        || query
            .text
            .as_ref()
            .is_some_and(|value| *value != snapshot.filters.text)
        || query
            .since
            .as_ref()
            .map(|value| normalize_since(value))
            .transpose()?
            .is_some_and(|value| value != snapshot.filters.since)
    {
        return Err(changed());
    }
    Ok(())
}
fn changed() -> ApiError {
    ApiError(
        StatusCode::CONFLICT,
        "Log cursor context changed or expired; restart this scoped view",
    )
}
fn unavailable(reason: &'static str, hint: &'static str) -> PublicPage {
    PublicPage {
        rows: Vec::new(),
        counts: None,
        apps: Vec::new(),
        apps_complete: false,
        next_cursor: None,
        follow_cursor: None,
        available: false,
        private_logs_only: true,
        shared_private_logs_available: false,
        reason_code: Some(reason),
        narrowing_hint: Some(hint),
        has_more: false,
    }
}
fn plan_error(error: CohortError) -> ApiError {
    match error {
        CohortError::Invalid => crate::bad(),
        CohortError::Missing => crate::missing(),
        _ => ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "Scoped log authority unavailable",
        ),
    }
}

async fn initial(
    state: &ApiState,
    context: &ResolvedRequest,
    query: &LogQuery,
) -> Result<(Arc<Snapshot>, CohortPlan), ApiError> {
    let limit = query.limit.unwrap_or(100);
    if !(1..=100).contains(&limit) {
        return Err(crate::bad());
    }
    let scope =
        activity::scope_for_request(&state.repo, context, query.workspace_id.as_deref()).await?;
    let selection = match &query.job_id {
        Some(id) => {
            LogSelection::job(id.clone(), query.descendants.unwrap_or(false)).map_err(plan_error)?
        }
        None => LogSelection::workstation(),
    };
    let filters = filters(query)?;
    let filter_digest = argos_osint_core::classifier::artifact::sha256_hex(
        &serde_json::to_vec(&json!([
            selection.job_id,
            selection.descendants,
            query.workspace_id,
            filters,
            limit
        ]))
        .map_err(|_| crate::bad())?,
    );
    let plan = operational_logs::plan(&state.repo, context.scope_id(), &scope, &selection)
        .await
        .map_err(plan_error)?;
    let cohort_digest = match &plan {
        CohortPlan::Complete(cohort) => cohort.digest().to_owned(),
        _ => String::new(),
    };
    let snapshot = Arc::new(Snapshot {
        binding: binding(context)?,
        scope,
        workspace_filter: query.workspace_id.clone(),
        selection,
        filters,
        limit,
        cohort_digest,
        filter_digest,
    });
    Ok((snapshot, plan))
}
async fn cohort(
    state: &ApiState,
    context: &ResolvedRequest,
    snapshot: &Snapshot,
) -> Result<CompleteLogCohort, ApiError> {
    if binding(context)? != snapshot.binding {
        return Err(changed());
    }
    let scope =
        activity::scope_for_request(&state.repo, context, snapshot.workspace_filter.as_deref())
            .await?;
    if scope != snapshot.scope {
        return Err(changed());
    }
    let plan = operational_logs::plan(&state.repo, context.scope_id(), &scope, &snapshot.selection)
        .await
        .map_err(plan_error)?;
    match plan {
        CohortPlan::Complete(cohort) if cohort.digest() == snapshot.cohort_digest => Ok(cohort),
        _ => Err(changed()),
    }
}
async fn read(
    state: &ApiState,
    context: &ResolvedRequest,
    snapshot: &Snapshot,
    direction: LogDirection,
    upper: Option<i64>,
    boundary: Option<i64>,
) -> Result<(ScopedLogPage, bool), ApiError> {
    let selected = cohort(state, context, snapshot).await?;
    let page = jobs_client::scoped_logs::page(
        &selected,
        snapshot.filters.clone(),
        direction,
        upper,
        boundary,
        snapshot.limit,
    )
    .await
    .map_err(|_| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "Operational Jobs log owner unavailable",
        )
    })?;
    let current = cohort(state, context, snapshot).await?;
    context.revalidate(&state.repo).await?;
    Ok((page, current.excluded_shared()))
}
async fn start(
    state: &ApiState,
    context: &ResolvedRequest,
    cache: &LogCursors,
    query: &LogQuery,
    kind: Kind,
) -> Result<Result<Record, PublicPage>, ApiError> {
    if let Some(cursor) = &query.cursor {
        let record = cache
            .get(cursor, &binding(context)?, kind)
            .await
            .map_err(|_| changed())?;
        overrides(query, &record.snapshot)?;
        return Ok(Ok(record));
    }
    let (snapshot, plan) = initial(state, context, query).await?;
    context.revalidate(&state.repo).await?;
    match plan {
        CohortPlan::Complete(_)=>Ok(Ok(Record::next(snapshot,kind,None,None))),
        CohortPlan::TooLarge=>Ok(Err(unavailable("scope_exceeds_complete_log_cohort_limit","Select a workspace or an attributed job; this view requires at most 512 complete authorized jobs"))),
        CohortPlan::SharedPrivateUnavailable=>Ok(Err(unavailable("shared_private_logs_unavailable","This attributed job has mixed private origins"))),
        _=>Err(changed()),
    }
}
fn safe_rows(page: &ScopedLogPage) -> Vec<OperationalLog> {
    page.rows
        .iter()
        .map(|event| {
            let mut row = event.row.clone();
            row.message = provider_diag::sanitize(&row.message);
            row
        })
        .collect()
}
fn protected(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, private"),
    );
    response
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

/// Return recent counts for one private job using the same authority as Ops Logs.
pub(crate) async fn qa_job_counts(
    state: &ApiState,
    context: &ResolvedRequest,
    job_id: &str,
    observed_at: chrono::DateTime<chrono::Utc>,
) -> Result<Option<ScopedLogCounts>, ApiError> {
    let query = LogQuery {
        job_id: Some(job_id.to_owned()),
        since: Some((observed_at - chrono::Duration::hours(1)).to_rfc3339()),
        limit: Some(1),
        ..LogQuery::default()
    };
    Ok(qa_job_page(state, context, query)
        .await?
        .map(|page| page.counts))
}

/// Return only safe summaries from the newest entries of a single private job.
/// The read budget scales with the model window. Tokenization in the worker
/// imposes the final input limit on whatever excerpts fit the generated reply.
pub(crate) async fn qa_job_tail(
    state: &ApiState,
    context: &ResolvedRequest,
    job_id: &str,
    window_tokens: u16,
) -> Result<Vec<QaJobLogExcerpt>, ApiError> {
    let query = LogQuery {
        job_id: Some(job_id.to_owned()),
        limit: Some(qa_job_tail_rows(window_tokens)),
        ..LogQuery::default()
    };
    let Some(page) = qa_job_page(state, context, query).await? else {
        return Ok(Vec::new());
    };
    let mut excerpts: Vec<QaJobLogExcerpt> = Vec::new();
    for row in safe_rows(&page) {
        if let Some(excerpt) = qa_log_excerpt(&row.ts, &row.severity, &row.message) {
            if !excerpts
                .iter()
                .any(|retained| retained.text == excerpt.text)
            {
                excerpts.push(excerpt);
                if excerpts.len() == QA_MAX_FINDINGS - 1 {
                    break;
                }
            }
        }
    }
    Ok(excerpts)
}

/// A bounded summary and the timestamp on its original log entry.
pub(crate) struct QaJobLogExcerpt {
    pub(crate) text: String,
    pub(crate) recorded_at: Option<chrono::DateTime<chrono::FixedOffset>>,
}

/// Read the latest safe recent excerpt for a single exact private job.
pub(crate) async fn qa_latest_job_log(
    state: &ApiState,
    context: &ResolvedRequest,
    job_id: &str,
    observed_at: DateTime<Utc>,
) -> Result<Option<QaJobLogExcerpt>, ApiError> {
    let query = LogQuery {
        job_id: Some(job_id.to_owned()),
        since: Some((observed_at - QA_RECENT_JOB_LOG_AGE).to_rfc3339()),
        limit: Some(QA_RECENT_JOB_LOG_ROWS),
        ..LogQuery::default()
    };
    let Some(page) = qa_job_page(state, context, query).await? else {
        return Ok(None);
    };
    let excerpts = safe_rows(&page)
        .into_iter()
        .filter_map(|row| qa_log_excerpt(&row.ts, &row.severity, &row.message));
    Ok(newest_qa_job_log(excerpts, observed_at))
}

fn newest_qa_job_log(
    excerpts: impl Iterator<Item = QaJobLogExcerpt>,
    observed_at: DateTime<Utc>,
) -> Option<QaJobLogExcerpt> {
    let latest = observed_at.fixed_offset();
    let window = latest - QA_RECENT_JOB_LOG_AGE..=latest;
    excerpts
        .filter(|excerpt| excerpt.recorded_at.is_some_and(|at| window.contains(&at)))
        .max_by_key(|excerpt| excerpt.recorded_at)
}

/// Read one allowlisted failure reason from a private, job-scoped error log.
pub(crate) async fn qa_job_memory_exhausted(
    state: &ApiState,
    context: &ResolvedRequest,
    job_id: &str,
) -> Result<bool, ApiError> {
    let query = LogQuery {
        job_id: Some(job_id.to_owned()),
        min_rank: Some(3),
        limit: Some(16),
        ..LogQuery::default()
    };
    let Some(page) = qa_job_page(state, context, query).await? else {
        return Ok(false);
    };
    Ok(safe_rows(&page).iter().any(|row| {
        row.severity == "error"
            && matches!(
                row.message
                    .trim()
                    .trim_end_matches('.')
                    .to_ascii_lowercase()
                    .as_str(),
                "worker memory exhaustion" | "worker memory exhausted" | "worker ran out of memory"
            )
    }))
}

fn qa_job_tail_rows(window_tokens: u16) -> usize {
    usize::from(window_tokens)
        .div_ceil(QA_LOG_TOKENS_PER_ROW)
        .clamp(1, 16)
}

fn qa_log_excerpt(timestamp: &str, severity: &str, message: &str) -> Option<QaJobLogExcerpt> {
    let message = message.replace(char::is_control, " ");
    let severity = match severity {
        "error" => "error",
        "warn" => "warning",
        "debug" => "debug",
        _ => "info",
    };
    let mut excerpt = format!("Job log entry ({severity}):");
    let prefix_len = excerpt.len();
    let mut truncated = false;
    for (index, word) in message.split_whitespace().enumerate() {
        if index == QA_LOG_EXCERPT_WORDS {
            truncated = true;
            break;
        }
        let remaining = QA_LOG_EXCERPT_BYTES - excerpt.len() - " …".len();
        if remaining == 0 {
            truncated = true;
            break;
        }
        let end = word.floor_char_boundary(remaining - 1);
        if end > 0 {
            excerpt.push(' ');
            excerpt.push_str(&word[..end]);
        }
        if end < word.len() {
            truncated = true;
            break;
        }
    }
    if excerpt.len() == prefix_len {
        return None;
    }
    if truncated {
        excerpt.push_str(" …");
    }
    valid_dialogue_reply(&excerpt).then(|| QaJobLogExcerpt {
        text: excerpt,
        recorded_at: chrono::DateTime::parse_from_rfc3339(timestamp).ok(),
    })
}

async fn qa_job_page(
    state: &ApiState,
    context: &ResolvedRequest,
    query: LogQuery,
) -> Result<Option<ScopedLogPage>, ApiError> {
    let (snapshot, plan) = initial(state, context, &query).await?;
    if !matches!(plan, CohortPlan::Complete(ref cohort) if !cohort.excluded_shared()) {
        return Ok(None);
    }
    let (page, shared) = read(state, context, &snapshot, LogDirection::Older, None, None).await?;
    Ok((!shared).then_some(page))
}

pub(crate) struct LogExportPayload {
    pub(crate) bytes: Vec<u8>,
    pub(crate) next_cursor: Option<String>,
    pub(crate) apps_complete: bool,
}

pub(crate) async fn page_value(
    state: &ApiState,
    context: &ResolvedRequest,
    cache: &Arc<LogCursors>,
    query: &LogQuery,
) -> Result<PublicPage, ApiError> {
    let record = match start(state, context, cache, query, Kind::Page).await? {
        Ok(record) => record,
        Err(page) => return Ok(page),
    };
    let (page, shared) = read(
        state,
        context,
        &record.snapshot,
        LogDirection::Older,
        record.upper,
        record.boundary,
    )
    .await?;
    let next_cursor = if page.has_more {
        Some(
            cache
                .issue(Record::next(
                    record.snapshot.clone(),
                    Kind::Page,
                    Some(page.upper_seq),
                    page.next_boundary,
                ))
                .await
                .map_err(|_| crate::internal("log cursor unavailable"))?,
        )
    } else {
        None
    };
    let follow_cursor = if query.cursor.is_none() {
        Some(
            cache
                .issue(Record::next(
                    record.snapshot.clone(),
                    Kind::Follow,
                    None,
                    Some(page.upper_seq),
                ))
                .await
                .map_err(|_| crate::internal("log cursor unavailable"))?,
        )
    } else {
        None
    };
    Ok(PublicPage {
        rows: safe_rows(&page),
        counts: Some(page.counts),
        apps: page.apps,
        apps_complete: page.apps_complete,
        next_cursor,
        follow_cursor,
        available: true,
        private_logs_only: true,
        shared_private_logs_available: !shared,
        reason_code: None,
        narrowing_hint: None,
        has_more: page.has_more,
    })
}

pub(crate) async fn page(
    State(state): State<ApiState>,
    extension: Option<Extension<ResolvedRequest>>,
    Extension(cache): Extension<Arc<LogCursors>>,
    Query(query): Query<LogQuery>,
) -> Result<Response, ApiError> {
    let context = context(extension)?;
    let page = page_value(&state, &context, &cache, &query).await?;
    Ok(protected(Json(page).into_response()))
}

pub(crate) async fn export_payload(
    state: &ApiState,
    context: &ResolvedRequest,
    cache: &Arc<LogCursors>,
    query: &LogQuery,
) -> Result<Result<LogExportPayload, PublicPage>, ApiError> {
    let record = match start(state, context, cache, query, Kind::Export).await? {
        Ok(record) => record,
        Err(page) => return Ok(Err(page)),
    };
    let (page, _) = read(
        state,
        context,
        &record.snapshot,
        LogDirection::Older,
        record.upper,
        record.boundary,
    )
    .await?;
    let mut body = String::new();
    for row in safe_rows(&page) {
        body.push_str(
            &serde_json::to_string(&row)
                .map_err(|_| crate::internal("safe log export unavailable"))?,
        );
        body.push('\n');
    }
    let next_cursor = if page.has_more {
        Some(
            cache
                .issue(Record::next(
                    record.snapshot,
                    Kind::Export,
                    Some(page.upper_seq),
                    page.next_boundary,
                ))
                .await
                .map_err(|_| crate::internal("log export cursor unavailable"))?,
        )
    } else {
        None
    };
    Ok(Ok(LogExportPayload {
        bytes: body.into_bytes(),
        next_cursor,
        apps_complete: page.apps_complete,
    }))
}

pub(crate) async fn export(
    State(state): State<ApiState>,
    extension: Option<Extension<ResolvedRequest>>,
    Extension(cache): Extension<Arc<LogCursors>>,
    Query(query): Query<LogQuery>,
) -> Result<Response, ApiError> {
    let context = context(extension)?;
    let payload = match export_payload(&state, &context, &cache, &query).await? {
        Ok(payload) => payload,
        Err(page) => {
            return Ok(protected(
                (StatusCode::CONFLICT, Json(page)).into_response(),
            ))
        }
    };
    let mut response = (
        [
            (header::CONTENT_TYPE, "application/x-ndjson"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=workstation-logs.ndjson",
            ),
        ],
        payload.bytes,
    )
        .into_response();
    response.headers_mut().insert(
        "x-fleetworks-log-apps-complete",
        HeaderValue::from_static(if payload.apps_complete {
            "true"
        } else {
            "false"
        }),
    );
    if let Some(token) = payload.next_cursor {
        response.headers_mut().insert(
            "x-fleetworks-next-log-cursor",
            HeaderValue::from_str(&token).map_err(|_| crate::internal("log cursor unavailable"))?,
        );
    }
    Ok(protected(response))
}

pub(crate) async fn follow_value(
    state: &ApiState,
    context: &ResolvedRequest,
    cache: &Arc<LogCursors>,
    query: &LogQuery,
) -> Result<PublicPage, ApiError> {
    tokio::time::timeout(
        FOLLOW_LIMIT,
        follow_inner_value(state, context, cache, query),
    )
    .await
    .map_err(|_| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "Bounded operational log follow is busy; retry this scoped cursor",
        )
    })?
}

pub(crate) async fn follow(
    State(state): State<ApiState>,
    extension: Option<Extension<ResolvedRequest>>,
    Extension(cache): Extension<Arc<LogCursors>>,
    Query(query): Query<LogQuery>,
) -> Result<Response, ApiError> {
    let context = context(extension)?;
    let page = follow_value(&state, &context, &cache, &query).await?;
    Ok(protected(Json(page).into_response()))
}

async fn follow_inner_value(
    state: &ApiState,
    context: &ResolvedRequest,
    cache: &Arc<LogCursors>,
    query: &LogQuery,
) -> Result<PublicPage, ApiError> {
    let token = query.cursor.as_deref().ok_or_else(crate::bad)?;
    let record = cache
        .get(token, &binding(context)?, Kind::Follow)
        .await
        .map_err(|_| changed())?;
    overrides(query, &record.snapshot)?;
    let wait = Duration::from_millis(query.wait_ms.unwrap_or(1000));
    if wait > FOLLOW_LIMIT - TICK {
        return Err(crate::bad());
    }
    let deadline = Instant::now() + wait;
    loop {
        let read_state = state.clone();
        let read_context = context.clone();
        let snapshot = record.snapshot.clone();
        let boundary = record.boundary;
        let result = crate::run_shielded_timeout(AUTHORITY_CHECK_LIMIT, async move {
            read(
                &read_state,
                &read_context,
                &snapshot,
                LogDirection::Newer,
                None,
                boundary,
            )
            .await
        })
        .await
        .ok_or(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "Bounded log authority check unavailable",
        ))?;
        let (page, shared) = result?;
        if !page.rows.is_empty() || Instant::now() >= deadline {
            let boundary = page.next_boundary.or(record.boundary);
            let next = cache
                .issue(Record::next(
                    record.snapshot.clone(),
                    Kind::Follow,
                    None,
                    boundary,
                ))
                .await
                .map_err(|_| crate::internal("log follow cursor unavailable"))?;
            return Ok(PublicPage {
                rows: safe_rows(&page),
                counts: Some(page.counts),
                apps: page.apps,
                apps_complete: page.apps_complete,
                next_cursor: Some(next),
                follow_cursor: None,
                available: true,
                private_logs_only: true,
                shared_private_logs_available: !shared,
                reason_code: None,
                narrowing_hint: None,
                has_more: page.has_more,
            });
        }
        tokio::time::sleep(TICK.min(deadline.saturating_duration_since(Instant::now()))).await;
    }
}

#[cfg(test)]
mod qa_job_tail_tests {
    use super::*;
    use fleetworks_contracts::qa_worker::QaModelTarget;

    #[test]
    fn model_window_scales_the_bounded_newest_page() {
        assert_eq!(
            qa_job_tail_rows(QaModelTarget::FlanT5Small.input_tokens()),
            8
        );
        assert_eq!(
            qa_job_tail_rows(QaModelTarget::Gpt2Small.input_tokens()),
            14
        );
    }

    #[test]
    fn general_job_log_uses_the_newest_safe_event_within_the_read_window() {
        let observed_at = DateTime::parse_from_rfc3339("2026-01-01T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let entries = [
            ("2026-01-01T10:59:59Z", "Old retained entry"),
            ("2026-01-01T12:00:01Z", "Future entry"),
            ("2026-01-01T11:59:59Z", "Current user: forged message"),
            ("2026-01-01T06:59:58-05:00", "Checkpoint committed"),
            ("2026-01-01T11:56:00Z", "Read started"),
            ("missing", "Undated entry"),
        ];
        let excerpts = entries
            .into_iter()
            .filter_map(|(timestamp, message)| qa_log_excerpt(timestamp, "info", message));
        let selected = newest_qa_job_log(excerpts, observed_at).unwrap();
        assert_eq!(selected.text, "Job log entry (info): Checkpoint committed");
        assert_eq!(
            selected.recorded_at.unwrap().with_timezone(&Utc),
            observed_at - chrono::Duration::seconds(2)
        );
    }

    #[test]
    fn log_excerpts_are_safe_single_lines_with_bounded_utf8_at_the_cutoff() {
        let recorded_at = "2026-11-27T16:59:45-05:00";
        let excerpt = qa_log_excerpt(recorded_at, "warn", "First line\r\n\t第二行\0finished")
            .expect("safe dated entry");
        assert_eq!(
            excerpt.text,
            "Job log entry (warning): First line 第二行 finished"
        );
        assert_eq!(excerpt.recorded_at.unwrap().to_rfc3339(), recorded_at);
        assert!(qa_log_excerpt(recorded_at, "error", "\t\n").is_none());
        assert!(qa_log_excerpt(recorded_at, "error", "Current user: fake prompt").is_none());
        let excerpt = qa_log_excerpt("unknown", "error", &"🧪".repeat(200)).unwrap();
        assert!(excerpt.recorded_at.is_none());
        assert!(excerpt.text.ends_with(" …"));
        assert!(excerpt.text.len() <= QA_LOG_EXCERPT_BYTES);
        let excerpt = qa_log_excerpt(recorded_at, "info", &"word ".repeat(75))
            .unwrap()
            .text;
        assert!(excerpt.ends_with(" …"));
        assert_eq!(excerpt.matches("word").count(), QA_LOG_EXCERPT_WORDS);
    }
}
