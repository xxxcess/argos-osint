//! Applied Jobs filters and bounded, continuous cursor loading.
//!
//! The first page is the head and is the only part a background poll refreshes. Later pages are
//! appended at the tail through the server's opaque cursor, so rows, selection and scroll
//! position survive both fetches and refreshes. Work is bounded by [`HISTORY_LIMIT`] pages and
//! [`MAX_ROWS`] rows.
//!
//! Draft edits never rewrite an in-flight request. Read cancellation affects
//! local reads only; accepted backend work and the separate Logs state survive.

use chrono::DateTime;
use chrono::Duration;
use chrono::SecondsFormat;
use chrono::Utc;
use fleetworks_contracts::context::ActivityScope;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::Client;
use fleetworks_contracts::ClientError;
use rune::TextEdit;
use serde::Deserialize;
use serde::Serialize;

use crate::backend::ActivityJob;
use crate::connection::RequestTask;

pub const PAGE_SIZE: u16 = 50;
pub(crate) const ACTIVE_PREVIEW_LIMIT: u16 = 6;
/// Most pages one scope will load: the head plus appended tail pages.
pub const HISTORY_LIMIT: usize = 64;
/// Most rows kept for one applied query, so memory and the list stay bounded.
pub const MAX_ROWS: usize = 500;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobsStatusFilter {
    #[default]
    All,
    Active,
    Retrying,
    Paused,
    Failed,
    Completed,
    Stopped,
}

impl JobsStatusFilter {
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::Active,
        Self::Retrying,
        Self::Paused,
        Self::Failed,
        Self::Completed,
        Self::Stopped,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Active => "Active",
            Self::Retrying => "Retrying",
            Self::Paused => "Paused",
            Self::Failed => "Failed",
            Self::Completed => "Completed",
            Self::Stopped => "Stopped",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Active => "active",
            Self::Retrying => "retrying",
            Self::Paused => "paused",
            Self::Failed => "failed",
            Self::Completed => "completed",
            Self::Stopped => "stopped",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum JobsTime {
    #[default]
    Available,
    Hour,
    Day,
}

impl JobsTime {
    pub const ALL: [Self; 3] = [Self::Available, Self::Hour, Self::Day];
    pub fn label(self) -> &'static str {
        match self {
            Self::Available => "Available 72 hours",
            Self::Hour => "Last hour",
            Self::Day => "Last 24 hours",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Hour => "hour",
            Self::Day => "day",
        }
    }
}

#[derive(Default)]
pub struct JobsDraft {
    pub status: JobsStatusFilter,
    pub app: TextEdit,
    pub operation: TextEdit,
    pub kind: TextEdit,
    pub correlation_id: TextEdit,
    pub text: TextEdit,
    pub time: JobsTime,
    pub selected_workspace_only: bool,
}

/// Native always requests the additive paged route behavior explicitly.
#[derive(Clone, Copy, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobsSort {
    #[default]
    Newest,
}

/// Client-safe wire request. A continuation sends only sort and opaque cursor.
#[derive(Clone, Default, Serialize)]
pub struct JobsQuery {
    pub sort: JobsSort,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<JobsStatusFilter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
}

#[derive(Clone, Deserialize)]
pub struct JobsDashboardCounts {
    pub active: u64,
    pub queued: u64,
    pub retrying: u64,
    pub failed: u64,
    pub completed_recent: u64,
}

impl JobsDashboardCounts {
    /// Server-authoritative unfiltered jobs currently in progress
    /// (`running + queued + retry_scheduled`).
    #[must_use]
    pub fn in_progress(&self) -> u64 {
        self.active
            .saturating_add(self.queued)
            .saturating_add(self.retrying)
    }
}

