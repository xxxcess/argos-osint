//! Bounded, read-only observations on the Workstation Status page.

use std::cell::Cell;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use chrono::DateTime;
use chrono::Local;
use chrono::Utc;
use fleetworks_contracts::chat::QaTurnStage;
use fleetworks_contracts::chat::QaTurnState;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::readiness::ReadinessCheckId;
use rune::El;
use rune::Icon;
use rune::Key;
use rune::Mods;
use rune::ScrollSpec;
use rune::TextEdit;
use rune::Tx;
use rune_kit::Kit;
use rune_kit::TextInput;

use crate::accessibility::ViewPreferences;
use crate::app::Load;
use crate::backend::ActivityJob;
use crate::icons;
use crate::inbox;
use crate::jobs_query::JobsQueryState;
use crate::jobs_query::ACTIVE_PREVIEW_LIMIT;
use crate::material;
use crate::theme;
use crate::theme::StatusTone;
use crate::ui_components::ActionButton;
use crate::State;

const PANEL: &str = "workstation-activity";
const FEED_SCROLL: &str = "workstation-activity-scroll";
const SHOW_OLDER: &str = "workstation-activity-show-older";
const LIVE_TOLERANCE: f32 = 1.0;
const SEARCH_LIMIT: usize = 256;
const EVENT_TIME_FORMAT: &str = "%-I:%M %p";
const PAGE_SIZE: usize = 5;
const ROW_HEIGHT: f32 = 40.0;
const ROW_GAP: f32 = 1.0;
const FEED_MAX_HEIGHT: f32 = PAGE_SIZE as f32 * ROW_HEIGHT + (PAGE_SIZE - 1) as f32 * ROW_GAP;

#[derive(Clone, Debug, Eq, PartialEq)]
enum Source {
    Connection,
    Health(ReadinessCheckId),
    Job { id: String, tool: bool },
    Assistant(String),
}

impl Source {
    fn label(&self) -> &'static str {
        match self {
            Self::Connection => "Connection",
            Self::Health(_) => "Health",
            Self::Job { tool: false, .. } => "Jobs",
            Self::Job { tool: true, .. } => "Tools",
            Self::Assistant(_) => "Assistant",
        }
    }

    fn icon(&self) -> &'static Icon {
        match self {
            Self::Connection => &icons::CONNECT,
            Self::Health(_) => &icons::SHIELD_CHECK,
            Self::Job { tool: false, .. } => &icons::JOBS,
            Self::Job { tool: true, .. } => &icons::TOOLS,
            Self::Assistant(_) => &icons::ASSISTANT,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Health,
    Jobs,
    Assistant,
    Tools,
}

impl Filter {
    const ALL: [Self; 5] = [
        Self::All,
        Self::Health,
        Self::Jobs,
        Self::Assistant,
        Self::Tools,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::All => "workstation-activity-all",
            Self::Health => "workstation-activity-health",
            Self::Jobs => "workstation-activity-jobs",
            Self::Assistant => "workstation-activity-assistant",
            Self::Tools => "workstation-activity-tools",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Health => "Health",
            Self::Jobs => "Jobs",
            Self::Assistant => "Assistant",
            Self::Tools => "Tools",
        }
    }

    fn includes(self, source: &Source) -> bool {
        match self {
            Self::All => true,
            Self::Health => matches!(source, Source::Health(_)),
            Self::Jobs => matches!(source, Source::Job { .. }),
            Self::Assistant => matches!(source, Source::Assistant(_)),
            Self::Tools => matches!(source, Source::Job { tool: true, .. }),
        }
    }
}

struct Event {
    sequence: u64,
    source: Source,
    title: String,
    detail: String,
    at: DateTime<Utc>,
    tone: StatusTone,
}

impl Event {
    fn age_label(&self, observed_second: i64) -> String {
        inbox::age_label(observed_second as f64, self.at.timestamp() as f64)
    }

    fn matches(&self, filter: Filter, query: &str) -> bool {
        filter.includes(&self.source)
            && (query.is_empty()
                || [
                    self.title.as_str(),
                    self.detail.as_str(),
                    self.source.label(),
                ]
                .iter()
                .any(|text| text.to_lowercase().contains(query)))
    }
}

struct Scope {
    origin: u64,
    connection: u64,
    context: Option<RegisteredContext>,
    jobs: bool,
    assistant: bool,
    health: bool,
}

impl Scope {
    fn authority_matches(&self, state: &State) -> bool {
        self.origin == state.origin_revision()
            && self.connection == state.connection.epoch
            && self.context.as_ref() == state.registration.context.as_ref()
    }

    fn matches(&self, state: &State) -> bool {
        self.authority_matches(state)
            && self.jobs == can_read_jobs(state)
            && self.assistant == can_read_assistant(state)
            && self.health == state.permission(Permission::ReadBackend)
    }
}

fn can_read_jobs(state: &State) -> bool {
    state.permission(Permission::ReadWorkstationActivity)
        && state.registration.context.as_ref().is_some_and(|context| {
            [&state.scoped_jobs, &state.workstation_status.active_jobs]
                .iter()
                .all(|query| {
                    !query.access_rejected(context, state.connection.epoch, state.origin_revision())
                })
        })
}

fn can_read_assistant(state: &State) -> bool {
    can_read_jobs(state) && state.supports_inbox_qa()
}

#[derive(Clone, Copy)]
struct FeedScroll {
    offset: f32,
    max_offset: f32,
    visible_limit: usize,
}

#[derive(Default)]
pub(crate) struct ActivityState {
    scope: Option<Scope>,
    events: VecDeque<Event>,
    pending: VecDeque<Event>,
    pending_truncated: bool,
    sequence: u64,
    observed_second: Option<i64>,
    inbox_watermark: u64,
    assistant_cursors: HashMap<String, u64>,
    assistant_order: VecDeque<String>,
    jobs: JobObservations,
    filter: Filter,
    query: TextEdit,
    expanded: Option<u64>,
    older_pages: usize,
    scroll: Rc<Cell<Option<FeedScroll>>>,
}

impl ActivityState {
    pub(crate) fn loaded_count(&self, state: &State) -> usize {
        if self
            .scope
            .as_ref()
            .is_some_and(|scope| scope.matches(state))
        {
            self.events.len()
        } else {
            0
        }
    }

    pub(crate) fn restore_scroll(&self, tx: &mut Tx) {
        if let Some(scroll) = self.scroll.get() {
            tx.scroll_to_y(FEED_SCROLL, scroll.offset);
        }
    }

    fn visible_limit(&self) -> usize {
        (self.older_pages + 1) * PAGE_SIZE
    }

    fn show_older(&mut self, visible_limit: usize) -> bool {
        if self.visible_limit() != visible_limit || visible_limit >= inbox::MAX_ITEMS {
            return false;
        }
        self.older_pages += 1;
        true
    }

    fn push(
        &mut self,
        source: Source,
        title: impl Into<String>,
        detail: impl Into<String>,
        at: DateTime<Utc>,
        tone: StatusTone,
    ) {
        self.sequence += 1;
        let event = Event {
            sequence: self.sequence,
            source,
            title: title.into(),
            detail: detail.into(),
            at,
            tone,
        };
        // Keep the entire reading window in place until the user returns to live.
        // The visible and waiting windows each share the Inbox's retention cap.
        if self
            .scroll
            .get()
            .is_some_and(|at| at.offset > LIVE_TOLERANCE)
            || !self.pending.is_empty()
        {
            if self.pending.len() == inbox::MAX_ITEMS {
                self.pending.pop_front();
                self.pending_truncated = true;
            }
            self.pending.push_back(event);
        } else {
            self.append_visible(event);
        }
    }

    fn append_visible(&mut self, event: Event) {
        if self.events.len() == inbox::MAX_ITEMS {
            let dropped = self.events.pop_front().expect("retained window is full");
            if self.expanded == Some(dropped.sequence) {
                self.expanded = None;
            }
        }
        self.events.push_back(event);
    }

    fn return_to_live(&mut self, tx: &mut Tx) {
        while let Some(event) = self.pending.pop_front() {
            self.append_visible(event);
        }
        self.pending_truncated = false;
        self.older_pages = 0;
        self.scroll.set(None);
        tx.scroll_to_y(FEED_SCROLL, 0.0);
    }

    fn observe_assistant(
        &mut self,
        turn_id: String,
        cursor: u64,
        state: QaTurnState,
        stage: Option<QaTurnStage>,
        at: DateTime<Utc>,
    ) {
        if self
            .assistant_cursors
            .get(&turn_id)
            .is_some_and(|seen| cursor <= *seen)
        {
            return;
        }
        if self
            .assistant_cursors
            .insert(turn_id.clone(), cursor)
            .is_none()
        {
            self.assistant_order.push_back(turn_id.clone());
            if self.assistant_order.len() > inbox::MAX_ITEMS {
                if let Some(id) = self.assistant_order.pop_front() {
                    self.assistant_cursors.remove(&id);
                }
            }
        }

        let (title, detail, tone) = match state {
            QaTurnState::Queued => (
                "Assistant reply queued",
                "Waiting for the backend to start.",
                StatusTone::Cyan,
            ),
            QaTurnState::Running => match stage {
                Some(QaTurnStage::Thinking) => (
                    "Assistant is thinking",
                    "Preparing a response from workstation evidence.",
                    StatusTone::Cyan,
                ),
                Some(QaTurnStage::Writing) => (
                    "Assistant is writing",
                    "Drafting a reply from the provided context.",
                    StatusTone::Cyan,
                ),
                _ => (
                    "Assistant is working",
                    "The backend has started the reply.",
                    StatusTone::Cyan,
                ),
            },
            QaTurnState::Answered => (
                "Assistant replied",
                "The backend finished the reply.",
                StatusTone::Ok,
            ),
            QaTurnState::InsufficientContext => (
                "Assistant could not answer",
                "This question could not be answered with the available context.",
                StatusTone::Warn,
            ),
            QaTurnState::Failed => (
                "Assistant reply interrupted",
                "The backend recorded a reply failure.",
                StatusTone::Err,
            ),
            QaTurnState::Canceled => (
                "Assistant reply stopped",
                "The backend confirmed cancellation.",
                StatusTone::Warn,
            ),
            _ => return,
        };
        self.push(Source::Assistant(turn_id), title, detail, at, tone);
    }