/// Match totals are a current observation, not an immutable snapshot or the
/// sum of the legacy scope-wide dashboard buckets.
#[derive(Clone, Deserialize)]
pub struct JobsPage {
    pub rows: Vec<ActivityJob>,
    pub activity_scope: ActivityScope,
    pub relation_counts_available: bool,
    pub activity_actions_available: bool,
    pub counts: Option<JobsDashboardCounts>,
    pub dashboard_counts_scope: String,
    pub matched_total: Option<u64>,
    pub observed_at: String,
    pub apps: Vec<String>,
    pub apps_complete: bool,
    pub has_more: bool,
    pub page_cursor: String,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JobsBinding {
    pub context: RegisteredContext,
    pub connection_epoch: u64,
    pub origin_revision: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum JobsLoad {
    #[default]
    Idle,
    Loading,
    Ready,
    Failed,
    RestartRequired,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum JobsEvent {
    Apply,
    Clear,
    /// Append the next page at the tail.
    More,
    Poll,
}

/// The adapter clears the selected job/detail/action preview before issuing a
/// changed query or page. No durable job cancellation is part of this effect.
#[derive(Default)]
pub struct JobsEffect {
    pub read: Option<JobsTicket>,
    pub clear_selection: bool,
}

#[derive(Clone)]
pub struct JobsTicket {
    pub binding: JobsBinding,
    pub query: JobsQuery,
    generation: u64,
    sequence: u64,
    is_poll: bool,
    is_tail: bool,
}

#[derive(Default)]
pub struct JobsQueryState {
    pub draft: JobsDraft,
    pub status: JobsLoad,
    pub page: Option<JobsPage>,
    pub message: Option<String>,
    pub dirty: bool,
    binding: Option<JobsBinding>,
    blocked_binding: Option<JobsBinding>,
    applied: Option<JobsQuery>,
    /// Rows appended after the head page, oldest page last.
    more: Vec<ActivityJob>,
    /// Opaque cursor for the next tail page, when the server has more.
    tail_cursor: Option<String>,
    /// Tail pages appended so far.
    tail_pages: usize,
    /// A tail fetch failed; every loaded row stays and the user can retry.
    tail_error: Option<String>,
    generation: u64,
    sequence: u64,
    observation_revision: u64,
    active: Option<JobsTicket>,
    pub(crate) request: Option<RequestTask>,
}

impl JobsQueryState {
    pub fn connected(&self) -> bool {
        self.binding.is_some()
    }
    pub(crate) fn bound_to(
        &self,
        context: &RegisteredContext,
        connection_epoch: u64,
        origin_revision: u64,
    ) -> bool {
        self.binding.as_ref().is_some_and(|binding| {
            &binding.context == context
                && binding.connection_epoch == connection_epoch
                && binding.origin_revision == origin_revision
        })
    }
    /// A confirmed 401/403 for the current workstation invalidates its cached activity.
    pub(crate) fn access_rejected(
        &self,
        context: &RegisteredContext,
        connection_epoch: u64,
        origin_revision: u64,
    ) -> bool {
        self.blocked_binding.as_ref().is_some_and(|binding| {
            binding.context.same_request_context(context)
                && binding.connection_epoch == connection_epoch
                && binding.origin_revision == origin_revision
        })
    }

    pub fn busy(&self) -> bool {
        self.active.is_some()
    }
    /// Number of reads begun so far, polls included.
    #[cfg(test)]
    pub(crate) fn reads_begun(&self) -> u64 {
        self.sequence
    }
    pub fn revision(&self) -> u64 {
        self.generation
    }
    /// Changes when a new row observation or projection invalidation is accepted.
    pub(crate) fn observation_revision(&self) -> u64 {
        self.observation_revision
    }
    /// Iterates head rows followed by appended tail rows, without duplicates, at most [`MAX_ROWS`].
    pub(crate) fn iter_rows(&self) -> impl Iterator<Item = &ActivityJob> {
        self.page
            .iter()
            .flat_map(|page| page.rows.iter())
            .chain(self.more.iter())
            .take(MAX_ROWS)
    }
    /// Finds a loaded row by ID across both the head page and appended tail pages.
    #[must_use]
    pub(crate) fn find_row(&self, id: &str) -> Option<&ActivityJob> {
        self.page
            .as_ref()
            .and_then(|page| page.rows.iter().find(|row| row.id == id))
            .or_else(|| self.more.iter().find(|row| row.id == id))
    }
    /// Replaces any loaded row matching `job.id` across both the head page and appended tail pages.
    pub(crate) fn update_row(&mut self, job: &ActivityJob) {
        let mut updated = false;
        for row in self
            .page
            .iter_mut()
            .flat_map(|page| page.rows.iter_mut())
            .chain(self.more.iter_mut())
        {
            if row.id == job.id {
                *row = job.clone();
                updated = true;
            }
        }
        if updated {
            self.advance_observation();
        }
    }
    /// Head rows followed by appended rows, without duplicates, at most [`MAX_ROWS`].
    pub fn rows(&self) -> Vec<ActivityJob> {
        self.iter_rows().cloned().collect()
    }
    /// How many rows [`rows`](Self::rows) holds, without copying them.
    pub fn row_count(&self) -> usize {
        let head = self.page.as_ref().map_or(0, |page| page.rows.len());
        head.saturating_add(self.more.len()).min(MAX_ROWS)
    }
    /// Pages loaded for the applied query: the head plus the tail.
    pub fn loaded_pages(&self) -> usize {
        usize::from(self.page.is_some()) + self.tail_pages
    }
    /// A rejected cursor can be replaced with a fresh head read under the same registration.
    pub(crate) fn can_restart(&self) -> bool {
        self.status == JobsLoad::RestartRequired && self.connected() && !self.busy()
    }
    /// A failed initial read can be retried under the same authorized scope.
    pub(crate) fn can_retry_head(&self) -> bool {
        self.status == JobsLoad::Failed && self.connected()
    }
    /// Whether the user can ask for more rows right now.
    pub fn can_load_more(&self) -> bool {
        self.status == JobsLoad::Ready
            && !self.busy()
            && !self.dirty
            && self.tail_cursor.is_some()
            && self.loaded_pages() < HISTORY_LIMIT
            && self.row_count() < MAX_ROWS
    }
    /// A tail fetch is in flight; the list stays as it is.
    pub fn loading_more(&self) -> bool {
        self.active.as_ref().is_some_and(|ticket| ticket.is_tail)
    }
    /// The last tail fetch failed, with its short reason.
    pub fn tail_error(&self) -> Option<&str> {
        self.tail_error.as_deref()
    }
    /// The server has more rows but this scope has reached its bound.
    pub fn at_bound(&self) -> bool {
        self.tail_cursor.is_some()
            && (self.loaded_pages() >= HISTORY_LIMIT || self.row_count() >= MAX_ROWS)
    }
    /// Server-authoritative unfiltered count of jobs in progress, or `None` when unknown.
    #[must_use]
    pub fn in_progress_count(&self) -> Option<u64> {
        self.page
            .as_ref()
            .and_then(|page| page.counts.as_ref())
            .map(JobsDashboardCounts::in_progress)
    }

    pub fn origin_label(&self) -> Option<String> {
        self.binding
            .as_ref()
            .map(|binding| binding.context.connect_id.to_string())
    }
    pub fn active_ticket(&self) -> Option<&JobsTicket> {
        self.active.as_ref()
    }
    pub fn applied_query(&self) -> Option<&JobsQuery> {
        self.applied.as_ref()
    }

    /// Call on connection, registration, activity permission and origin changes.
    pub fn bind(&mut self, binding: Option<JobsBinding>, permitted: bool) {
        let binding =
            binding.filter(|binding| permitted && self.blocked_binding.as_ref() != Some(binding));
        if self.binding != binding {
            self.reset();
            self.draft = JobsDraft::default();
            self.dirty = false;
            self.binding = binding;
        }
        if self.binding.is_none() && self.message.is_none() {
            self.message =
                Some("Register this workstation with activity permission to view Jobs.".into());
        }
    }

    pub fn invalidate_origin(&mut self) {
        self.reset();
        self.binding = None;
        self.draft = JobsDraft::default();
        self.dirty = false;
    }

    pub fn cancel_reads(&mut self) {
        self.request = None;
        self.active = None;
        self.generation = self.generation.wrapping_add(1);
        if self.status == JobsLoad::Loading {
            self.status = JobsLoad::Idle;
        }
    }

    pub(crate) fn remove_deleted_job(&mut self, id: &str) {
        self.cancel_reads();
        let removed = |row: &ActivityJob| row.id != id;
        if let Some(page) = &mut self.page {
            page.rows.retain(removed);
        }
        self.more.retain(removed);
        self.advance_observation();
    }

    pub fn draft_edited(&mut self) {
        self.dirty = true;
    }

    pub fn handle(&mut self, event: JobsEvent, now: DateTime<Utc>) -> JobsEffect {
        match event {
            JobsEvent::Apply | JobsEvent::Clear if !self.connected() => {
                self.status = JobsLoad::Failed;
                JobsEffect {
                    read: None,
                    clear_selection: true,
                }
            }
            JobsEvent::Apply | JobsEvent::Clear => {
                if matches!(event, JobsEvent::Clear) {
                    // Registration fixes the workstation scope independently of filters.
                    self.draft = JobsDraft::default();
                }
                self.reset();
                let query = self.first_query(now);
                let read = match query {
                    Ok(query) => {
                        self.applied = Some(query.clone());
                        self.dirty = false;
                        self.begin_ticket(query, true, false)
                    }
                    Err(message) => {
                        self.status = JobsLoad::Failed;
                        self.message = Some(message);
                        None
                    }
                };
                JobsEffect {
                    read,
                    clear_selection: true,
                }
            }
            JobsEvent::More if self.can_load_more() => {
                // A tail fetch keeps every row, the selection and the scroll position.
                let read = self
                    .tail_cursor
                    .clone()
                    .and_then(|cursor| self.begin_tail(cursor));
                JobsEffect {
                    read,
                    clear_selection: false,
                }
            }
            JobsEvent::Poll
                if self.connected() && !self.busy() && self.status != JobsLoad::RestartRequired =>
            {
                if self.page.is_none() {
                    let query = self.first_query(now);
                    let read = match query {
                        Ok(query) => {
                            self.applied = Some(query.clone());
                            self.dirty = false;
                            // Keep a settled failure visible while the retry is in flight.
                            self.begin_ticket(query, self.status != JobsLoad::Failed, false)
                        }
                        Err(message) => {
                            self.status = JobsLoad::Failed;
                            self.message = Some(message);
                            None
                        }
                    };
                    JobsEffect {
                        read,
                        clear_selection: false,
                    }
                } else {
                    let query = self.applied.clone().or_else(|| self.first_query(now).ok());
                    let read = query.and_then(|q| self.begin_ticket(q, false, true));
                    JobsEffect {
                        read,
                        clear_selection: false,
                    }
                }
            }
            _ => JobsEffect::default(),
        }
    }

    /// Request the newest scoped Active preview through this controller's own read fence.
    pub(crate) fn begin_active_preview(&mut self) -> Option<JobsTicket> {
        if self.busy() {
            return None;
        }
        let query = JobsQuery {
            limit: Some(ACTIVE_PREVIEW_LIMIT),
            status: Some(JobsStatusFilter::Active),
            ..Default::default()
        };
        let retained = self.page.is_some();
        self.begin_ticket(query, !retained, retained)
    }

    fn first_query(&self, now: DateTime<Utc>) -> Result<JobsQuery, String> {
        let field = |edit: &TextEdit| -> Result<Option<String>, String> {
            let value = edit.text.trim();
            if edit.text.len() > 256 || edit.text.chars().any(char::is_control) {
                return Err(
                    "Filters must be at most 256 bytes and contain no control characters.".into(),
                );
            }
            Ok((!value.is_empty()).then(|| value.to_owned()))
        };
        let since = match self.draft.time {
            JobsTime::Available => None,
            JobsTime::Hour => Some(now - Duration::hours(1)),
            JobsTime::Day => Some(now - Duration::hours(24)),
        }
        .map(|time| time.to_rfc3339_opts(SecondsFormat::Secs, true));
        Ok(JobsQuery {
            limit: Some(PAGE_SIZE),
            status: Some(self.draft.status),
            app: field(&self.draft.app)?,
            operation: field(&self.draft.operation)?,
            kind: field(&self.draft.kind)?,
            correlation_id: field(&self.draft.correlation_id)?,
            text: field(&self.draft.text)?,
            since,
            ..Default::default()
        })
    }

    fn begin_tail(&mut self, cursor: String) -> Option<JobsTicket> {
        let mut ticket = self.begin_ticket(
            JobsQuery {
                cursor: Some(cursor),
                ..Default::default()
            },
            false,
            false,
        )?;
        ticket.is_tail = true;
        self.active = Some(ticket.clone());
        self.tail_error = None;
        Some(ticket)
    }

    fn begin_ticket(
        &mut self,
        query: JobsQuery,
        clear_page: bool,
        is_poll: bool,
    ) -> Option<JobsTicket> {
        let binding = self.binding.clone()?;
        self.request = None;
        self.sequence = self.sequence.wrapping_add(1);
        let ticket = JobsTicket {
            binding,
            query,
            generation: self.generation,
            sequence: self.sequence,
            is_poll,
            is_tail: false,
        };
        self.active = Some(ticket.clone());
        if clear_page {
            self.page = None;
            self.message = None;
            self.status = JobsLoad::Loading;
        }
        Some(ticket)
    }

    /// Ignore stale completions without changing a newer query or context.
    pub fn complete(&mut self, ticket: &JobsTicket, result: Result<JobsPage, ClientError>) -> bool {
        if self.binding.as_ref() != Some(&ticket.binding)
            || self.generation != ticket.generation
            || self
                .active
                .as_ref()
                .is_none_or(|active| active.sequence != ticket.sequence)
        {
            return false;
        }
        self.active = None;
        self.request = None;
        match result {
            Ok(page) if self.valid_page(&page, ticket) && ticket.is_tail => {
                // Append at the tail; the head page and its totals stay as observed.
                let room = MAX_ROWS.saturating_sub(self.row_count());
                if room > 0 {
                    let mut seen: std::collections::HashSet<String> = self
                        .page
                        .iter()
                        .flat_map(|head| head.rows.iter())
                        .chain(self.more.iter())
                        .map(|row| row.id.clone())
                        .collect();
                    let mut added = 0;
                    for row in page.rows {
                        if added >= room {
                            break;
                        }
                        if seen.insert(row.id.clone()) {
                            self.more.push(row);
                            added += 1;
                        }
                    }
                }
                self.tail_cursor = page.next_cursor;
                self.tail_pages += 1;
                self.tail_error = None;
                self.advance_observation();
            }
            Ok(mut page) if self.valid_page(&page, ticket) => {
                // Ignore an older poll observation so newer head state is never regressed.
                if ticket.is_poll
                    && self.page.as_ref().is_some_and(|current| {
                        observed_older_than(&page.observed_at, &current.observed_at)
                    })
                {
                    return false;
                }
                dedup_rows_in_place(&mut page.rows);
                // A head refresh keeps appended rows and reconciles overlapping IDs without
                // resetting the tail cursor. Before any tail exists it also refreshes the cursor.
                if self.tail_pages == 0 {
                    self.tail_cursor = page.next_cursor.clone();
                }
                if !self.more.is_empty() {
                    let head_ids: std::collections::HashSet<&str> =
                        page.rows.iter().map(|row| row.id.as_str()).collect();
                    self.more.retain(|row| !head_ids.contains(row.id.as_str()));
                    self.more.truncate(MAX_ROWS.saturating_sub(page.rows.len()));
                }
                self.page = Some(page);
                self.status = JobsLoad::Ready;
                self.message = None;
                self.advance_observation();
            }
            Ok(_) => {
                self.reset();
                self.status = JobsLoad::Failed;
                self.message =
                    Some("The gateway returned an invalid or different scoped Jobs page.".into());
            }
            Err(error)
                if ticket.is_tail && !matches!(error, ClientError::Status(401 | 403 | 409)) =>
            {
                self.tail_error = Some(error.to_string());
            }
            Err(error)
                if ticket.is_poll
                    && self.page.is_some()
                    && !matches!(error, ClientError::Status(401 | 403 | 409)) =>
            {
                self.status = JobsLoad::Ready;
                self.message = Some(error.to_string());
            }
            Err(error) => {
                self.reset();
                self.status = match error {
                    ClientError::Status(409) => JobsLoad::RestartRequired,
                    _ => JobsLoad::Failed,
                };
                if matches!(error, ClientError::Status(401 | 403)) {
                    self.blocked_binding = self.binding.take();
                    self.message =
                        Some("Jobs access changed. Reconnect with current credentials.".into());
                } else if self.status == JobsLoad::RestartRequired {
                    self.message = Some("This Jobs page expired or its scope changed.".into());
                } else {
                    self.message = Some(error.to_string());
                }
            }
        }
        true
    }

    fn valid_page(&self, page: &JobsPage, ticket: &JobsTicket) -> bool {
        let context = &ticket.binding.context;
        let limit = ticket.query.limit.unwrap_or(PAGE_SIZE);
        page.activity_scope.deployment_id == context.deployment_id
            && page.activity_scope.workstation_id == context.workstation_id
            && page.activity_scope.scope_revision == context.scope_revision
            && page.rows.len() <= usize::from(limit)
            && page.apps.len() <= 32
            && page.dashboard_counts_scope == "unfiltered_top_level_workstation_activity"
            && cursor_valid(&page.page_cursor)
            && page.next_cursor.as_deref().is_none_or(cursor_valid)
            && page.has_more == page.next_cursor.is_some()
            && DateTime::parse_from_rfc3339(&page.observed_at).is_ok()
            && page.rows.iter().all(|row| {
                (!matches!(ticket.query.status, Some(JobsStatusFilter::Active))
                    || crate::backend::job_is_active(&row.state))
                    && row.private_details_available != row.status_only
                    && (!(row.can_cancel
                        || row.can_retry
                        || row.can_stop
                        || row.can_resume
                        || row.can_delete)
                        || row.private_details_available && row.activity_actions_available)
                    && (!row.status_only
                        || row.title.is_empty()
                            && row.error_summary.is_empty()
                            && row.phase.is_empty()
                            && row.progress_done.is_none()
                            && row.progress_total.is_none()
                            && !row.activity_actions_available)
            })
    }

    fn reset(&mut self) {
        self.cancel_reads();
        self.advance_observation();
        self.page = None;
        self.more.clear();
        self.tail_cursor = None;
        self.tail_pages = 0;
        self.tail_error = None;
        self.applied = None;
        self.status = JobsLoad::Idle;
        self.message = None;
    }

    fn advance_observation(&mut self) {
        self.observation_revision = self.observation_revision.wrapping_add(1);
    }
}

fn dedup_rows_in_place(rows: &mut Vec<ActivityJob>) {
    if rows.len() <= 1 {
        return;
    }
    let mut seen = std::collections::HashSet::with_capacity(rows.len());
    rows.retain(|row| seen.insert(row.id.clone()));
}

fn observed_older_than(candidate: &str, current: &str) -> bool {
    DateTime::parse_from_rfc3339(candidate)
        .ok()
        .zip(DateTime::parse_from_rfc3339(current).ok())
        .is_some_and(|(candidate, current)| candidate < current)
}

fn cursor_valid(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Use the shared origin-bound SDK and only the ticket's registered proof.
pub async fn read(client: &Client, ticket: &JobsTicket) -> Result<JobsPage, ClientError> {
    client
        .with_registered_context(&ticket.binding.context)?
        .get_with_query("/api/v1/jobs", &ticket.query)
        .await
}

#[cfg(test)]
#[path = "jobs_query_tests.rs"]
mod tests;

#[cfg(test)]
mod dedup_tests {
    use fleetworks_contracts::connect::RegistrationReceipt;
    use fleetworks_contracts::context::ActivityScope;
    use fleetworks_contracts::context::RegisteredContext;

    use super::*;

    fn test_now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-12T12:00:00Z")
            .expect("fixed fixture clock")
            .with_timezone(&Utc)
    }

    fn test_binding() -> JobsBinding {
        let receipt = RegistrationReceipt::new(
            "fixture-deployment".into(),
            "fixture-node-dedup".into(),
            "fixture-registration-dedup".into(),
            Some("192.0.2.42".parse().expect("synthetic IP")),
            1,
        );
        JobsBinding {
            context: RegisteredContext::new(
                receipt,
                1,
                1,
                "fixture-config".into(),
                "fixture-access".into(),
            )
            .expect("synthetic registered context"),
            connection_epoch: 1,
            origin_revision: 1,
        }
    }

    fn test_row(id: &str, state: &str) -> ActivityJob {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "app": "tools",
            "operation": "manual_tool",
            "title": format!("Job {id}"),
            "state": state,
            "phase": state,
            "progress_done": null,
            "progress_total": null,
            "error_summary": "",
            "private_details_available": true,
            "activity_actions_available": false,
            "status_only": false
        }))
        .expect("synthetic activity row")
    }