    fn observe_jobs(
        &mut self,
        query: &JobsQueryState,
        preview: bool,
        at: DateTime<Utc>,
        cloud: &mut crate::cloud::Cloud,
        clock: f64,
    ) {
        let revision = query.observation_revision();
        let seen_revision = if preview {
            &mut self.jobs.preview_revision
        } else {
            &mut self.jobs.jobs_revision
        };
        if seen_revision.replace(revision) == Some(revision) {
            return;
        }
        let read_at = query
            .page
            .as_ref()
            .and_then(|page| parse_time(&page.observed_at));
        let preview_limit = usize::from(ACTIVE_PREVIEW_LIMIT);
        let limit = if preview {
            preview_limit
        } else {
            inbox::MAX_TRACKED_JOBS - preview_limit
        };
        for row in query.iter_rows().take(limit) {
            if let Some((source, title, detail, tone)) = self.jobs.observe(row, read_at) {
                use crate::cloud::Signal;
                let (signal, label) = match row.state.as_str() {
                    "running" | "active" => (Signal::Process, "Job running"),
                    "queued" | "pending" | "waiting" | "paused" => (Signal::Waiting, "Job waiting"),
                    "completed" | "succeeded" => (Signal::Verified, "Job completed"),
                    "failed" => (Signal::Critical, "Job failed"),
                    "retry_scheduled" => (Signal::Waiting, "Retry scheduled"),
                    "partial" => (Signal::Warning, "Job partially completed"),
                    "reconciling" => (Signal::Process, "Reconciling job"),
                    _ => (Signal::Warning, "Job stopped"),
                };
                cloud.record(crate::cloud::Source::Jobs, signal, label, 1, clock);
                self.push(source, title, detail, at, tone);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct JobReading {
    state: &'static str,
    terminal: bool,
    transition: Option<DateTime<Utc>>,
    read_at: Option<DateTime<Utc>>,
}

#[derive(Default)]
struct JobObservations {
    jobs_revision: Option<u64>,
    preview_revision: Option<u64>,
    seen: HashMap<String, JobReading>,
    order: VecDeque<String>,
}

impl JobObservations {
    fn observe(
        &mut self,
        row: &ActivityJob,
        read_at: Option<DateTime<Utc>>,
    ) -> Option<(Source, String, String, StatusTone)> {
        let (state, terminal, tone) = match row.state.as_str() {
            "queued" | "pending" | "waiting" => ("queued", false, StatusTone::Cyan),
            "running" | "active" => ("running", false, StatusTone::Cyan),
            "retry_scheduled" => ("scheduled to retry", false, StatusTone::Warn),
            "reconciling" => ("reconciling", false, StatusTone::Warn),
            "paused" => ("paused", false, StatusTone::Warn),
            "completed" | "succeeded" => ("completed", true, StatusTone::Ok),
            "failed" => ("failed", true, StatusTone::Err),
            "partial" => ("partially completed", true, StatusTone::Warn),
            "cancelled" | "canceled" => ("cancelled", true, StatusTone::Warn),
            "stopped" => ("stopped", true, StatusTone::Warn),
            "superseded" => ("superseded", true, StatusTone::Neutral),
            _ => return None,
        };
        if row.id.is_empty() || row.id.len() > 512 || row.id.chars().any(char::is_control) {
            return None;
        }
        let transition = parse_time(if terminal {
            &row.finished_at
        } else {
            &row.active_since
        });
        let previous = self.seen.get(&row.id).copied();
        if let Some(previous) = previous {
            let newer_transition = transition.is_some() && transition > previous.transition;
            let older_transition = transition
                .zip(previous.transition)
                .is_some_and(|(new, old)| new < old);
            let older_snapshot = read_at
                .zip(previous.read_at)
                .is_some_and(|(new, old)| new < old);
            let regressed_to_queue = state == "queued" && previous.state == "running";
            if older_transition
                || (!newer_transition
                    && (older_snapshot || previous.terminal || regressed_to_queue))
            {
                return None;
            }
            if previous.state == state && !newer_transition {
                if read_at > previous.read_at {
                    self.seen.get_mut(&row.id).expect("known job").read_at = read_at;
                }
                return None;
            }
        } else {
            self.order.push_back(row.id.clone());
            if self.order.len() > inbox::MAX_TRACKED_JOBS {
                if let Some(id) = self.order.pop_front() {
                    self.seen.remove(&id);
                }
            }
        }
        self.seen.insert(
            row.id.clone(),
            JobReading {
                state,
                terminal,
                transition: transition.or(previous.and_then(|reading| reading.transition)),
                read_at: read_at.max(previous.and_then(|reading| reading.read_at)),
            },
        );
        // A first page can contain old terminal work. Its presence alone does not establish
        // when this workstation observed a change.
        if previous.is_none() && terminal {
            return None;
        }
        let tool = row.app.eq_ignore_ascii_case("tools");
        let generic = if tool { "Tool job" } else { "Job" };
        let name = if row.status_only {
            generic.to_owned()
        } else {
            // Display known operation names without retaining arguments or private job titles.
            fleetworks_contracts::job_display_name(&row.operation, generic)
        };
        let detail = previous.map_or_else(
            || format!("{name} was first observed as {state}."),
            |old| {
                if old.state == state {
                    format!("{name} reported a new {state} transition.")
                } else {
                    format!("{name} changed from {} to {state}.", old.state)
                }
            },
        );
        Some((
            Source::Job {
                id: row.id.clone(),
                tool,
            },
            format!("{name} {state}"),
            detail,
            tone,
        ))
    }
}

fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.to_utc())
}

pub(crate) fn observe(state: &mut State, tx: &mut Tx) -> bool {
    !state.fixture && observe_at(state, Utc::now(), Some(tx))
}

fn observe_at(state: &mut State, at: DateTime<Utc>, mut tx: Option<&mut Tx>) -> bool {
    let activity_visible = !state.startup.active() && crate::views::shows_workstation_status(state);
    let authority_changed = state
        .workstation_activity
        .scope
        .as_ref()
        .is_some_and(|scope| !scope.authority_matches(state));
    let scope_changed = state
        .workstation_activity
        .scope
        .as_ref()
        .is_none_or(|scope| !scope.matches(state));
    if scope_changed {
        let jobs = can_read_jobs(state);
        if authority_changed {
            state.cloud.clear();
        } else if !jobs {
            state.cloud.clear_jobs();
        }
        let inbox_watermark = state.workstation_activity.inbox_watermark;
        state.workstation_activity = ActivityState {
            scope: Some(Scope {
                origin: state.origin_revision(),
                connection: state.connection.epoch,
                context: state.registration.context.clone(),
                jobs,
                assistant: can_read_assistant(state),
                health: state.permission(Permission::ReadBackend),
            }),
            inbox_watermark,
            ..ActivityState::default()
        };
        if let Some(tx) = tx.as_deref_mut() {
            state.workstation_activity.return_to_live(tx);
        }
    }
    let activity = &state.workstation_activity;
    let assistant: Vec<_> = state
        .workstation_assistant_events()
        .filter(|event| {
            activity.scope.as_ref().is_some_and(|scope| scope.assistant)
                && activity
                    .assistant_cursors
                    .get(&event.turn_id)
                    .is_none_or(|seen| event.cursor > *seen)
        })
        .cloned()
        .collect();

    let activity = &mut state.workstation_activity;
    let previous_sequence = activity.sequence;
    let Some(scope) = &activity.scope else {
        return false;
    };
    let (jobs, health) = (scope.jobs, scope.health);
    let latest_notice = state.inbox.latest_notice_id();
    if latest_notice > activity.inbox_watermark {
        for event in state.inbox.workstation_notices(activity.inbox_watermark) {
            let source = match event.check {
                Some(check) if health && !scope_changed => Source::Health(check),
                Some(_) => continue,
                None => Source::Connection,
            };
            activity.push(source, event.title, event.detail, at, event.tone);
        }
        activity.inbox_watermark = latest_notice;
    }
    if jobs {
        activity.observe_jobs(&state.scoped_jobs, false, at, &mut state.cloud, state.clock);
        activity.observe_jobs(
            &state.workstation_status.active_jobs,
            true,
            at,
            &mut state.cloud,
            state.clock,
        );
    }
    for event in assistant {
        activity.observe_assistant(
            event.turn_id,
            event.cursor,
            event.state,
            event.stage,
            event.observed_at,
        );
    }
    let observed_second = at.timestamp();
    let age_changed = activity
        .observed_second
        .replace(observed_second)
        .is_some_and(|previous| {
            activity_visible
                && previous != observed_second
                && activity
                    .events
                    .iter()
                    .any(|event| event.age_label(previous) != event.age_label(observed_second))
        });
    if let Some(tx) = tx.filter(|_| {
        activity_visible && state.scoped_logs.window_focused && !activity.events.is_empty()
    }) {
        tx.wake_after(Duration::from_secs(1));
    }
    scope_changed || previous_sequence != activity.sequence || age_changed
}

impl State {
    /// Observe fixture snapshots through the same bounded projections used by Status.
    #[doc(hidden)]
    pub fn fixture_observe_workstation_activity(&mut self, time: DateTime<Utc>) {
        if self.fixture {
            self.observe_inbox_snapshot();
            observe_at(self, time, None);
        }
    }
}

// Only project events already visible in this connection's retained window.
// Do not drain queued arrivals or alter the full feed's filter or scroll anchor.
fn recent_events(state: &State) -> Vec<&Event> {
    let activity = &state.workstation_activity;
    if activity.loaded_count(state) == 0 {
        return Vec::new();
    }
    let mut recent: Vec<_> = activity.events.iter().collect();
    recent.sort_unstable_by_key(|event| std::cmp::Reverse((event.at, event.sequence)));
    recent.truncate(3);
    recent
}

pub(crate) fn preview(state: &State, kit: &Kit) -> El {
    let events = recent_events(state);
    if events.is_empty() {
        return crate::views::quiet("No activity to show yet.", kit).wrap();
    }
    rune::col()
        .w_full()
        .gap(6.0)
        .children(events.into_iter().map(|event| {
            rune::row()
                .key(format!("today-recent-{}", event.sequence))
                .center_y()
                .w_full()
                .min_h(28.0)
                .gap(8.0)
                .child(
                    rune::icon(event.source.icon(), 14.0)
                        .color(event.tone.fg())
                        .a11y_hidden(),
                )
                .child(
                    rune::text(event.title.clone())
                        .font(kit.ty.ui)
                        .min_w(0.0)
                        .grow(1.0)
                        .wrap_anywhere(),
                )
                .child(crate::views::quiet(
                    event
                        .at
                        .with_timezone(&Local)
                        .format("%b %-d · %H:%M")
                        .to_string(),
                    kit,
                ))
        }))
}

pub(crate) fn section(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let activity = &state.workstation_activity;
    let current = activity
        .scope
        .as_ref()
        .is_some_and(|scope| scope.matches(state));
    let query = activity.query.text.trim().to_lowercase();
    let mut visible: Vec<_> = activity
        .events
        .iter()
        .rev()
        .filter(|event| current && event.matches(activity.filter, &query))
        .collect();
    visible.sort_unstable_by_key(|event| std::cmp::Reverse((event.at, event.sequence)));
    let visible_limit = activity.visible_limit();
    let next_sequence = visible.get(visible_limit).map(|event| event.sequence);
    let new_count = activity
        .pending
        .iter()
        .filter(|event| current && event.matches(activity.filter, &query))
        .count();
    let title = rune::row()
        .w_full()
        .h(28.0)
        .center_y()
        .gap(8.0)
        .child(
            rune::icon(&icons::JOBS, 16.0)
                .color(theme::hex(theme::TEXT_SECONDARY))
                .a11y_hidden(),
        )
        .child(
            rune::text("Activity")
                .role("heading")
                .font(kit.ty.body_medium)
                .grow(1.0),
        )
        .children((new_count > 0).then(|| {
            let label = if new_count == 1 {
                "1 new event · Return to live".to_owned()
            } else if activity.pending_truncated
                && activity.filter == Filter::All
                && query.is_empty()
            {
                format!("{new_count}+ new events · Return to live")
            } else {
                format!("{new_count} new events · Return to live")
            };
            let return_to_live = |state: &mut State, tx: &mut Tx| {
                state.workstation_activity.return_to_live(tx);
                tx.focus(state.workstation_activity.filter.key(), tx.focus_visible());
            };
            ActionButton::new(label)
                .key("workstation-activity-return-live")
                .finish(material::MetalFinish::ObsidianPill)
                .on_press_tx(return_to_live)
                .build(kit, preferences, None)
                .on_key(move |state: &mut State, event, tx| {
                    if !is_activation(event) {
                        return false;
                    }
                    if !tx.key_repeat() {
                        return_to_live(state, tx);
                    }
                    true
                })
        }));
    let title = title.children(
        next_sequence.map(|sequence| older_button(sequence, visible_limit, preferences, kit)),
    );
    let list = if visible.is_empty() {
        let message = if !current || activity.events.is_empty() {
            "No activity observed yet."
        } else {
            "No matching activity."
        };
        rune::col().child(
            rune::text(message)
                .font(kit.ty.small)
                .color(theme::hex(theme::TEXT_MUTED))
                .wrap(),
        )
    } else {
        let mut rows = rune::col().w_full().gap(ROW_GAP);
        for event in visible.iter().take(visible_limit) {
            let expanded = activity.expanded == Some(event.sequence);
            rows = rows.child(event_row(event, expanded, activity, preferences, kit));
        }
        rows
    };
    let (health_failed, jobs_failed) = (
        state.connected()
            && state.permission(Permission::ReadBackend)
            && (state.readiness_error.is_some() || matches!(state.readiness, Load::Failed(_))),
        can_read_jobs(state) && state.workstation_status.refresh_failed(),
    );
    // Keep a full event reachable even when a short panel also needs a Retry control.
    let list = rune::col()
        .w_full()
        .gap(6.0)
        .children((health_failed || jobs_failed).then(|| {
            let label = if current && !activity.events.is_empty() {
                "Update failed · Showing retained activity"
            } else {
                "Some activity could not be checked"
            };
            let retry = move |state: &mut State| {
                if health_failed && !state.readiness_pending() {
                    state.refresh_readiness();
                }
                if jobs_failed {
                    state.retry_workstation_active_jobs();
                }
            };
            rune::row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(
                    rune::text(label)
                        .role("status")
                        .font(kit.ty.small)
                        .color(StatusTone::Warn.fg())
                        .grow(1.0)
                        .wrap(),
                )
                .child(
                    ActionButton::new("Retry")
                        .key("workstation-activity-retry")
                        .finish(material::MetalFinish::ObsidianPill)
                        .on_press(retry)
                        .build(kit, preferences, None)
                        .on_key(move |state: &mut State, event, tx| {
                            if !is_activation(event) {
                                return false;
                            }
                            if !tx.key_repeat() {
                                retry(state);
                            }
                            true
                        }),
                )
        }))
        .child(list);
    let scroll_position = Rc::clone(&activity.scroll);
    let scroll = rune::col()
        .key(FEED_SCROLL)
        .role("region")
        .label("Activity events")
        .grow(1.0)
        .min_h(0.0)
        .max_h(FEED_MAX_HEIGHT)
        .w_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_anchor()
        .on_scroll_offset(move |position| {
            scroll_position.set(Some(FeedScroll {
                offset: position.offset[1],
                max_offset: position.max[1],
                visible_limit,
            }));
        })
        .child(list);
    let scroll = if next_sequence.is_some() {
        scroll
            .on_at_bottom(move |state: &mut State, at_bottom| {
                let activity = &mut state.workstation_activity;
                // A fitting first page reports its bottom on mount without a scroll.
                if at_bottom
                    && activity.scroll.get().is_some_and(|at| {
                        at.visible_limit == visible_limit && at.offset > LIVE_TOLERANCE
                    })
                {
                    activity.show_older(visible_limit);
                }
            })
            .on_wheel(move |state: &mut State, event, _| {
                let activity = &mut state.workstation_activity;
                event.dy < 0.0
                    && event.dy.abs() >= event.dx.abs()
                    && event.mods == Mods::default()
                    && !event.momentum
                    && activity.scroll.get().is_some_and(|at| {
                        at.visible_limit == visible_limit && at.max_offset <= LIVE_TOLERANCE
                    })
                    && activity.show_older(visible_limit)
            })
    } else {
        scroll
    };
    material::glass_panel(
        rune::col()
            .key(PANEL)
            .on_key(|_: &mut State, event, tx| {
                crate::workstation_status::reveal_panel_on_tab(event, tx, PANEL)
            })
            .w_full()
            .min_h(0.0)
            .radius(12.0)
            .padding(10.0)
            .gap(6.0)
            .child(title)
            .child(toolbar(activity, preferences, kit))
            .child(scroll),
        preferences,
    )
}

fn older_button(
    sequence: u64,
    visible_limit: usize,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let show = move |state: &mut State, tx: &mut Tx| {
        if state.workstation_activity.show_older(visible_limit) {
            let row = format!("workstation-activity-event-{sequence}-toggle");
            tx.scroll_into_view(PANEL);
            tx.scroll_into_view_in(FEED_SCROLL, row.clone());
            tx.focus(row, tx.focus_visible());
        }
    };
    ActionButton::new("Show older events")
        .key(SHOW_OLDER)
        .finish(material::MetalFinish::ObsidianPill)
        .on_press_tx(show)
        .build(kit, preferences, None)
        .on_key(move |state: &mut State, event, tx| {
            if !is_activation(event) {
                return false;
            }
            if !tx.key_repeat() {
                show(state, tx);
            }
            true
        })
}

fn toolbar(activity: &ActivityState, preferences: ViewPreferences, kit: &Kit) -> El {
    let mut filters = rune::row().gap(4.0).role("group").label("Filter activity");
    for filter in Filter::ALL {
        let selected = filter == activity.filter;
        let (ink, fill, edge) = if selected {
            (
                StatusTone::Accent.fg(),
                StatusTone::Accent.bg(),
                StatusTone::Accent.border(),
            )
        } else {
            (
                theme::hex(theme::TEXT_SECONDARY),
                theme::hex(theme::SURFACE_RAISED),
                theme::divider(),
            )
        };
        let select = move |state: &mut State, tx: &mut Tx| {
            state.workstation_activity.filter = filter;
            state.workstation_activity.return_to_live(tx);
        };
        filters = filters.child(
            rune::row()
                .key(filter.key())
                .role("button")
                .label(filter.label())
                .checked(selected)
                .focusable(true)
                .focus_selected(selected)
                .focus_ring(2.0, 2.0, kit.c.border_focus)
                .center()
                .h(26.0)
                .px(9.0)
                .radius(13.0)
                .fill(fill)
                .border(1.0, edge)
                .hover(theme::hex(theme::SURFACE_ELEVATED))
                .on_press_tx(select)
                .on_key(move |state: &mut State, event, tx| {
                    if !is_activation(event) {
                        return false;
                    }
                    if !tx.key_repeat() {
                        select(state, tx);
                    }
                    true
                })
                .child(
                    rune::text(filter.label())
                        .font(kit.ty.small)
                        .color(ink)
                        .a11y_hidden(),
                ),
        );
    }
    let search = TextInput::new(&activity.query)
        .placeholder("Search activity")
        .on_key(|_: &mut State, event, tx| {
            crate::workstation_status::reveal_panel_on_tab(event, tx, PANEL)
        })
        .height(28.0)
        .on_edit(|state: &mut State| &mut state.workstation_activity.query)
        .on_change(|state: &mut State, tx| {
            let query = &mut state.workstation_activity.query;
            if query.text.len() > SEARCH_LIMIT {
                let end = query.text.floor_char_boundary(SEARCH_LIMIT);
                *query = TextEdit::new(&query.text[..end]);
            }
            state.workstation_activity.return_to_live(tx);
        })
        .build(kit)
        .key("workstation-activity-search")
        .min_w(156.0)
        .max_w(260.0)
        .grow(1.0);
    rune::row()
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .justify_between()
        .child(filters)
        .child(material::glass_control(search, preferences))
}

fn is_activation(event: &rune::KeyEvent) -> bool {
    event.mods == Mods::default()
        && (event.key == Key::Enter || matches!(&event.key, Key::Text(text) if text == " "))
}

fn event_row(
    event: &Event,
    expanded: bool,
    activity: &ActivityState,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let sequence = event.sequence;
    let key = format!("workstation-activity-event-{sequence}");
    let toggle = move |state: &mut State, tx: &mut Tx| {
        let activity = &mut state.workstation_activity;
        activity.expanded = (activity.expanded != Some(sequence)).then_some(sequence);
        tx.keep_on_screen(format!("workstation-activity-event-{sequence}-toggle"));
    };
    let local = event.at.with_timezone(&Local);
    let time = local.format(EVENT_TIME_FORMAT).to_string();
    let age = event.age_label(activity.observed_second.unwrap_or(event.at.timestamp()));
    let row = rune::row()
        .key(format!("{key}-toggle"))
        .role("button")
        .label(format!(
            "{}, {}, {} {time}, {age}",
            event.title,
            event.source.label(),
            local.format("%b %-d")
        ))
        .expanded(expanded)
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .w_full()
        .min_h(ROW_HEIGHT)
        .center_y()
        .gap(9.0)
        .px(6.0)
        .py(3.0)
        .radius(8.0)
        .hover(theme::hex(theme::SURFACE_ELEVATED))
        .on_press_tx(toggle)
        .on_key(move |state: &mut State, event, tx| {
            if !is_activation(event) {
                return false;
            }
            if !tx.key_repeat() {
                toggle(state, tx);
            }
            true
        })
        .child(
            rune::col()
                .w(64.0)
                .child(
                    rune::text(time)
                        .key(format!("{key}-time"))
                        .font(kit.ty.mono)
                        .color(theme::hex(theme::TEXT_SECONDARY))
                        .a11y_hidden(),
                )
                .child(
                    rune::text(age)
                        .key(format!("{key}-age"))
                        .font(kit.ty.small)
                        .color(theme::hex(theme::TEXT_MUTED))
                        .a11y_hidden(),
                ),
        )
        .child(
            rune::icon(event.source.icon(), 14.0)
                .color(event.tone.fg())
                .a11y_hidden(),
        )
        .child(
            rune::col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    rune::text(event.title.clone())
                        .font(kit.ty.ui)
                        .wrap()
                        .a11y_hidden(),
                )
                .child(
                    rune::text(event.source.label())
                        .font(kit.ty.small)
                        .color(theme::hex(theme::TEXT_MUTED))
                        .a11y_hidden(),
                ),
        )
        .child(
            rune::icon(
                if expanded {
                    &icons::CHEVRON_DOWN
                } else {
                    &icons::CHEVRON_RIGHT
                },
                13.0,
            )
            .color(theme::hex(theme::TEXT_SECONDARY))
            .a11y_hidden(),
        );
    let body = rune::col().key(key).w_full().child(row);
    if !expanded {
        return body.border_sides([0.0, 0.0, 1.0, 0.0], theme::divider());
    }
    let mut detail = rune::col()
        .w_full()
        .pl(93.0)
        .pr(10.0)
        .pb(8.0)
        .gap(3.0)
        .child(rune::text(event.detail.clone()).font(kit.ty.small).wrap());
    for related in activity
        .events
        .iter()
        .rev()
        .filter(|related| related.sequence != sequence && related.source == event.source)
        .take(3)
    {
        detail = detail.child(
            rune::text(format!(
                "{} · {}",
                related.at.with_timezone(&Local).format(EVENT_TIME_FORMAT),
                related.title
            ))
            .font(kit.ty.small)
            .color(theme::hex(theme::TEXT_MUTED))
            .wrap(),
        );
    }
    let fill = if preferences.matte() {
        event.tone.bg()
    } else {
        event.tone.bg().alpha(0.56)
    };
    body.radius(8.0)
        .fill(fill)
        .border(1.0, event.tone.border())
        .child(detail)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod cloud_scope_tests {
    use super::*;

    fn seed_cloud(state: &mut State) {
        state.cloud.record(
            crate::cloud::Source::Vigil,
            crate::cloud::Signal::Warning,
            "New warnings",
            1,
            1.0,
        );
    }

    #[test]
    fn permission_flips_preserve_cloud_while_authority_changes_clear_it() {
        let mut state = crate::tests::registered_fixture();
        seed_cloud(&mut state);
        assert_eq!(state.cloud.event_count(), 1);

        // Initial scope capture must not wipe previously recorded events.
        observe_at(
            &mut state,
            DateTime::from_timestamp(1_786_800_000, 0).expect("t0"),
            None,
        );
        assert_eq!(state.cloud.event_count(), 1);

        assert!(can_read_jobs(&state));
        state.cloud.record(
            crate::cloud::Source::Jobs,
            crate::cloud::Signal::Verified,
            "Job completed",
            1,
            2.0,
        );

        // A backend permission change preserves both authorized streams.
        state
            .connection
            .capabilities
            .as_mut()
            .expect("capabilities")
            .permissions
            .retain(|p| *p != Permission::ReadBackend);
        observe_at(
            &mut state,
            DateTime::from_timestamp(1_786_800_001, 0).expect("t1"),
            None,
        );
        assert_eq!(state.cloud.event_count(), 2);

        // Losing job access removes only the job stream.
        state
            .connection
            .capabilities
            .as_mut()
            .expect("capabilities")
            .permissions
            .retain(|p| *p != Permission::ReadWorkstationActivity);
        observe_at(
            &mut state,
            DateTime::from_timestamp(1_786_800_002, 0).expect("t2"),
            None,
        );
        assert_eq!(state.cloud.event_count(), 1);
        assert_eq!(state.cloud.event_labels(), vec!["New warnings"]);

        // Origin revision change clears Cloud.
        state.origin_revision = state.origin_revision.wrapping_add(1);
        observe_at(
            &mut state,
            DateTime::from_timestamp(1_786_800_004, 0).expect("t4"),
            None,
        );
        assert_eq!(state.cloud.event_count(), 0);

        // Connection epoch change clears Cloud.
        seed_cloud(&mut state);
        observe_at(
            &mut state,
            DateTime::from_timestamp(1_786_800_005, 0).expect("t5"),
            None,
        );
        state.connection.epoch = state.connection.epoch.wrapping_add(1);
        observe_at(
            &mut state,
            DateTime::from_timestamp(1_786_800_006, 0).expect("t6"),
            None,
        );
        assert_eq!(state.cloud.event_count(), 0);

        // Registered context change clears Cloud.
        seed_cloud(&mut state);
        observe_at(
            &mut state,
            DateTime::from_timestamp(1_786_800_007, 0).expect("t7"),
            None,
        );
        state.registration.context = None;
        observe_at(
            &mut state,
            DateTime::from_timestamp(1_786_800_008, 0).expect("t8"),
            None,
        );
        assert_eq!(state.cloud.event_count(), 0);
    }
}