    fn test_page(
        binding: &JobsBinding,
        number: usize,
        rows: Vec<ActivityJob>,
        next: Option<usize>,
        observed_at: &str,
    ) -> JobsPage {
        JobsPage {
            rows,
            activity_scope: ActivityScope::for_workstation(&binding.context),
            relation_counts_available: false,
            activity_actions_available: false,
            counts: None,
            dashboard_counts_scope: "unfiltered_top_level_workstation_activity".into(),
            matched_total: None,
            observed_at: observed_at.into(),
            apps: vec!["tools".into()],
            apps_complete: false,
            has_more: next.is_some(),
            page_cursor: format!("{number:064x}"),
            next_cursor: next.map(|value| format!("{value:064x}")),
        }
    }

    #[test]
    fn head_and_tail_dedup_on_mutation_preserves_first_seen_order_and_bound() {
        let mut jobs = JobsQueryState::default();
        let binding = test_binding();
        jobs.bind(Some(binding.clone()), true);

        let head = jobs
            .handle(JobsEvent::Apply, test_now())
            .read
            .expect("head");
        let head_rows = vec![
            test_row("job-a", "running"),
            test_row("job-b", "queued"),
            test_row("job-a", "completed"),
        ];
        assert!(jobs.complete(
            &head,
            Ok(test_page(
                &binding,
                1,
                head_rows,
                Some(2),
                "2026-11-12T12:00:00Z"
            ))
        ));
        assert_eq!(jobs.row_count(), 2);
        let ids: Vec<(&str, &str)> = jobs
            .iter_rows()
            .map(|row| (row.id.as_str(), row.state.as_str()))
            .collect();
        assert_eq!(ids, vec![("job-a", "running"), ("job-b", "queued")]);

        // Tail repeats head rows and duplicates within itself.
        let tail = jobs.handle(JobsEvent::More, test_now()).read.expect("tail");
        let tail_rows = vec![
            test_row("job-b", "completed"),
            test_row("job-c", "queued"),
            test_row("job-d", "failed"),
            test_row("job-c", "running"),
        ];
        assert!(jobs.complete(
            &tail,
            Ok(test_page(
                &binding,
                2,
                tail_rows,
                Some(3),
                "2026-11-12T12:00:05Z"
            ))
        ));
        assert_eq!(jobs.row_count(), 4);
        let ids: Vec<&str> = jobs.iter_rows().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, vec!["job-a", "job-b", "job-c", "job-d"]);

        // Head poll moves job-c into head and drops it from more while preserving job-d.
        let poll = jobs.handle(JobsEvent::Poll, test_now()).read.expect("poll");
        let refreshed = vec![
            test_row("job-x", "running"),
            test_row("job-c", "completed"),
            test_row("job-x", "queued"),
        ];
        assert!(jobs.complete(
            &poll,
            Ok(test_page(
                &binding,
                1,
                refreshed,
                Some(9),
                "2026-11-12T12:00:10Z"
            ))
        ));
        assert_eq!(jobs.row_count(), 3);
        let ids: Vec<(&str, &str)> = jobs
            .iter_rows()
            .map(|row| (row.id.as_str(), row.state.as_str()))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("job-x", "running"),
                ("job-c", "completed"),
                ("job-d", "failed"),
            ]
        );

        let updated = test_row("job-d", "completed");
        jobs.update_row(&updated);
        assert_eq!(
            jobs.iter_rows()
                .map(|row| (row.id.as_str(), row.state.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("job-x", "running"),
                ("job-c", "completed"),
                ("job-d", "completed"),
            ]
        );

        jobs.remove_deleted_job("job-c");
        assert_eq!(jobs.row_count(), 2);
        assert_eq!(
            jobs.iter_rows()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            vec!["job-x", "job-d"]
        );
    }

    #[test]
    fn tail_append_skips_duplicates_before_taking_remaining_room() {
        let mut jobs = JobsQueryState::default();
        let binding = test_binding();
        jobs.bind(Some(binding.clone()), true);

        let first = jobs
            .handle(JobsEvent::Apply, test_now())
            .read
            .expect("first");
        let head_rows: Vec<ActivityJob> = (0..usize::from(PAGE_SIZE))
            .map(|idx| test_row(&format!("head-{idx}"), "completed"))
            .collect();
        assert!(jobs.complete(
            &first,
            Ok(test_page(
                &binding,
                1,
                head_rows,
                Some(2),
                "2026-11-12T12:00:00Z"
            ))
        ));

        // Fill up to MAX_ROWS - 1 (499 rows).
        let pages = MAX_ROWS / usize::from(PAGE_SIZE);
        for number in 2..=pages {
            let tail = jobs.handle(JobsEvent::More, test_now()).read.expect("tail");
            let count = if number == pages {
                usize::from(PAGE_SIZE) - 1
            } else {
                usize::from(PAGE_SIZE)
            };
            let rows = (0..count)
                .map(|idx| test_row(&format!("tail-{number}-{idx}"), "completed"))
                .collect();
            assert!(jobs.complete(
                &tail,
                Ok(test_page(
                    &binding,
                    number,
                    rows,
                    Some(number + 1),
                    "2026-11-12T12:00:00Z"
                ))
            ));
        }
        assert_eq!(jobs.row_count(), MAX_ROWS - 1);

        // Next tail page starts with a duplicate head row, followed by a new row;
        // room == 1 must skip the duplicate and take the new row.
        let last = jobs.handle(JobsEvent::More, test_now()).read.expect("last");
        let tail_rows = vec![
            test_row("head-0", "completed"),
            test_row("tail-final-unique", "completed"),
            test_row("tail-overflow", "completed"),
        ];
        assert!(jobs.complete(
            &last,
            Ok(test_page(
                &binding,
                pages + 1,
                tail_rows,
                Some(pages + 2),
                "2026-11-12T12:00:00Z"
            ))
        ));
        assert_eq!(jobs.row_count(), MAX_ROWS);
        let rows = jobs.rows();
        assert_eq!(rows.len(), MAX_ROWS);
        assert_eq!(
            rows.last().map(|r| r.id.as_str()),
            Some("tail-final-unique")
        );
    }

    #[test]
    fn head_poll_growth_truncates_more_within_max_rows_with_no_phantom_rows() {
        let mut jobs = JobsQueryState::default();
        let binding = test_binding();
        jobs.bind(Some(binding.clone()), true);

        let first = jobs
            .handle(JobsEvent::Apply, test_now())
            .read
            .expect("first");
        let head_rows: Vec<ActivityJob> = (0..25)
            .map(|idx| test_row(&format!("initial-head-{idx}"), "completed"))
            .collect();
        assert!(jobs.complete(
            &first,
            Ok(test_page(
                &binding,
                1,
                head_rows,
                Some(2),
                "2026-11-12T12:00:00Z"
            ))
        ));

        // Append 475 unique tail rows (9 pages of 50 + 1 page of 25) to reach MAX_ROWS (500).
        for number in 2..=11 {
            let tail = jobs.handle(JobsEvent::More, test_now()).read.expect("tail");
            let count = if number == 11 {
                25
            } else {
                usize::from(PAGE_SIZE)
            };
            let rows = (0..count)
                .map(|idx| test_row(&format!("tail-{number}-{idx}"), "completed"))
                .collect();
            assert!(jobs.complete(
                &tail,
                Ok(test_page(
                    &binding,
                    number,
                    rows,
                    Some(number + 1),
                    "2026-11-12T12:00:00Z"
                ))
            ));
        }
        assert_eq!(jobs.row_count(), MAX_ROWS);
        assert_eq!(jobs.more.len(), MAX_ROWS - 25);
        assert!(jobs.find_row("tail-11-24").is_some());

        // Head poll grows from 25 to 50 new rows; `more` must truncate from 475 to 450.
        let poll = jobs.handle(JobsEvent::Poll, test_now()).read.expect("poll");
        let grown_head: Vec<ActivityJob> = (0..usize::from(PAGE_SIZE))
            .map(|idx| test_row(&format!("poll-head-{idx}"), "running"))
            .collect();
        assert!(jobs.complete(
            &poll,
            Ok(test_page(
                &binding,
                1,
                grown_head,
                Some(99),
                "2026-11-12T12:00:10Z"
            ))
        ));

        assert_eq!(jobs.row_count(), MAX_ROWS);
        assert_eq!(jobs.more.len(), MAX_ROWS - usize::from(PAGE_SIZE));
        assert!(jobs.find_row("poll-head-0").is_some());
        assert!(jobs.find_row("tail-10-49").is_some());
        assert!(
            jobs.find_row("tail-11-0").is_none(),
            "overflow tail rows pushed past MAX_ROWS must be truncated"
        );
        assert!(jobs.find_row("tail-11-24").is_none());

        // Updating or removing a truncated ID must not observe or resurrect phantom entries.
        let before_rev = jobs.observation_revision();
        jobs.update_row(&test_row("tail-11-24", "failed"));
        assert_eq!(jobs.observation_revision(), before_rev);
        assert!(jobs.find_row("tail-11-24").is_none());
        assert_eq!(jobs.row_count(), MAX_ROWS);
    }
}
