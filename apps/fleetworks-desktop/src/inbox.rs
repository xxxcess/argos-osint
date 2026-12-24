//! Native Inbox: a drawer for backend answers and allowlisted workstation notifications.
//!
//! Notification items come from fixed text, job titles and readiness check names. The list
//! resets when the connection authority changes. Started and failed job notices use protected
//! local retention tied to the current registration and access authority.

use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::VecDeque;
use std::rc::Rc;

use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::chat::ChatSourceReference;
use fleetworks_contracts::chat::QaInboxNotificationGroup;
use fleetworks_contracts::chat::QaInboxNotificationSeverity;
use fleetworks_contracts::chat::QaInboxNotificationTopic;
use fleetworks_contracts::chat::QaThreadScope;
use fleetworks_contracts::chat::QA_MAX_INBOX_NOTIFICATION_GROUPS;
use fleetworks_contracts::chat::QA_MAX_INBOX_NOTIFICATION_ITEMS;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::job_display_name;
use fleetworks_contracts::readiness::ReadinessCheckId;
use fleetworks_contracts::readiness::ReadinessState;
use fleetworks_workstation::native::JobNoticeKey;
use rune::Cx;
use rune::El;
use rune::Icon;
use rune::Key;
use rune::KeyEvent;
use rune::TextEdit;
use rune::Tx;
use rune_kit::shell::TOOLBAR_HEIGHT;
use rune_kit::Button;
use rune_kit::ButtonVariant;
use rune_kit::ControlSize;
use rune_kit::IconButton;
use rune_kit::IconButtonVariant;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::backend::job_is_active;
use crate::backend::ActivityJob;
use crate::icons;
use crate::material;
use crate::material::GlassSurface;
use crate::theme;
use crate::theme::StatusTone;
use crate::State;

mod job_history;
mod triage;

pub(crate) use triage::{general_assistant_page, triage_page, TriageFilter};

use job_history::History;

/// Retained items. The oldest is dropped first.
pub(crate) const MAX_ITEMS: usize = QA_MAX_INBOX_NOTIFICATION_ITEMS as usize;
/// Remembered job transitions, so one job transition is recorded once.
const MAX_SEEN_JOB_EVENTS: usize = 200;
/// Bounded map of tracked job states across pagination and filtering.
pub(crate) const MAX_TRACKED_JOBS: usize = 512;
const DAY_SECONDS: f64 = 24.0 * 60.0 * 60.0;
pub(crate) const DRAWER_WIDTH: f32 = 360.0;
pub(crate) const CONTEXT_DOCK_WIDTH: f32 = 288.0;
const ASSISTANT_DOCK_RADIUS: f32 = 14.0;
const FLOATING_DRAWER_MIN_HEIGHT: f32 = 600.0;
const FLOATING_DRAWER_GAP: f32 = 12.0;
const FLOATING_DRAWER_RADIUS: f32 = 16.0;
const MIN_DOCK_HEIGHT: f32 = FLOATING_DRAWER_MIN_HEIGHT - TOOLBAR_HEIGHT;
const CHAT_POPOUT_WIDTH: f32 = 400.0;
const MIN_CHAT_BACKDROP_WIDTH: f32 = 140.0;
const CHAT_POPOUT_MIN_WIDTH: f32 = DRAWER_WIDTH + CHAT_POPOUT_WIDTH + MIN_CHAT_BACKDROP_WIDTH;
const CHAT_POPOUT_HEIGHT: f32 = 420.0;
const SERVICES_SCROLL: &str = "inbox-services-scroll";
const SHORT_DRAWER_HEIGHT: f32 = 520.0;
const SHORT_DRAWER_NOTIFICATION_LIMIT: f32 = 84.0;
const TAB_ENTRY_DISTANCE: f32 = 12.0;
pub(crate) const NOTIFICATIONS_SCROLL: &str = "inbox-notifications-scroll";
pub(crate) const SCROLL: &str = "inbox-scroll";
pub(crate) const CLOSE_TOGGLE: &str = "inbox-toggle-close";
pub(crate) const CHAT_POPOUT_CLOSE: &str = "inbox-chat-popout-close";
pub(crate) const WORKSTATION_QA_TRIGGER: &str = "inbox-assistant-workstation-qa";
const BELL: Icon = Icon {
    name: "fw-inbox-bell",
    view: 16.0,
    body: r#"<path d="M5.9 13.1a2.2 2.2 0 0 0 4.2 0M13 11.2H3l1.2-1.9V6a3.8 3.8 0 0 1 7.6 0v3.3L13 11.2Z" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Topic {
    Connection,
    Job(String),
    Readiness(ReadinessCheckId),
    Import(u64),
}

impl Topic {
    fn key(&self) -> String {
        match self {
            Self::Connection => "inbox-group-connection".into(),
            Self::Job(id) => format!("inbox-group-job-{id}"),
            Self::Readiness(check) => format!("inbox-group-readiness-{}", readiness_name(*check)),
            Self::Import(_) => "inbox-group-import".into(),
        }
    }
}

struct Group<'a> {
    topic: &'a Topic,
    title: &'a str,
    items: Vec<&'a Item>,
    unread: usize,
}

impl Group<'_> {
    fn latest_item(&self) -> &Item {
        self.items[0]
    }
}

fn item_order(left: &Item, right: &Item) -> std::cmp::Ordering {
    left.at.total_cmp(&right.at).then(left.id.cmp(&right.id))
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Item {
    pub id: u64,
    topic: Topic,
    group_title: String,
    pub title: String,
    pub detail: String,
    /// UI clock reading when the transition was observed.
    pub at: f64,
    pub read: bool,
    tone: StatusTone,
    private_job: bool,
    job_notice: Option<JobNoticeKey>,
    current_job_visibility: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Link {
    #[default]
    Unknown,
    Connecting,
    Connected,
    Failed,
}

/// What this app observed on one poll. Built from state it already holds.
#[derive(Debug, Clone, Default)]
pub(crate) struct Observation {
    /// The connection authority. A different value resets the Inbox.
    pub scope: u64,
    pub link: Link,
    /// (job id, title, state) for the registered workstation's visible jobs.
    pub jobs: Vec<(String, String, String)>,
    pub private_jobs: BTreeSet<String>,
    job_notice_keys: BTreeMap<String, JobNoticeKey>,
    observed_at_ms: i64,
    /// (check identity, state) from the latest readiness read.
    pub checks: Vec<(ReadinessCheckId, ReadinessState)>,
    pub actor_index_catching_up: bool,
}

/// Authorized job status update used to reconcile bounded known job states.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JobStatusUpdate {
    pub id: String,
    pub title: String,
    pub state: String,
    /// Optional authoritative transition identity; defaults to canonical terminal state.
    pub transition_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DrawerTab {
    Services,
    Assistant,
    #[default]
    Notifications,
}

impl DrawerTab {
    const ALL: [Self; 3] = [Self::Services, Self::Assistant, Self::Notifications];

    fn key(self) -> &'static str {
        match self {
            Self::Services => "inbox-tab-services",
            Self::Assistant => "inbox-tab-assistant",
            Self::Notifications => "inbox-tab-notifications",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Services => "Services",
            Self::Assistant => "Assistant",
            Self::Notifications => "Notifications",
        }
    }

    fn icon(self) -> &'static Icon {
        match self {
            Self::Services => &icons::SERVER,
            Self::Assistant => &icons::CHAT_THREADS,
            Self::Notifications => &BELL,
        }
    }

    fn prev(self) -> Self {
        match self {
            Self::Services => Self::Notifications,
            Self::Assistant => Self::Services,
            Self::Notifications => Self::Assistant,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Services => Self::Assistant,
            Self::Assistant => Self::Notifications,
            Self::Notifications => Self::Services,
        }
    }
}

pub(crate) enum ChatPopoutOpener {
    WorkstationQa,
    Thread(QaThreadScope),
}

struct InboxReturn {
    control: String,
    context: RegisteredContext,
    tab: DrawerTab,
    opener: Option<&'static str>,
    epoch: u64,
    origin: u64,
}

#[derive(Default)]
pub struct Inbox {
    items: VecDeque<Item>,
    triage: triage::Triage,
    next_id: u64,
    scope: Option<u64>,
    link: Link,
    known_jobs: BTreeMap<String, String>,
    known_job_order: VecDeque<String>,
    checks: Vec<(ReadinessCheckId, ReadinessState)>,
    seen_job_events: VecDeque<String>,
    pub(crate) open: bool,
    pub(crate) tab: DrawerTab,
    tab_entry_offset: f32,
    pub(crate) transcript_collapsed: bool,
    pub(crate) transcript_at_bottom: bool,
    side_chat_available: bool,
    chat_popout: Option<ChatPopoutOpener>,
    dock_width: Option<f32>,
    focus_on_open: bool,
    focus_return: Option<&'static str>,
    destination_return: Option<InboxReturn>,
    last_import_issue: Option<u64>,
    query: TextEdit,
    services_query: TextEdit,
    notifications_scroll: Rc<Cell<f32>>,
    services_scroll: Rc<Cell<f32>>,
    expanded: BTreeSet<Topic>,
    selected: Option<u64>,
    history: History,
    known_notice_keys: BTreeMap<String, JobNoticeKey>,
}

/// A read-only projection of the workstation checks and connection notices.
pub(crate) struct WorkstationNotice<'a> {
    pub check: Option<ReadinessCheckId>,
    pub title: &'a str,
    pub detail: &'a str,
    pub tone: StatusTone,
}

impl Inbox {
    #[cfg(test)]
    pub(crate) fn items(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().rev()
    }

    pub(crate) fn workstation_notices(
        &self,
        after: u64,
    ) -> impl Iterator<Item = WorkstationNotice<'_>> {
        self.items.iter().filter_map(move |item| {
            if item.id <= after {
                return None;
            }
            let check = match &item.topic {
                Topic::Connection => None,
                Topic::Readiness(check) => Some(*check),
                Topic::Job(_) | Topic::Import(_) => return None,
            };
            Some(WorkstationNotice {
                check,
                title: &item.title,
                detail: &item.detail,
                tone: item.tone,
            })
        })
    }

    pub(crate) fn latest_notice_id(&self) -> u64 {
        self.next_id
    }

    pub(crate) fn unread(&self) -> usize {
        self.items.iter().filter(|item| !item.read).count()
    }

    pub(crate) fn search_query(&self) -> &str {
        self.query.text.trim()
    }

    pub(crate) fn assistant_notifications(
        &self,
        include_job_activity: bool,
    ) -> Vec<QaInboxNotificationGroup> {
        use QaInboxNotificationSeverity::{Critical, Informational, Warning};
        use QaInboxNotificationTopic::{Connection, Jobs, Readiness};

        let mut groups = BTreeMap::new();
        for item in self.items.iter().filter(|item| {
            !item.private_job
                && (include_job_activity || !matches!(&item.topic, Topic::Job(_)))
                && (item.job_notice.is_none() || item.current_job_visibility)
        }) {
            let topic = match &item.topic {
                Topic::Connection => Connection,
                Topic::Job(_) => Jobs,
                Topic::Readiness(check) => Readiness(*check),
                Topic::Import(_) => continue,
            };
            let severity = match item.tone {
                StatusTone::Err => Critical,
                StatusTone::Warn => Warning,
                _ => Informational,
            };
            let group = groups
                .entry(topic)
                .or_insert_with(|| QaInboxNotificationGroup::new(topic, severity, 0, 0));
            group.total += 1;
            if !item.read {
                group.severity = if group.unread == 0 {
                    severity
                } else {
                    group.severity.max(severity)
                };
                group.unread += 1;
            } else if group.unread == 0 {
                group.severity = group.severity.max(severity);
            }
        }
        let mut groups: Vec<_> = groups.into_values().collect();
        groups.sort_by_key(|group| Reverse((group.unread > 0, group.severity, group.unread)));
        groups.truncate(QA_MAX_INBOX_NOTIFICATION_GROUPS);
        groups
    }

    fn groups(&self) -> Vec<Group<'_>> {
        let mut grouped = BTreeMap::new();
        for item in &self.items {
            grouped
                .entry(&item.topic)
                .or_insert_with(Vec::new)
                .push(item);
        }
        let mut groups: Vec<_> = grouped
            .into_iter()
            .map(|(topic, mut items)| {
                items.sort_by(|left, right| item_order(right, left));
                Group {
                    topic,
                    title: &items[0].group_title,
                    unread: items.iter().filter(|item| !item.read).count(),
                    items,
                }
            })
            .collect();
        groups.sort_by(|left, right| item_order(right.latest_item(), left.latest_item()));
        groups
    }

    fn filtered_groups(&self) -> Vec<Group<'_>> {
        let query = self.search_query().to_lowercase();
        let mut groups = self.groups();
        if !query.is_empty() {
            groups.retain(|group| {
                group.title.to_lowercase().contains(&query)
                    || group.items.iter().any(|item| {
                        item.title.to_lowercase().contains(&query)
                            || item.detail.to_lowercase().contains(&query)
                    })
            });
        }
        groups
    }

    #[cfg(test)]
    pub(crate) fn active_known_job_ids(&self) -> Vec<String> {
        self.known_jobs
            .iter()
            .filter(|(_, state)| crate::backend::job_is_active(state))
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn toggle_group(&mut self, topic: &Topic) {
        if !self.expanded.remove(topic) {
            self.expanded.insert(topic.clone());
            return;
        }
        let Some(id) = self.selected else {
            return;
        };
        if self
            .items
            .iter()
            .any(|item| item.id == id && &item.topic == topic)
        {
            self.mark_read(id);
            self.selected = None;
        }
    }

    fn select(&mut self, id: u64) {
        let previous = self.selected.take();
        if let Some(previous) = previous {
            self.mark_read(previous);
        }
        self.selected = (previous != Some(id)).then_some(id);
    }

    fn mark_read(&mut self, id: u64) {
        if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
            self.history.mark_read(item);
        }
    }

    pub(crate) fn close(&mut self) {
        self.open = false;
        self.tab = DrawerTab::Notifications;
        self.tab_entry_offset = 0.0;
        self.clear_chat_popout();
        self.query = TextEdit::new("");
        self.services_query = TextEdit::new("");
        self.notifications_scroll.set(0.0);
        self.services_scroll.set(0.0);
        self.selected = None;
        self.focus_on_open = false;
        self.destination_return = None;
        self.clear_focus_return();
    }

    pub(crate) fn clear_focus_return(&mut self) {
        self.focus_return = None;
    }

    pub(crate) fn clear_chat_popout(&mut self) {
        self.chat_popout = None;
    }

    pub(crate) fn shows_assistant_thread_list(&self) -> bool {
        self.open && self.tab == DrawerTab::Assistant && self.side_chat_available
    }

    fn mark_group_read(&mut self, topic: &Topic) {
        for item in &mut self.items {
            if &item.topic == topic {
                self.history.mark_read(item);
            }
        }
    }

    fn reset(&mut self) {
        self.triage = Default::default();
        self.items.clear();
        self.tab = DrawerTab::Notifications;
        self.clear_chat_popout();
        self.query = TextEdit::new("");
        self.services_query = TextEdit::new("");
        self.notifications_scroll.set(0.0);
        self.services_scroll.set(0.0);
        self.link = Link::Unknown;
        self.destination_return = None;
        self.last_import_issue = None;
        self.known_jobs.clear();
        self.known_job_order.clear();
        self.known_notice_keys.clear();
        self.checks.clear();
        self.seen_job_events.clear();
        self.expanded.clear();
        self.selected = None;
    }

    fn sync_import_issue(&mut self, current: Option<(u64, &str)>, now: f64) -> bool {
        let revision = current.map(|(revision, _)| revision);
        if self.last_import_issue == revision {
            return false;
        }
        self.last_import_issue = revision;
        self.items
            .retain(|item| !matches!(item.topic, Topic::Import(_)));
        self.retain_visible_selection();
        if let Some((revision, detail)) = current {
            let topic = Topic::Import(revision);
            self.expanded.insert(topic.clone());
            self.push(
                topic,
                "Dataset import".into(),
                "Import needs attention".into(),
                detail.to_owned(),
                now,
                StatusTone::Warn,
            );
        }
        true
    }

    fn notice_matches(&self, id: u64, topic: &Topic) -> bool {
        self.items
            .iter()
            .any(|item| item.id == id && &item.topic == topic)
    }

    fn record_known_job(&mut self, id: String, state: String) {
        if let Some(known_state) = self.known_jobs.get_mut(&id) {
            *known_state = state;
            return;
        }
        while self.known_jobs.len() >= MAX_TRACKED_JOBS {
            let evict_index = self
                .known_job_order
                .iter()
                .position(|known_id| {
                    self.known_jobs
                        .get(known_id)
                        .is_some_and(|known_state| !crate::backend::job_is_active(known_state))
                })
                .unwrap_or(0);
            if let Some(evicted) = self.known_job_order.remove(evict_index) {
                self.known_jobs.remove(&evicted);
                self.known_notice_keys.remove(&evicted);
            } else {
                break;
            }
        }
        self.known_job_order.push_back(id.clone());
        self.known_jobs.insert(id, state);
    }

    fn observe_job_update(
        &mut self,
        now: f64,
        id: String,
        title: &str,
        state: String,
        transition_id: Option<&str>,
        private: bool,
    ) -> bool {
        let was_active = self
            .known_jobs
            .get(&id)
            .is_some_and(|previous| crate::backend::job_is_active(previous));
        let mut changed = false;
        if was_active && !crate::backend::job_is_active(&state) {
            let identity = transition_id
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_ascii_lowercase)
                .unwrap_or_else(|| describe_job_state(&state));
            let key = format!("{id}:{identity}");
            if !self.seen_job_events.contains(&key) {
                self.seen_job_events.push_back(key);
                while self.seen_job_events.len() > MAX_SEEN_JOB_EVENTS {
                    self.seen_job_events.pop_front();
                }
                let state_label = describe_job_state(&state);
                let tone = match state_label.as_str() {
                    "completed" => StatusTone::Ok,
                    "failed" => StatusTone::Err,
                    "cancelled" => StatusTone::Warn,
                    _ => StatusTone::Neutral,
                };
                self.push(
                    Topic::Job(id.clone()),
                    title.to_owned(),
                    format!("Job {state_label}"),
                    format!("{title} is now {state_label}. Open Jobs for details."),
                    now,
                    tone,
                );
                if let Some(item) = self.items.back_mut() {
                    item.private_job = private;
                }
                changed = true;
            }
        }
        self.record_known_job(id, state);
        changed
    }

    /// Reconcile bounded known job states from authorized status updates without
    /// emitting a burst on initial hydration. Deduplicates by job + authoritative
    /// transition identity and ignores updates for a mismatched scope.
    #[cfg(test)]
    pub(crate) fn reconcile_job_statuses<I>(&mut self, now: f64, scope: u64, updates: I) -> bool
    where
        I: IntoIterator<Item = JobStatusUpdate>,
    {
        if self.scope != Some(scope) {
            return false;
        }
        let mut changed = false;
        for update in updates.into_iter().take(MAX_TRACKED_JOBS) {
            if self.observe_job_update(
                now,
                update.id,
                &update.title,
                update.state,
                update.transition_id.as_deref(),
                false,
            ) {
                changed = true;
            }
        }
        changed
    }

    fn push(
        &mut self,
        topic: Topic,
        group_title: String,
        title: String,
        detail: String,
        at: f64,
        tone: StatusTone,
    ) {
        self.next_id += 1;
        self.items.push_back(Item {
            id: self.next_id,
            topic,
            group_title,
            title,
            detail,
            at,
            read: false,
            tone,
            private_job: false,
            job_notice: None,
            current_job_visibility: false,
        });
        while self.items.len() > MAX_ITEMS {
            if let Some(dropped) = self.items.pop_front() {
                if self.selected == Some(dropped.id) {
                    self.selected = None;
                }
                if !self.items.iter().any(|item| item.topic == dropped.topic) {
                    self.expanded.remove(&dropped.topic);
                }
            }
        }
    }

    /// Record the allowlisted transitions between the last observation and this one.
    /// The first observation after a reset only sets the baseline. Returns whether anything changed.
    pub(crate) fn observe(&mut self, now: f64, observation: Observation) -> bool {
        let mut changed = false;
        if self.scope != Some(observation.scope) {
            if self.scope.is_some() {
                changed = !self.items.is_empty();
            }
            self.reset();
            self.scope = Some(observation.scope);
            self.link = observation.link;
            for (id, _, state) in observation.jobs {
                self.record_known_job(id, state);
            }
            for (_, key) in observation.job_notice_keys {
                self.observe_retained_job(key, observation.observed_at_ms, false);
            }
            self.checks = observation.checks;
            return changed;
        }

        if observation.link != self.link {
            match observation.link {
                Link::Connected if self.link != Link::Unknown => {
                    self.push(
                        Topic::Connection,
                        "Connection".into(),
                        "Connected".into(),
                        "The connection to the backend is ready.".into(),
                        now,
                        StatusTone::Ok,
                    );
                    changed = true;
                }
                Link::Failed => {
                    self.push(
                        Topic::Connection,
                        "Connection".into(),
                        "Connection failed".into(),
                        "The last connection attempt did not succeed. Open Workstation Setup for details."
                            .into(),
                        now,
                        StatusTone::Err,
                    );
                    changed = true;
                }
                _ => {}
            }
            self.link = observation.link;
        }

        let mut job_notice_keys = observation.job_notice_keys;
        for (id, title, state) in observation.jobs {
            let private = observation.private_jobs.contains(&id);
            if let Some(key) = job_notice_keys.remove(&id) {
                self.observe_retained_job(key, observation.observed_at_ms, true);
                self.record_known_job(id, state);
                continue;
            }
            if self.observe_job_update(now, id, &title, state, None, private) {
                changed = true;
            }
        }

        for (id, state) in &observation.checks {
            let Some((_, previous)) = self.checks.iter().find(|(known, _)| known == id) else {
                continue;
            };
            if previous == state {
                continue;
            }
            let actor_running =
                *id == ReadinessCheckId::ActorSearch && *state == ReadinessState::Running;
            if actor_running && !observation.actor_index_catching_up {
                continue;
            }
            if actor_running || is_notable(*previous) || is_notable(*state) {
                let name = readiness_name(*id);
                let title = if actor_running {
                    crate::readiness_cards::ACTOR_INDEX_CATCH_UP.to_owned()
                } else {
                    format!("{name} is {}", readiness_word(*state))
                };
                self.push(
                    Topic::Readiness(*id),
                    name.to_owned(),
                    title,
                    format!(
                        "{name} changed from {} to {}.",
                        readiness_word(*previous),
                        readiness_word(*state)
                    ),
                    now,
                    readiness_tone(*state),
                );
                changed = true;
            }
        }
        self.checks = observation.checks;
        changed
    }
}

fn describe_job_state(state: &str) -> String {
    match state.to_ascii_lowercase().as_str() {
        "completed" | "succeeded" | "success" | "done" => "completed".into(),
        "failed" | "error" | "dead" => "failed".into(),
        "cancelled" | "canceled" => "cancelled".into(),
        other => other.to_owned(),
    }
}

/// A readiness change is worth an item when it enters or leaves a state a person acts on.
fn is_notable(state: ReadinessState) -> bool {
    matches!(
        state,
        ReadinessState::Ready
            | ReadinessState::NotReady
            | ReadinessState::Degraded
            | ReadinessState::Unavailable
    )
}

fn readiness_word(state: ReadinessState) -> &'static str {
    match state {
        ReadinessState::Ready => "ready",
        ReadinessState::NotReady => "not ready",
        ReadinessState::Running => "running",
        ReadinessState::Degraded => "degraded",
        ReadinessState::Unknown => "unknown",
        ReadinessState::Unavailable => "unavailable",
        ReadinessState::NotApplicable => "not applicable",
        _ => "changed",
    }
}

fn readiness_tone(state: ReadinessState) -> StatusTone {
    match state {
        ReadinessState::Ready => StatusTone::Ok,
        ReadinessState::Running => StatusTone::Info,
        ReadinessState::Degraded => StatusTone::Warn,
        ReadinessState::NotReady | ReadinessState::Unavailable => StatusTone::Err,
        _ => StatusTone::Neutral,
    }
}

/// Canonical human-readable title shared with Workstation Status readiness cards.
fn readiness_name(id: ReadinessCheckId) -> &'static str {
    crate::readiness_cards::title(id)
}

pub(crate) fn age_label(now: f64, at: f64) -> String {
    let seconds = (now - at).max(0.0) as u64;
    match seconds {
        0..=9 => "just now".into(),
        10..=59 => format!("{seconds}s ago"),
        60..=3599 => format!("{}m ago", seconds / 60),
        _ => format!("{}h ago", seconds / 3600),
    }
}

impl State {
    pub(crate) fn track_inbox_popout_room(&mut self, [_, _, width, height]: [f32; 4], tx: &mut Tx) {
        let available =
            width >= CHAT_POPOUT_MIN_WIDTH && height >= CHAT_POPOUT_HEIGHT + FLOATING_DRAWER_GAP;
        if self.inbox.side_chat_available == available {
            tx.live_only();
            return;
        }
        self.inbox.side_chat_available = available;
        if !self.inbox.open {
            return;
        }
        if !available && self.inbox.chat_popout.take().is_some() {
            // The side chat is gone. Leave its draft and conversation in place for inline use.
            tx.focus(self.inbox.tab.key(), tx.focus_visible());
        }
        self.restore_inbox_tab_scroll(tx);
        if self.shows_assistant_thread_list() {
            self.refresh_inbox_thread_list(tx);
        }
    }

    pub(crate) fn inbox_dock_width(&self) -> Option<f32> {
        if !self.inbox.open || self.general_assistant_inline() {
            return None;
        }
        self.inbox.dock_width
    }

    pub(crate) fn inbox_is_docked(&self) -> bool {
        self.inbox_dock_width().is_some()
    }

    pub(crate) fn shows_assistant_thread_list(&self) -> bool {
        !self.inbox_uses_inline_assistant() && self.inbox.shows_assistant_thread_list()
    }

    pub(crate) fn track_inbox_dock_room(&mut self, [_, _, width, height]: [f32; 4], tx: &mut Tx) {
        let available = width - crate::assistant::MIN_CENTER - crate::app::CONTEXT_RAIL_WIDTH;
        let dock_width = (available >= CONTEXT_DOCK_WIDTH && height >= MIN_DOCK_HEIGHT)
            .then_some(CONTEXT_DOCK_WIDTH);
        if self.inbox.dock_width == dock_width {
            tx.live_only();
            return;
        }
        let previously_docked = self.inbox_is_docked();
        self.inbox.dock_width = dock_width;
        self.inbox.tab_entry_offset = 0.0;
        if self.inbox.open
            && previously_docked != self.inbox_is_docked()
            && !self.has_active_confirmation()
            && !self.settings_modal_open()
            && !self.commands.open
        {
            // The two presentations have different parents. Give the remounted panel a
            // visible focus target while keeping the inbox selection and drafts in State.
            tx.focus(CLOSE_TOGGLE, tx.focus_visible());
            self.restore_inbox_tab_scroll(tx);
            if self.chat_popout_active() {
                self.restore_inbox_transcript_scroll(tx);
            }
        }
    }

    pub(crate) fn inbox_modal_visible(&self) -> bool {
        self.inbox.open
            && !self.general_assistant_inline()
            && !self.inbox_is_docked()
            && !self.has_active_confirmation()
            && !self.settings_modal_open()
            && !self.commands.open
    }

    pub(crate) fn inbox_available(&self) -> bool {
        if self.is_local_backend() {
            self.connection_profiles.embedded_target_selected && self.connected()
        } else {
            self.connection_profiles.embedded_target_selected || self.connected()
        }
    }

    pub(crate) fn mark_workstation_notices_read(&mut self) {
        if !self.inbox_available() {
            return;
        }
        for item in &mut self.inbox.items {
            self.inbox.history.mark_read(item);
        }
        self.drive_job_notice_history();
    }

    fn visible_inbox_notice(&self, id: u64, topic: &Topic) -> bool {
        (self.inbox.open || self.venture_notices_visible()) && self.inbox.notice_matches(id, topic)
    }

    pub(crate) fn open_inbox(&mut self) {
        if self.inbox_available() {
            self.open_inbox_from("inbox-toggle");
            self.inbox.focus_on_open = true;
        }
    }

    pub(crate) fn open_inbox_from(&mut self, trigger: &'static str) {
        self.inbox_qa.reset_transcript_view();
        self.reopen_context_dock(trigger);
    }

    fn reopen_context_dock(&mut self, trigger: &'static str) {
        if self.inbox.destination_return.is_some() {
            self.inbox.close();
        }
        self.inbox.open = true;
        self.inbox.focus_return = Some(trigger);
        self.inbox_qa.request_resume();
    }

    pub(crate) fn remember_inbox_opener(&mut self, trigger: &'static str) {
        self.inbox.focus_return = Some(trigger);
    }

    pub(crate) fn inbox_focus_return(&self) -> &'static str {
        match self.inbox.focus_return.unwrap_or("inbox-toggle") {
            "inbox-toggle" if !self.inbox_available() => crate::views::WORKSTATION_FOLDER_TOGGLE,
            trigger => trigger,
        }
    }

    fn toggle_context_dock(&mut self, tx: &mut Tx) {
        if self.inbox.open {
            self.collapse_context_dock(tx);
            return;
        }
        if !self.inbox_available()
            || self.has_active_confirmation()
            || self.settings_modal_open()
            || self.commands.open
        {
            return;
        }
        self.host_pulse_open = false;
        self.reopen_context_dock("inbox-toggle");
        self.inbox.focus_on_open = true;
        self.restore_inbox_tab_scroll(tx);
        tx.focus(CLOSE_TOGGLE, tx.by_keys() || tx.focus_visible());
    }

    fn collapse_context_dock(&mut self, tx: &mut Tx) {
        let trigger = self.inbox_focus_return();
        self.inbox.open = false;
        self.inbox.tab_entry_offset = 0.0;
        self.inbox.focus_on_open = false;
        self.inbox.clear_chat_popout();
        self.inbox.clear_focus_return();
        tx.focus(trigger, tx.focus_visible());
    }

    pub(crate) fn close_inbox(&mut self, tx: &mut Tx) {
        let trigger = self.inbox_focus_return();
        self.inbox.close();
        self.inbox_qa.cancel_queued_explanation();
        self.inbox_qa.reset_transcript_view();
        self.inbox_qa.close_thread_list();
        tx.focus(trigger, tx.focus_visible());
    }

    pub(crate) fn preserve_suspended_inbox<T>(&mut self, action: impl FnOnce(&mut Self) -> T) -> T {
        let destination = self.inbox.destination_return.take();
        let result = action(self);
        if destination.is_some() {
            self.inbox.destination_return = destination;
        }
        result
    }

    /// Hide the Inbox for a contextual route while retaining the notification list position.
    pub(crate) fn suspend_inbox_for_destination(&mut self, control: String) {
        let Some(context) = self
            .registration
            .context
            .clone()
            .filter(|_| self.inbox.open)
        else {
            return;
        };
        self.inbox.open = false;
        self.inbox.clear_chat_popout();
        self.inbox.focus_on_open = false;
        self.inbox.destination_return = Some(InboxReturn {
            control,
            context,
            tab: self.inbox.tab,
            opener: self.inbox.focus_return,
            epoch: self.connection.epoch,
            origin: self.origin_revision(),
        });
    }

    pub(crate) fn restore_suspended_inbox(&mut self, tx: &mut Tx) -> bool {
        let Some(return_to) = self.inbox.destination_return.take() else {
            return false;
        };
        if !self.inbox_available()
            || self.connection.epoch != return_to.epoch
            || self.origin_revision() != return_to.origin
            || self
                .registration
                .context
                .as_ref()
                .is_none_or(|context| !context.same_request_context(&return_to.context))
        {
            return false;
        }
        self.inbox.open = true;
        self.inbox.tab = return_to.tab;
        self.inbox.focus_return = return_to.opener;
        self.restore_inbox_tab_scroll(tx);
        let control = return_to
            .control
            .strip_prefix("inbox-item-")
            .and_then(|suffix| suffix.split_once('-'))
            .and_then(|(id, action)| Some((id.parse::<u64>().ok()?, action)))
            .and_then(|(id, action)| {
                let item = self.inbox.items.iter().find(|item| item.id == id)?;
                let available = match (&item.topic, action) {
                    (Topic::Import(revision), "fix") => self
                        .analysis_import_issue()
                        .is_some_and(|(id, _)| id == *revision),
                    (Topic::Job(job), "review") => self.inbox_review_available(job),
                    _ => false,
                };
                Some(if available {
                    return_to.control.clone()
                } else {
                    format!("inbox-item-{id}-row")
                })
            })
            .unwrap_or_else(|| CLOSE_TOGGLE.into());
        tx.scroll_into_view(control.clone());
        tx.focus(control, tx.by_keys() || tx.focus_visible());
        true
    }

    pub(crate) fn open_inbox_chat_popout(&mut self, opener: ChatPopoutOpener, tx: &mut Tx) {
        if !self.inbox.open
            || !self.inbox.side_chat_available
            || !self.inbox_qa_visible()
            || self.inbox_uses_inline_assistant()
        {
            return;
        }
        self.inbox.chat_popout = Some(opener);
        tx.focus(CHAT_POPOUT_CLOSE, tx.by_keys() || tx.focus_visible());
    }

    pub(crate) fn chat_popout_active(&self) -> bool {
        !self.inbox_uses_inline_assistant()
            && self.inbox.side_chat_available
            && self.inbox.chat_popout.is_some()
            && self.inbox_qa_visible()
    }

    pub(crate) fn inline_inbox_transcript_visible(&self) -> bool {
        self.inbox_qa_visible()
            && !self.chat_popout_active()
            && match self.inbox.tab {
                DrawerTab::Services => false,
                DrawerTab::Assistant => {
                    self.inbox_uses_inline_assistant() || !self.inbox.side_chat_available
                }
                DrawerTab::Notifications => {
                    !self.inbox_uses_inline_assistant() && !self.inbox.transcript_collapsed
                }
            }
    }

    pub(crate) fn close_inbox_chat_popout(&mut self, tx: &mut Tx) {
        let Some(opener) = self.inbox.chat_popout.take() else {
            return;
        };
        let focus = self
            .shows_assistant_thread_list()
            .then(|| self.visible_inbox_chat_opener(&opener))
            .flatten();
        if let Some(focus) = focus {
            tx.scroll_into_view(focus.clone());
            tx.focus(focus, tx.by_keys() || tx.focus_visible());
        } else {
            tx.focus(self.inbox.tab.key(), tx.by_keys() || tx.focus_visible());
        }
        if self.inline_inbox_transcript_visible() {
            self.restore_inbox_transcript_scroll(tx);
        }
    }

    pub(crate) fn select_inbox_tab(&mut self, tab: DrawerTab, tx: &mut Tx) {
        if self.inbox.tab == tab {
            return;
        }
        self.inbox.tab_entry_offset = if (tab as usize) < (self.inbox.tab as usize) {
            -TAB_ENTRY_DISTANCE
        } else {
            TAB_ENTRY_DISTANCE
        };
        self.inbox.tab = tab;
        self.restore_inbox_tab_scroll(tx);
        if self.shows_assistant_thread_list() {
            self.refresh_inbox_thread_list(tx);
        }
    }

    fn restore_inbox_tab_scroll(&self, tx: &mut Tx) {
        match self.inbox.tab {
            DrawerTab::Services => self.restore_inbox_services_scroll(tx),
            DrawerTab::Assistant if self.shows_assistant_thread_list() => {
                self.restore_inbox_assistant_list_scroll(tx);
            }
            DrawerTab::Assistant => {}
            DrawerTab::Notifications => {
                tx.scroll_to_y(NOTIFICATIONS_SCROLL, self.inbox.notifications_scroll.get());
            }
        }
        if self.inline_inbox_transcript_visible() {
            self.restore_inbox_transcript_scroll(tx);
        }
    }

    pub(crate) fn restore_inbox_services_scroll(&self, tx: &mut Tx) {
        tx.scroll_to_y(SERVICES_SCROLL, self.inbox.services_scroll.get());
    }

    fn close_inbox_for_service_details(&mut self, tx: &mut Tx) {
        self.close_inbox(tx);
        if self.venture.open {
            self.clear_venture_context();
            self.return_to_workstation(tx);
        }
    }

    pub(crate) fn dismiss_inbox_detail(&mut self, tx: &mut Tx) -> bool {
        let popout_visible = self.chat_popout_active();
        let transcript_visible = popout_visible || self.inline_inbox_transcript_visible();
        let inline_library_visible = transcript_visible && self.inbox_threads_open();
        if (inline_library_visible || self.shows_assistant_thread_list())
            && self.dismiss_inbox_thread_delete_confirmation(tx)
        {
            return true;
        }
        (inline_library_visible && self.dismiss_inbox_threads(tx))
            || (transcript_visible
                && (self.dismiss_inbox_qa_trace(tx) || self.dismiss_inbox_qa_sources(tx)))
    }

    pub(crate) fn dismiss_inbox(&mut self, tx: &mut Tx) {
        if self.dismiss_inbox_detail(tx) {
            return;
        }
        if self.chat_popout_active() {
            self.close_inbox_chat_popout(tx);
            return;
        }
        self.collapse_context_dock(tx);
    }

    pub(crate) fn dismiss_assistant_workspace_detail(
        &mut self,
        event: &KeyEvent,
        tx: &mut Tx,
    ) -> bool {
        event.key == Key::Escape
            && event.mods == rune::Mods::default()
            && !tx.key_repeat()
            && self.dismiss_inbox_detail(tx)
    }

    pub(crate) fn dismiss_docked_inbox_on_escape(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.inbox_is_docked()
            || event.key != Key::Escape
            || event.mods != rune::Mods::default()
        {
            return false;
        }
        if !tx.key_repeat() {
            self.dismiss_inbox(tx);
        }
        true
    }

    /// Populate the Inbox with a compact synthetic notification and room for a QA exchange.
    #[doc(hidden)]
    pub fn seed_inbox_qa_drawer_fixture(&mut self) {
        if self.fixture {
            self.inbox.push(
                Topic::Connection,
                "Connection".into(),
                "Connected".into(),
                "The connection to the backend is ready.".into(),
                self.clock,
                StatusTone::Ok,
            );
            self.inbox.open = true;
        }
    }

    /// Request the normal side popout when the synthetic window has room for it.
    #[doc(hidden)]
    pub fn fixture_open_inbox_chat_popout(&mut self) {
        if self.fixture && self.inbox.open {
            self.inbox.chat_popout = Some(ChatPopoutOpener::WorkstationQa);
        }
    }

    /// Open a synthetic Inbox whose notification history overflows for visual review.
    #[doc(hidden)]
    pub fn seed_inbox_qa_overflow_fixture(&mut self) {
        if !self.fixture {
            return;
        }
        self.seed_inbox_qa_drawer_fixture();
        let checks = [
            ReadinessCheckId::Gateway,
            ReadinessCheckId::Datastore,
            ReadinessCheckId::Jobs,
            ReadinessCheckId::Brain,
            ReadinessCheckId::Control,
            ReadinessCheckId::Nlp,
            ReadinessCheckId::Classifier,
            ReadinessCheckId::Registration,
            ReadinessCheckId::ActorCatalog,
            ReadinessCheckId::ActorSearch,
            ReadinessCheckId::ClassifierInference,
            ReadinessCheckId::ClassifierTraining,
        ];
        for check in checks {
            let name = readiness_name(check);
            self.inbox.push(
                Topic::Readiness(check),
                name.to_owned(),
                format!("{name} is ready"),
                format!("{name} completed its readiness check."),
                self.clock,
                StatusTone::Ok,
            );
        }
    }

    /// Populate the production Inbox with synthetic topics for native visual review.
    pub fn seed_inbox_drawer_fixture(&mut self) {
        if self.fixture {
            seed_drawer(&mut self.inbox, self.clock);
            self.inbox.push(
                Topic::Connection,
                "Connection".into(),
                "Connecting".into(),
                "The workstation started connecting to the backend.".into(),
                self.clock - 25.0 * 3600.0 - 5.0,
                StatusTone::Info,
            );
            self.inbox.mark_read(self.inbox.next_id);
        }
    }

    /// Open one synthetic retained notice in the production drawer.
    #[doc(hidden)]
    pub fn fixture_show_triage_notice(&mut self) {
        if !self.fixture {
            return;
        }
        let topic = Topic::Readiness(ReadinessCheckId::ActorSearch);
        self.inbox.push(
            topic.clone(),
            "Actor search".into(),
            "Actor search was unavailable".into(),
            "An earlier actor search check reported a failure.".into(),
            self.clock,
            StatusTone::Err,
        );
        self.inbox.expanded.insert(topic);
        self.inbox.select(self.inbox.next_id);
        self.inbox.open = true;
    }

    /// Open a synthetic private job notification with an authorized human-facing job name.
    #[doc(hidden)]
    pub fn fixture_show_triage_job_notice(&mut self) {
        self.fixture_triage_job_notice("fixture-failed-job", "Fixture job", "failed");
    }

    /// Open the earlier pause notification for a synthetic Actor Seed job that has resumed.
    #[doc(hidden)]
    pub fn fixture_show_triage_actor_seed_notice(&mut self) {
        if !self.fixture {
            return;
        }
        let id = "fixture-actor-seed-progress";
        let title = job_display_name("actor_seed", "Actor catalog seed job");
        self.fixture_triage_job_notice(id, &title, "paused");
        self.inbox.record_known_job(id.to_owned(), "running".into());
    }

    fn fixture_triage_job_notice(&mut self, id: &str, title: &str, state: &str) {
        if !self.fixture {
            return;
        }
        let id = id.to_owned();
        self.inbox.record_known_job(id.clone(), "running".into());
        self.inbox
            .observe_job_update(self.clock, id.clone(), title, state.into(), None, true);
        self.inbox.expanded.insert(Topic::Job(id));
        self.inbox.open = true;
    }

    pub(crate) fn open_readiness_notice(&mut self, id: ReadinessCheckId, tx: &mut Tx) {
        self.navigate(crate::app::Page::Workstation);
        if let crate::app::Load::Ready(readiness) = &self.readiness {
            if readiness
                .checks
                .iter()
                .any(|check| check.id == id && self.readiness_check_applies(check))
            {
                self.reveal_readiness_check(id, tx);
            }
        }
    }

    pub(crate) fn notification_source(
        &self,
        notice_id: u64,
    ) -> Option<(ChatSourceReference, &str)> {
        if !self.inbox.open && !self.venture_notices_visible() {
            return None;
        }
        let item = self.inbox.items.iter().find(|item| item.id == notice_id)?;
        if !self.inbox.expanded.contains(&item.topic) {
            return None;
        }
        let (kind, id, title) = match &item.topic {
            Topic::Readiness(id) => (
                ChatSourceKind::Readiness,
                id.as_str().to_owned(),
                &item.title,
            ),
            Topic::Job(id) if item.private_job && !self.triage_job_is_shared(id) => {
                (ChatSourceKind::Job, id.clone(), &item.group_title)
            }
            _ => return None,
        };
        Some((ChatSourceReference::new(kind, id).ok()?, title))
    }

    fn inbox_review_available(&self, job: &str) -> bool {
        self.can_review_inbox_analysis_job(job)
            && !self
                .studio_reviews()
                .any(|review| review.finding.job_id == job && !inbox_finding(&review.finding))
    }

    /// Fold the current authorized activity and readiness snapshots into the Inbox.
    pub(crate) fn observe_inbox(&mut self) -> bool {
        !self.fixture && self.observe_inbox_snapshot()
    }

    pub(crate) fn observe_inbox_snapshot(&mut self) -> bool {
        use crate::app::Load;
        use crate::connection::ConnectionStatus;
        let link = match &self.connection.status {
            ConnectionStatus::Connected => Link::Connected,
            ConnectionStatus::Connecting => Link::Connecting,
            ConnectionStatus::Failed(_) => Link::Failed,
            ConnectionStatus::Disconnected => Link::Unknown,
        };
        let mut jobs = Vec::new();
        let mut private_jobs = BTreeSet::new();
        let mut changed = self.bind_job_notice_history();
        let retain_jobs = self.inbox.history.bound();
        let mut job_notice_keys = BTreeMap::new();
        if self.registration.context.is_some()
            && self.permission(Permission::ReadWorkstationActivity)
        {
            let mut seen_ids = BTreeSet::new();
            for row in self.scoped_jobs.iter_rows().take(MAX_TRACKED_JOBS) {
                if seen_ids.insert(row.id.clone()) {
                    jobs.push((row.id.clone(), row.display_name(), row.state.clone()));
                    if retain_jobs {
                        job_notice_keys
                            .extend(job_history::event_key(row).map(|key| (row.id.clone(), key)));
                    }
                    if row.private_details_available && !row.status_only {
                        private_jobs.insert(row.id.clone());
                    }
                }
            }
            if let Load::Ready(detail) = &self.backend.detail {
                if detail.private_details_available
                    && detail.job.private_details_available
                    && !detail.job.status_only
                {
                    private_jobs.insert(detail.job.id.clone());
                } else {
                    private_jobs.remove(&detail.job.id);
                }
                if jobs.len() < MAX_TRACKED_JOBS && seen_ids.insert(detail.job.id.clone()) {
                    jobs.push((
                        detail.job.id.clone(),
                        detail.job.display_name(),
                        detail.job.state.clone(),
                    ));
                    if retain_jobs {
                        job_notice_keys.extend(
                            job_history::event_key(&detail.job)
                                .map(|key| (detail.job.id.clone(), key)),
                        );
                    }
                }
            }
        }
        let checks = match &self.readiness {
            Load::Ready(readiness) => readiness
                .checks
                .iter()
                .filter(|check| self.readiness_check_applies(check))
                .map(|check| (check.id, check.state))
                .collect(),
            _ => Vec::new(),
        };
        let now = self.clock;
        let actor_index_catching_up = matches!(&self.readiness, Load::Ready(readiness)
            if readiness.checks.iter().any(|check|
                crate::views::actor_search_is_background_indexing(self, check)));
        changed |= self.inbox.refresh_retained_labels(&jobs, &private_jobs);
        changed |= self.inbox.observe(
            now,
            Observation {
                scope: self.origin_revision,
                link,
                jobs,
                private_jobs,
                job_notice_keys,
                observed_at_ms: chrono::Utc::now().timestamp_millis(),
                checks,
                actor_index_catching_up,
            },
        );
        self.drive_job_notice_history();
        let import = self
            .analysis_import_issue()
            .map(|(revision, detail)| (revision, detail.to_owned()));
        changed |= self.inbox.sync_import_issue(
            import.as_ref().map(|(id, detail)| (*id, detail.as_str())),
            now,
        );
        changed
    }
}

// App-owned records are inspected in Studio. New dataset kinds require
// explicit admission before the Inbox can expose their titles or actions.
fn inbox_finding(finding: &fleetworks_contracts::studio::FindingRef) -> bool {
    use fleetworks_contracts::analysis::DatasetKey;
    matches!(finding.dataset, DatasetKey::Actors | DatasetKey::Csv { .. })
}

pub(crate) fn bell(state: &State, kit: &Kit, preferences: ViewPreferences) -> El {
    let unread = state.inbox.unread();
    let action = if state.inbox.open {
        "Close Inbox"
    } else {
        "Inbox"
    };
    let label = if unread == 0 {
        action.to_owned()
    } else {
        format!("{action}, {unread} unread")
    };
    let toggle = |state: &mut State, tx: &mut Tx| {
        state.toggle_context_dock(tx);
    };
    let bell = IconButton::new(&icons::INBOX)
        .control_size(ControlSize::ExtraLarge)
        .variant(IconButtonVariant::Ghost)
        .label(label.clone())
        .help(label)
        .disabled(!state.inbox_available())
        .expanded(state.inbox.open)
        .on_press_tx(toggle)
        .build(kit)
        .on_key(move |state: &mut State, event, tx| {
            if event.key != Key::Enter || event.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                toggle(state, tx);
            }
            true
        })
        .key("inbox-toggle")
        .focus_return("inbox-toggle")
        .size(44.0, 44.0)
        .radius(12.0)
        .children((unread > 0).then(|| {
            rune::el()
                .key("inbox-unread-badge")
                .absolute(27.0, 9.0)
                .size(8.0, 8.0)
                .fill(theme::hex(theme::MOLTEN_BRIGHT))
                .radius(4.0)
                .a11y_hidden()
                .inert()
        }));
    if state.inbox.open {
        bell.fill(
            theme::hex(theme::SURFACE_ELEVATED).alpha(if preferences.matte() { 1.0 } else { 0.82 }),
        )
    } else {
        bell
    }
}

struct DrawerLayout {
    wide: bool,
    popout_active: bool,
    max_notifications_height: f32,
    transcript_collapsed: bool,
    corner_radius: f32,
}

pub(crate) fn drawer(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    preferences: crate::accessibility::ViewPreferences,
) -> Option<El> {
    if !state.inbox_modal_visible() {
        return None;
    }
    let [window_width, window_height] = cx.layout_size("kit-root").unwrap_or([640.0, 480.0]);
    let wide = window_width >= 820.0;
    let floating = wide && window_height >= FLOATING_DRAWER_MIN_HEIGHT;
    let (edge_inset, top_inset, corner_radius) = if floating {
        (
            FLOATING_DRAWER_GAP,
            crate::app::workspace_header_bottom(cx) + FLOATING_DRAWER_GAP,
            FLOATING_DRAWER_RADIUS,
        )
    } else {
        (0.0, 0.0, 0.0)
    };
    let panel_width = DRAWER_WIDTH.min(window_width - edge_inset * 2.0);
    let panel = panel(
        state,
        cx,
        kit,
        preferences,
        window_height - top_inset - edge_inset,
        corner_radius,
        panel_width,
    );
    let panel = material::inbox_surface(panel, false, preferences);
    let position = rune::row()
        .key("inbox-panel-position")
        .pin(Some(0.0), Some(top_inset), Some(0.0), Some(edge_inset))
        .child(dismiss_area("inbox-backdrop-left").grow(1.0).h_full())
        .child(panel)
        .children(floating.then(|| dismiss_area("inbox-backdrop-right").w(edge_inset).h_full()));
    let scrim_alpha = match (preferences.matte(), wide) {
        (true, true) => 0.28,
        (true, false) => 0.44,
        (false, true) => 0.12,
        (false, false) => 0.20,
    };
    let scrim = rune::el()
        .key("inbox-scrim")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(theme::hex(theme::BACKGROUND).alpha(scrim_alpha))
        .a11y_hidden();
    let popout = state
        .chat_popout_active()
        .then(|| chat_popout(state, cx, kit, preferences, panel_width + edge_inset));
    Some(
        rune::el()
            .key("inbox-layer")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .transition(rune::Transition::none())
            .instant_changes()
            .role("dialog")
            .label("Inbox")
            .focus_return(state.inbox_focus_return())
            .modal_tx(false, State::dismiss_inbox)
            .child(scrim)
            .children(floating.then(|| {
                dismiss_area("inbox-backdrop-top")
                    .absolute(0.0, 0.0)
                    .w_full()
                    .h(top_inset)
            }))
            .child(position)
            .children(floating.then(|| {
                dismiss_area("inbox-backdrop-bottom")
                    .pin(Some(0.0), None, Some(0.0), Some(0.0))
                    .h(edge_inset)
            }))
            .children(popout),
    )
}

pub(crate) fn dock(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    preferences: ViewPreferences,
    width: f32,
) -> El {
    let height = cx
        .layout_with("main-area", |rect| rect[3])
        .unwrap_or(MIN_DOCK_HEIGHT);
    let inline = state.inbox_uses_inline_assistant();
    let radius = if inline { ASSISTANT_DOCK_RADIUS } else { 0.0 };
    let panel = panel(state, cx, kit, preferences, height, radius, width);
    let panel = material::inbox_surface(panel, !inline, preferences);
    let dock = rune::col()
        .key("inbox-layer")
        .transition(rune::Transition::none())
        .instant_changes()
        .role("complementary")
        .label("Inbox")
        .focus_return(state.inbox_focus_return())
        .on_key(State::dismiss_docked_inbox_on_escape)
        .w(width)
        .h_full()
        .min_h(0.0);
    if inline {
        dock.child(panel.clip_rounded(radius))
    } else {
        dock.child(panel).children(
            state
                .chat_popout_active()
                .then(|| chat_popout(state, cx, kit, preferences, width)),
        )
    }
}

fn chat_popout(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    preferences: ViewPreferences,
    drawer_inset: f32,
) -> El {
    let frame = rune::col()
        .key("inbox-chat-popout")
        .role("region")
        .label("Assistant chat")
        .pin(
            None,
            None,
            Some(drawer_inset + FLOATING_DRAWER_GAP),
            Some(FLOATING_DRAWER_GAP),
        )
        .w(CHAT_POPOUT_WIDTH)
        .h(CHAT_POPOUT_HEIGHT)
        .radius(FLOATING_DRAWER_RADIUS)
        .on_press(|_: &mut State| {})
        .child(crate::inbox_qa::chat_popout(state, cx, kit, preferences));
    material::inbox_surface(frame, false, preferences)
}

fn panel(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    preferences: ViewPreferences,
    fallback_height: f32,
    corner_radius: f32,
    width: f32,
) -> El {
    let drawer_height = cx
        .layout_with("inbox-body", |rect| rect[3])
        .unwrap_or(fallback_height);
    let popout_active = state.chat_popout_active();
    let transcript_collapsed = state.inbox.transcript_collapsed && state.inbox_qa_visible();
    let max_notifications_height =
        if !state.inbox_qa_visible() || transcript_collapsed || popout_active {
            drawer_height
        } else if drawer_height <= SHORT_DRAWER_HEIGHT && state.has_inbox_qa_exchange() {
            // Leave room for the question and answer above the composer or worker status.
            (drawer_height * 0.5).min(SHORT_DRAWER_NOTIFICATION_LIMIT)
        } else {
            drawer_height * 0.5
        };
    body(
        state,
        cx,
        kit,
        preferences,
        DrawerLayout {
            wide: state.inbox.side_chat_available,
            popout_active,
            max_notifications_height,
            transcript_collapsed,
            corner_radius,
        },
    )
    .w(width)
    .max_w(width)
    .h_full()
    .min_h(0.0)
    .radius(corner_radius)
    .on_layout_tx(|state: &mut State, _, tx| {
        if std::mem::take(&mut state.inbox.focus_on_open)
            && state.inbox_is_docked()
            && tx.focused() != Some(CLOSE_TOGGLE)
        {
            tx.focus(CLOSE_TOGGLE, tx.focus_visible());
        } else {
            tx.live_only();
        }
    })
}

fn dismiss_area(key: &'static str) -> El {
    rune::el()
        .key(key)
        .a11y_hidden()
        .tab_index(-1)
        .on_press_tx(State::collapse_context_dock)
}

pub(crate) fn enter_from_below(el: El, preferences: ViewPreferences) -> El {
    enter(el, preferences, rune::Transition::offset(0.0, 6.0))
}

fn enter(el: El, preferences: ViewPreferences, transition: rune::Transition) -> El {
    if preferences.reduced_motion {
        return el;
    }
    let mut transition = crate::app::surface_transition(false, transition);
    transition.springs.exit = rune::Spring::NONE;
    // Only insertion moves. Retained drawer layout and controls still snap.
    el.animated_changes()
        .motion(rune::Spring::NONE)
        .transition(transition)
}

fn tab_strip(state: &State, kit: &Kit, preferences: ViewPreferences, active_jobs: usize) -> El {
    let unread = state.inbox.unread();
    let labeled = state.inbox_is_docked() || state.inbox_uses_inline_assistant();
    let inactive_hover =
        theme::hex(theme::SURFACE_ELEVATED).alpha(if preferences.matte() { 1.0 } else { 0.72 });
    let mut tabs = rune::row()
        .key("inbox-tab-list")
        .role("tablist")
        .label("Inbox views")
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0);
    for tab in DrawerTab::ALL {
        let active = state.inbox.tab == tab;
        let badge = match tab {
            DrawerTab::Services if active_jobs > 0 => Some((
                "inbox-tab-services-badge",
                active_jobs.to_string(),
                if active_jobs == 1 {
                    "active job"
                } else {
                    "active jobs"
                },
            )),
            DrawerTab::Notifications if unread > 0 => Some((
                "inbox-tab-notifications-badge",
                unread.to_string(),
                "unread",
            )),
            _ => None,
        };
        let label = badge.as_ref().map_or_else(
            || tab.label().to_owned(),
            |(_, count, purpose)| format!("{}, {count} {purpose}", tab.label()),
        );
        let fill = if active {
            theme::hex(theme::MOLTEN_SELECTION).alpha(if preferences.matte() { 1.0 } else { 0.88 })
        } else {
            rune::Color::TRANSPARENT
        };
        let border = if active {
            theme::hex(theme::MOLTEN_ACCENT).alpha(if preferences.matte() { 1.0 } else { 0.45 })
        } else {
            rune::Color::TRANSPARENT
        };
        let hover = if active {
            theme::hex(theme::MOLTEN_SELECTION)
        } else {
            inactive_hover
        };
        let icon_color = theme::hex(if active {
            theme::MOLTEN_ACCENT
        } else {
            theme::TEXT_MUTED
        });
        let button = rune::row()
            .key(tab.key())
            .role("tab")
            .label(label)
            .help(tab.label())
            .focusable(true)
            .tab_index(if active { 0 } else { -1 })
            .focus_selected(active)
            .focus_ring(2.0, 2.0, kit.c.border_focus)
            .grow(1.0)
            .min_w(0.0)
            .h(if labeled { 34.0 } else { 26.0 })
            .radius(8.0)
            .center()
            .gap(5.0)
            .fill(fill)
            .border(1.0, border)
            .hover(hover)
            .on_press_tx(move |state: &mut State, tx| {
                state.select_inbox_tab(tab, tx);
            })
            .on_key(move |state: &mut State, event, tx| {
                if event.mods != rune::Mods::default() {
                    return false;
                }
                match &event.key {
                    rune::Key::Left => {
                        let next = tab.prev();
                        state.select_inbox_tab(next, tx);
                        tx.focus(next.key(), tx.focus_visible());
                        true
                    }
                    rune::Key::Right => {
                        let next = tab.next();
                        state.select_inbox_tab(next, tx);
                        tx.focus(next.key(), tx.focus_visible());
                        true
                    }
                    rune::Key::Home => {
                        let next = DrawerTab::Services;
                        state.select_inbox_tab(next, tx);
                        tx.focus(next.key(), tx.focus_visible());
                        true
                    }
                    rune::Key::End => {
                        let next = DrawerTab::Notifications;
                        state.select_inbox_tab(next, tx);
                        tx.focus(next.key(), tx.focus_visible());
                        true
                    }
                    rune::Key::Enter => {
                        if !tx.key_repeat() {
                            state.select_inbox_tab(tab, tx);
                        }
                        true
                    }
                    rune::Key::Text(text) if text == " " => {
                        if !tx.key_repeat() {
                            state.select_inbox_tab(tab, tx);
                        }
                        true
                    }
                    _ => false,
                }
            })
            .child(rune::icon(tab.icon(), 14.0).color(icon_color).a11y_hidden())
            .children((labeled && tab != DrawerTab::Services).then(|| {
                rune::text(if tab == DrawerTab::Notifications {
                    "Inbox"
                } else {
                    tab.label()
                })
                .font(kit.ty.text_xsmall_medium)
                .color(icon_color)
                .shrink()
                .truncate()
                .a11y_hidden()
            }))
            .children(badge.map(|(key, count, _)| {
                rune::el()
                    .key(key)
                    .center()
                    .fill(theme::hex(theme::MOLTEN_BRIGHT))
                    .radius(8.0)
                    .px(4.5)
                    .h(15.0)
                    .a11y_hidden()
                    .child(
                        rune::text(count)
                            .font(kit.ty.text_xsmall_medium)
                            .color(theme::hex(theme::ON_ACCENT)),
                    )
            }));
        tabs = tabs.child(if labeled && tab == DrawerTab::Services {
            button.grow(0.0).w(37.0).min_w(37.0)
        } else {
            button
        });
    }
    rune::row()
        .key("inbox-tab-strip")
        .w_full()
        .px(12.0)
        .py(2.0)
        .gap(4.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::divider())
        .child(tabs)
        .child(
            IconButton::new(kit.glyph.close)
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .label("Close Inbox")
                .on_press_tx(State::collapse_context_dock)
                .build(kit)
                .key(CLOSE_TOGGLE)
                .autofocus()
                .on_key(|state: &mut State, event, tx| {
                    if event.key != rune::Key::Enter || event.mods != rune::Mods::default() {
                        return false;
                    }
                    if !tx.key_repeat() {
                        state.collapse_context_dock(tx);
                    }
                    true
                }),
        )
}

pub(crate) fn workstation_context_title(state: &State, kit: &Kit) -> El {
    let (health, tone) = crate::readiness_cards::connect_health(state);
    rune::col()
        .key("inbox-workstation-context-title")
        .w_full()
        .min_w(0.0)
        .gap(3.0)
        .child(crate::views::line("Workstation", kit).role("heading"))
        .child(
            rune::text(health)
                .font(kit.ty.small)
                .color(tone.fg())
                .wrap(),
        )
}

fn services_panel(
    state: &State,
    kit: &Kit,
    preferences: ViewPreferences,
    mut active_jobs: Vec<&ActivityJob>,
) -> El {
    let query = state.inbox.services_query.text.trim().to_lowercase();
    let scroll_offset = Rc::clone(&state.inbox.services_scroll);
    let hover_fill =
        theme::hex(theme::SURFACE_ELEVATED).alpha(if preferences.matte() { 1.0 } else { 0.72 });
    let total = active_jobs.len();
    if !query.is_empty() {
        active_jobs.retain(|row| {
            row.display_name().to_lowercase().contains(&query)
                || row.state.to_lowercase().contains(&query)
                || row.operation.to_lowercase().contains(&query)
        });
    }
    let matching = active_jobs.len();
    let count = if matching == total {
        total.to_string()
    } else {
        format!("{matching} of {total}")
    };
    let mut jobs_section = rune::col()
        .key("inbox-services-jobs")
        .w_full()
        .gap(4.0)
        .child(
            rune::row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(
                    rune::text("ACTIVE JOBS")
                        .role("heading")
                        .font(kit.ty.text_xsmall_medium)
                        .color(theme::hex(theme::TEXT_MUTED))
                        .grow(1.0),
                )
                .child(
                    rune::text(count)
                        .key("inbox-services-active-job-count")
                        .font(kit.ty.mono)
                        .color(theme::hex(theme::TEXT_MUTED)),
                ),
        );
    if active_jobs.is_empty() {
        jobs_section = jobs_section.child(
            rune::text(if query.is_empty() {
                "No active jobs."
            } else {
                "No matching jobs."
            })
            .font(kit.ty.small)
            .color(theme::hex(theme::TEXT_MUTED))
            .wrap(),
        );
    } else {
        for row in active_jobs {
            let job_id = row.id.clone();
            let job_id_key = row.id.clone();
            let name = row.display_name();
            let state_label = describe_job_state(&row.state);
            jobs_section = jobs_section.child(
                rune::row()
                    .key(format!("inbox-service-job-{}", row.id))
                    .role("button")
                    .focusable(true)
                    .focus_ring(2.0, 2.0, kit.c.border_focus)
                    .label(format!("{name}, {state_label}"))
                    .w_full()
                    .min_h(32.0)
                    .px(8.0)
                    .py(6.0)
                    .gap(8.0)
                    .center_y()
                    .radius(8.0)
                    .hover(hover_fill)
                    .on_press_tx(move |state: &mut State, tx| {
                        state.close_inbox_for_service_details(tx);
                        state.open_job(&job_id);
                    })
                    .on_key(move |state: &mut State, event, tx| {
                        let activate = event.key == rune::Key::Enter
                            || matches!(&event.key, rune::Key::Text(text) if text == " ");
                        if activate && event.mods == rune::Mods::default() {
                            if !tx.key_repeat() {
                                state.close_inbox_for_service_details(tx);
                                state.open_job(&job_id_key);
                            }
                            return true;
                        }
                        false
                    })
                    .child(
                        rune::text(name)
                            .font(kit.ty.small)
                            .color(theme::hex(theme::TEXT_PRIMARY))
                            .grow(1.0)
                            .min_w(0.0)
                            .wrap()
                            .a11y_hidden(),
                    )
                    .child(
                        rune::text(state_label)
                            .font(kit.ty.mono)
                            .color(theme::hex(theme::ACCENT))
                            .a11y_hidden(),
                    ),
            );
        }
    }

    let checks: Vec<_> = match &state.readiness {
        crate::app::Load::Ready(readiness) => readiness
            .checks
            .iter()
            .filter(|check| {
                check.id != ReadinessCheckId::ClassifierTraining
                    && state.readiness_check_applies(check)
            })
            .filter(|check| {
                query.is_empty()
                    || readiness_name(check.id).to_lowercase().contains(&query)
                    || readiness_word(check.state).to_lowercase().contains(&query)
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut checks_section = rune::col()
        .key("inbox-services-checks")
        .w_full()
        .gap(4.0)
        .child(
            rune::row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(
                    rune::text("SERVICES")
                        .role("heading")
                        .font(kit.ty.text_xsmall_medium)
                        .color(theme::hex(theme::TEXT_MUTED))
                        .grow(1.0),
                )
                .child(
                    rune::text(checks.len().to_string())
                        .font(kit.ty.mono)
                        .color(theme::hex(theme::TEXT_MUTED)),
                ),
        );
    if checks.is_empty() {
        checks_section = checks_section.child(
            rune::text(if query.is_empty() {
                "No service checks available."
            } else {
                "No matching services."
            })
            .font(kit.ty.small)
            .color(theme::hex(theme::TEXT_MUTED))
            .wrap(),
        );
    } else {
        for check in checks {
            let check_id = check.id;
            let name = readiness_name(check_id);
            let word = readiness_word(check.state);
            let tone = readiness_tone(check.state);
            checks_section = checks_section.child(
                rune::row()
                    .key(format!("inbox-service-check-{}", check_id.as_str()))
                    .role("button")
                    .focusable(true)
                    .focus_ring(2.0, 2.0, kit.c.border_focus)
                    .label(format!("{name}, {word}"))
                    .w_full()
                    .min_h(32.0)
                    .px(8.0)
                    .py(6.0)
                    .gap(8.0)
                    .center_y()
                    .radius(8.0)
                    .hover(hover_fill)
                    .on_press_tx(move |state: &mut State, tx| {
                        state.close_inbox_for_service_details(tx);
                        state.open_readiness_notice(check_id, tx);
                    })
                    .on_key(move |state: &mut State, event, tx| {
                        let activate = event.key == rune::Key::Enter
                            || matches!(&event.key, rune::Key::Text(text) if text == " ");
                        if activate && event.mods == rune::Mods::default() {
                            if !tx.key_repeat() {
                                state.close_inbox_for_service_details(tx);
                                state.open_readiness_notice(check_id, tx);
                            }
                            return true;
                        }
                        false
                    })
                    .child(status_dot(tone))
                    .child(
                        rune::text(name)
                            .font(kit.ty.small)
                            .color(theme::hex(theme::TEXT_PRIMARY))
                            .grow(1.0)
                            .min_w(0.0)
                            .wrap()
                            .a11y_hidden(),
                    )
                    .child(
                        rune::text(word)
                            .font(kit.ty.small)
                            .color(tone.fg())
                            .a11y_hidden(),
                    ),
            );
        }
    }

    rune::col()
        .key(SERVICES_SCROLL)
        .role("region")
        .label("Services and active jobs")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .on_scroll_offset(move |position| scroll_offset.set(position.offset[1]))
        .child(
            rune::col()
                .w_full()
                .px(14.0)
                .py(10.0)
                .gap(12.0)
                .child(jobs_section)
                .child(checks_section),
        )
}

pub(crate) fn notification_search(state: &State) -> rune_kit::TextInput {
    rune_kit::TextInput::new(&state.inbox.query)
        .label("Filter notifications")
        .placeholder("Search Inbox")
        .on_edit(|state: &mut State| &mut state.inbox.query)
}

fn services_search(state: &State) -> rune_kit::TextInput {
    rune_kit::TextInput::new(&state.inbox.services_query)
        .label("Filter jobs and services")
        .placeholder("Filter jobs & services…")
        .on_edit(|state: &mut State| &mut state.inbox.services_query)
}

fn active_service_jobs(state: &State) -> Vec<&ActivityJob> {
    state
        .scoped_jobs
        .iter_rows()
        .filter(|row| job_is_active(&row.state))
        .collect()
}

pub(crate) fn services_view(state: &State, kit: &Kit, preferences: ViewPreferences) -> El {
    let filter = services_search(state)
        .build(kit)
        .key("inbox-services-filter")
        .w_full();
    rune::col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            rune::col()
                .w_full()
                .px(14.0)
                .pt(8.0)
                .pb(4.0)
                .child(material::glass_control(filter, preferences)),
        )
        .child(services_panel(
            state,
            kit,
            preferences,
            active_service_jobs(state),
        ))
}

pub(crate) fn notification_rows(state: &State, kit: &Kit, preferences: ViewPreferences) -> El {
    let inbox = &state.inbox;
    let mut rows = rune::col().key("inbox-list").gap(6.0);
    if let Some(error) = inbox.history.error {
        rows = rows.child(
            rune::text(error)
                .key("inbox-notification-error")
                .role("alert")
                .font(kit.ty.small)
                .color(StatusTone::Err.fg())
                .wrap(),
        );
    }
    let groups = inbox.filtered_groups();
    if groups.is_empty() {
        rows = rows.child(
            rune::text(if inbox.search_query().is_empty() {
                "Job, readiness and connection changes appear here."
            } else {
                "No notifications match this search."
            })
            .key("inbox-empty")
            .font(kit.ty.small)
            .color(theme::hex(theme::TEXT_MUTED))
            .wrap(),
        );
    }
    let mut last_section = "";
    for group in groups {
        let section = if state.clock - group.latest_item().at < DAY_SECONDS {
            "Past 24 hours"
        } else {
            "Earlier"
        };
        if section != last_section {
            rows = rows.child(
                rune::text(section)
                    .key(format!("inbox-time-{}", group.topic.key()))
                    .role("heading")
                    .font(kit.ty.small_medium)
                    .color(theme::hex(theme::TEXT_MUTED)),
            );
            last_section = section;
        }
        rows = rows.child(group_view(&group, state, kit, preferences));
    }
    rows
}

fn body(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    preferences: ViewPreferences,
    layout: DrawerLayout,
) -> El {
    let inbox = &state.inbox;
    let active_jobs = active_service_jobs(state);
    let active_job_count = active_jobs.len();
    let filter = match inbox.tab {
        DrawerTab::Notifications => Some((notification_search(state), "inbox-filter")),
        DrawerTab::Services => Some((services_search(state), "inbox-services-filter")),
        DrawerTab::Assistant => None,
    }
    .map(|(input, key)| {
        let input = input
            .on_key(State::dismiss_docked_inbox_on_escape)
            .build(kit)
            .key(key)
            .w_full();
        rune::col()
            .w_full()
            .px(14.0)
            .pt(8.0)
            .pb(4.0)
            .child(material::glass_control(input, preferences))
    });
    let (content, bottom) = match inbox.tab {
        DrawerTab::Notifications => {
            let rows = notification_rows(state, kit, preferences);
            let scroll_offset = Rc::clone(&inbox.notifications_scroll);
            let mark_read = state.inbox_is_docked().then(|| {
                Button::new("Mark read")
                    .variant(ButtonVariant::Ghost)
                    .disabled(state.inbox.unread() == 0)
                    .on_press(State::mark_workstation_notices_read)
                    .build(kit)
                    .label("Mark all Workstation notices read")
                    .key("inbox-mark-all-read")
                    .self_start()
            });
            let notifications = rune::col()
                .key(NOTIFICATIONS_SCROLL)
                .role("region")
                .label("Notifications")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .scroll_anchor()
                .on_scroll_offset(move |position| scroll_offset.set(position.offset[1]))
                .child(
                    rune::col()
                        .w_full()
                        .px(12.0)
                        .py(4.0)
                        .gap(4.0)
                        .children(mark_read)
                        .child(rows),
                );
            let notifications = if state.inbox_uses_inline_assistant() {
                notifications
            } else {
                notifications.max_h(layout.max_notifications_height)
            };
            let transcript = (!state.inbox_uses_inline_assistant()
                && state.inbox_qa_visible()
                && !layout.transcript_collapsed
                && !layout.popout_active)
                .then(|| {
                    const PADDING: f32 = 12.0;
                    let chat = crate::inbox_qa::exchange(state, cx, kit, preferences, PADDING);
                    rune::col()
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .children(chat.is_some().then(|| {
                            rune::rule(1.0, theme::divider())
                                .key("inbox-chat-divider")
                                .w_full()
                                .a11y_hidden()
                        }))
                        .child(crate::inbox_qa::transcript_header(state, kit))
                        .child(crate::inbox_qa::transcript_scroll(state, chat, PADDING))
                        .children(crate::inbox_qa::transcript_footer(
                            state,
                            cx,
                            kit,
                            preferences,
                        ))
                });
            let content = rune::col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(notifications)
                .children(transcript);
            let bottom = if layout.popout_active || state.inbox_uses_inline_assistant() {
                None
            } else if layout.transcript_collapsed {
                Some(
                    material::glass(
                        crate::inbox_qa::transcript_header(state, kit),
                        GlassSurface::Composer,
                        preferences,
                    )
                    .backdrop_blur(0.0),
                )
            } else {
                crate::inbox_qa::footer(state, kit, preferences)
            };
            (content, bottom)
        }
        DrawerTab::Services => (services_panel(state, kit, preferences, active_jobs), None),
        DrawerTab::Assistant => (
            crate::inbox_qa::assistant_tab_panel(state, cx, kit, preferences, layout.wide),
            None,
        ),
    };

    let content = content
        .instant_changes()
        .transition(rune::Transition::none());
    let mut tab_content = rune::col()
        .key(format!("{}-content", inbox.tab.key()))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(content);
    if preferences.reduced_motion || inbox.tab_entry_offset == 0.0 {
        tab_content = tab_content.transition(rune::Transition::none());
    } else {
        let mut transition = rune::Transition::offset(inbox.tab_entry_offset, 0.0);
        transition.insertion.opacity = 0.88;
        tab_content = tab_content
            .animated_changes()
            .transition(transition.springs(rune::SpringPair::new(
                rune::Spring::new(0.08, 0.0),
                rune::Spring::NONE,
            )));
    }
    let has_bottom = bottom.is_some();
    rune::col()
        .key("inbox-body")
        .child(
            rune::col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .children(state.inbox_is_docked().then(|| {
                    workstation_context_title(state, kit)
                        .px(14.0)
                        .pt(10.0)
                        .pb(6.0)
                }))
                .child(if state.inbox_contextual_surface() {
                    crate::inbox_qa::contextual_header(state, kit, preferences)
                } else {
                    tab_strip(state, kit, preferences, active_job_count)
                })
                .children(filter)
                .child(
                    rune::col()
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .clip_rounded(0.0)
                        .child(tab_content),
                ),
        )
        .children(has_bottom.then(|| rune::rule(1.0, theme::divider()).w_full().a11y_hidden()))
        .children(
            bottom.map(|footer| {
                footer.corners([0.0, 0.0, layout.corner_radius, layout.corner_radius])
            }),
        )
}

fn group_view(group: &Group<'_>, state: &State, kit: &Kit, preferences: ViewPreferences) -> El {
    let key = group.topic.key();
    let expanded = state.inbox.expanded.contains(group.topic);
    let toggle_key = format!("{key}-toggle");
    let group_toggle_key = toggle_key.clone();
    let topic = group.topic.clone();
    let mark_topic = topic.clone();
    let mark_focus = toggle_key.clone();
    let latest = group.latest_item();
    let count = format!("{} unread", group.unread);
    let age = age_label(state.clock, latest.at);
    let with_context = state.venture_notices_visible();
    let summary = (with_context && latest.title != group.title).then_some(latest.title.as_str());
    let label = summary.map_or_else(
        || format!("{}, {count}, {age}", group.title),
        |summary| format!("Workstation, {}, {summary}, {count}, {age}", group.title),
    );
    let hover_fill =
        theme::hex(theme::SURFACE_ELEVATED).alpha(if preferences.matte() { 1.0 } else { 0.72 });
    let trigger = rune::row()
        .key(toggle_key)
        .role("button")
        .focusable(true)
        .label(label)
        .expanded(expanded)
        .grow(1.0)
        .min_w(0.0)
        .min_h(32.0)
        .px(10.0)
        .py(4.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .hover(hover_fill)
        .on_press_tx(move |state: &mut State, tx| {
            state.inbox.toggle_group(&topic);
            state.drive_job_notice_history();
            tx.keep_on_screen(group_toggle_key.clone());
        })
        .child(status_dot(latest.tone))
        .child(
            rune::col()
                .min_w(0.0)
                .grow(1.0)
                .gap(2.0)
                .a11y_hidden()
                .children(with_context.then(|| {
                    rune::text("Workstation")
                        .font(kit.ty.text_xsmall_medium)
                        .color(theme::hex(theme::TEXT_MUTED))
                }))
                .child(
                    rune::text(group.title.to_owned())
                        .font(kit.ty.small_medium)
                        .color(theme::hex(theme::TEXT_PRIMARY))
                        .wrap(),
                )
                .children(summary.map(|summary| {
                    rune::text(summary)
                        .font(kit.ty.text_xsmall)
                        .color(theme::hex(theme::TEXT_SECONDARY))
                        .wrap()
                })),
        )
        .child(
            rune::col()
                .gap(2.0)
                .a11y_hidden()
                .child(
                    rune::text(count)
                        .font(kit.ty.small_medium)
                        .color(theme::hex(if group.unread == 0 {
                            theme::TEXT_MUTED
                        } else {
                            theme::MOLTEN_ACCENT
                        })),
                )
                .child(
                    rune::text(age_label(state.clock, latest.at))
                        .font(kit.ty.small)
                        .color(theme::hex(theme::TEXT_MUTED)),
                ),
        )
        .child(
            rune::icon(
                if expanded {
                    &icons::CHEVRON_DOWN
                } else {
                    &icons::CHEVRON_RIGHT
                },
                12.0,
            )
            .color(theme::hex(theme::TEXT_SECONDARY))
            .a11y_hidden(),
        );
    let mark = IconButton::new(kit.glyph.check)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::ExtraLarge)
        .label(format!("Mark {} notifications as read", group.title))
        .help("Mark group as read")
        .disabled(group.unread == 0)
        .on_press_tx(move |state: &mut State, tx| {
            state.inbox.mark_group_read(&mark_topic);
            state.drive_job_notice_history();
            tx.focus(mark_focus.clone(), tx.focus_visible());
            tx.keep_on_screen(mark_focus.clone());
        })
        .build(kit)
        .key(format!("{key}-mark-read"));
    let header = rune::row()
        .key("inbox-group-header")
        .w_full()
        .center_y()
        .pr(6.0)
        .child(trigger)
        .child(mark);
    let border = theme::hex(if preferences.matte() {
        theme::BORDER_CONTROL
    } else {
        theme::BORDER_SUBTLE
    });
    let card = rune::col()
        .key("card")
        .w_full()
        .radius(10.0)
        .instant_changes()
        .transition(rune::Transition::none())
        .child(header);
    // The popover samples the backdrop once. Its stacked cards share the elevated tint
    // and rim without repeatedly blurring the same scene.
    let mut card = material::glass(card, GlassSurface::Overlay, preferences).backdrop_blur(0.0);
    if expanded {
        for item in &group.items {
            card = card.child(row(item, state, kit, preferences));
        }
    }
    let mut entry = rune::col().key(key).w_full().child(card);
    if !expanded && group.items.len() > 1 {
        for (key, inset) in [("near-lip", 7.0), ("far-lip", 13.0)] {
            entry = entry.child(
                rune::row().key(key).w_full().px(inset).a11y_hidden().child(
                    rune::el()
                        .grow(1.0)
                        .h(3.0)
                        .radius(2.0)
                        .fill(
                            theme::hex(theme::SURFACE_RAISED).alpha(if preferences.matte() {
                                1.0
                            } else {
                                0.82
                            }),
                        )
                        .border_sides([0.0, 1.0, 1.0, 1.0], border),
                ),
            );
        }
    }
    if expanded {
        entry
    } else {
        enter_from_below(entry, preferences)
    }
}

fn status_dot(tone: StatusTone) -> El {
    rune::el()
        .size(6.0, 6.0)
        .radius(3.0)
        .fill(tone.fg())
        .a11y_hidden()
}

fn view_status_button(notice_id: u64, check: ReadinessCheckId, kit: &Kit) -> El {
    IconButton::new(&icons::SHIELD_CHECK)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Large)
        .label("View status")
        .help("View this readiness check")
        .on_press_tx(move |state: &mut State, tx| {
            if !state.visible_inbox_notice(notice_id, &Topic::Readiness(check)) {
                return;
            }
            state.enter_workstation_notice(tx);
            state.close_inbox(tx);
            state.open_readiness_notice(check, tx);
        })
        .build(kit)
        .key(format!("inbox-item-{notice_id}-action"))
}

fn open_job_logs_button(notice_id: u64, job: String, kit: &Kit) -> El {
    IconButton::new(&rune_kit::glyphs::FILE_TEXT)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Large)
        .label("Open job logs")
        .help("View this job’s operational logs")
        .on_press_tx(move |state: &mut State, tx| {
            if !state.visible_inbox_notice(notice_id, &Topic::Job(job.clone()))
                || state.registration.context.is_none()
                || !state.permission(Permission::ReadWorkstationActivity)
            {
                return;
            }
            state.enter_workstation_notice(tx);
            state.close_inbox(tx);
            state.setup_gateway = false;
            state.open_job(&job);
            state.reveal_operational_logs();
        })
        .build(kit)
        .key(format!("inbox-item-{notice_id}-action"))
}

fn delete_job_notice_button(notice_id: u64, busy: bool, kit: &Kit) -> El {
    IconButton::new(kit.glyph.close)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Large)
        .label("Delete job notification")
        .help("Delete this notification permanently")
        .disabled(busy)
        .on_press_tx(move |state: &mut State, tx| state.delete_job_notice(notice_id, tx))
        .build(kit)
        .key(format!("inbox-item-{notice_id}-delete"))
}

fn contextual_action(
    item: &Item,
    suffix: &str,
    label: &str,
    kit: &Kit,
    run: impl Fn(&mut State, &str, &mut Tx) + Clone + 'static,
) -> El {
    let id = item.id;
    let topic = item.topic.clone();
    let key = format!("inbox-item-{id}-{suffix}");
    let opener = key.clone();
    let activate = move |state: &mut State, tx: &mut Tx| {
        if state.visible_inbox_notice(id, &topic) {
            state.enter_workstation_notice(tx);
            run(state, &opener, tx);
        }
    };
    let activate_key = activate.clone();
    Button::new(label)
        .variant(ButtonVariant::Ghost)
        .on_press_tx(activate)
        .build(kit)
        .key(key)
        .on_key(move |state: &mut State, event, tx| {
            if event.mods != rune::Mods::default()
                || (event.key != Key::Enter
                    && !matches!(&event.key, Key::Text(text) if text == " "))
            {
                return false;
            }
            if !tx.key_repeat() {
                activate_key(state, tx);
            }
            true
        })
}

fn contextual_actions(item: &Item, state: &State, kit: &Kit) -> Option<El> {
    let mut actions = rune::row().gap(6.0).flex_wrap().px(8.0).pb(4.0);
    match &item.topic {
        Topic::Import(revision)
            if state
                .analysis_import_issue()
                .is_some_and(|(current, _)| current == *revision) =>
        {
            let revision = *revision;
            actions = actions.child(contextual_action(
                item,
                "fix",
                "Fix import",
                kit,
                move |state, opener, tx| {
                    state.repair_analysis_import_from_inbox(revision, opener.to_owned(), tx);
                },
            ));
        }
        Topic::Job(job) if state.inbox_review_available(job) => {
            let job_id = job.clone();
            actions = actions.child(contextual_action(
                item,
                "review",
                "Review product",
                kit,
                move |state, opener, tx| {
                    if state.inbox_review_available(&job_id) {
                        state.review_inbox_analysis_job(&job_id, opener.to_owned(), tx);
                    }
                },
            ));
        }
        _ => return None,
    }
    Some(actions)
}

fn row(item: &Item, state: &State, kit: &Kit, preferences: ViewPreferences) -> El {
    let id = item.id;
    let expanded = state.inbox.selected == Some(id);
    let row_key = format!("inbox-item-{id}-row");
    let toggle_key = row_key.clone();
    let age = age_label(state.clock, item.at);
    let entry = rune::col()
        .key(format!("inbox-item-{id}"))
        .w_full()
        .px(12.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::divider());
    let hover_fill =
        theme::hex(theme::SURFACE_ELEVATED).alpha(if preferences.matte() { 1.0 } else { 0.72 });
    let action = match &item.topic {
        Topic::Readiness(check) => Some(view_status_button(id, *check, kit)),
        Topic::Job(job)
            if state.registration.context.is_some()
                && state.permission(Permission::ReadWorkstationActivity) =>
        {
            Some(open_job_logs_button(id, job.clone(), kit))
        }
        _ => None,
    };
    let trigger = rune::row()
        .key(row_key)
        .role("button")
        .focusable(true)
        .label(format!(
            "{}, {}, {}",
            if item.read { "Read" } else { "Unread" },
            item.title,
            age
        ))
        .expanded(expanded)
        .grow(1.0)
        .min_w(0.0)
        .min_h(36.0)
        .px(8.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .hover(hover_fill)
        .on_press_tx(move |state: &mut State, tx| {
            state.inbox.select(id);
            state.drive_job_notice_history();
            tx.keep_on_screen(toggle_key.clone());
        })
        .child(
            rune::el()
                .size(6.0, 6.0)
                .a11y_hidden()
                .children((!item.read).then(|| {
                    status_dot(StatusTone::Accent).key(format!("inbox-item-{id}-unread"))
                })),
        )
        .child(
            rune::text(item.title.clone())
                .font(if item.read {
                    kit.ty.small
                } else {
                    kit.ty.small_medium
                })
                .color(theme::hex(theme::TEXT_PRIMARY))
                .min_w(0.0)
                .grow(1.0)
                .wrap()
                .a11y_hidden(),
        )
        .child(
            rune::text(age)
                .font(kit.ty.small)
                .color(theme::hex(theme::TEXT_MUTED))
                .a11y_hidden(),
        );
    let mut content = rune::col()
        .w_full()
        .instant_changes()
        .transition(rune::Transition::none())
        .child(
            rune::row()
                .w_full()
                .center_y()
                .child(trigger)
                .children(action)
                .children(crate::activity_triage::explain_notice_button(
                    state, id, kit,
                ))
                .children(item.job_notice.as_ref().map(|_| {
                    delete_job_notice_button(id, state.inbox.history.deleting.is_some(), kit)
                })),
        )
        .children(contextual_actions(item, state, kit));
    if !expanded {
        return enter_from_below(entry.child(content), preferences);
    }
    content = content.child(
        rune::col()
            .key(format!("inbox-item-{id}-detail"))
            .gap(5.0)
            .px(12.0)
            .pb(8.0)
            .child(
                rune::text(item.detail.clone())
                    .font(kit.ty.small)
                    .color(theme::hex(theme::TEXT_SECONDARY))
                    .wrap(),
            ),
    );
    enter_from_below(entry.child(content), preferences)
}

fn seed_drawer(inbox: &mut Inbox, now: f64) {
    let connection = Topic::Connection;
    let readiness = Topic::Readiness(ReadinessCheckId::ActorSearch);
    let job = Topic::Job("fixture-index-job".into());
    let job_title = "Scheduled maintenance for the synthetic regional actor catalogue";
    inbox.push(
        connection.clone(),
        "Connection".into(),
        "Connected".into(),
        "The connection to the backend is ready.".into(),
        now - 25.0 * 3600.0,
        StatusTone::Ok,
    );
    inbox.mark_group_read(&connection);
    inbox.push(
        readiness.clone(),
        "Actor search".into(),
        crate::readiness_cards::ACTOR_INDEX_CATCH_UP.into(),
        "The index is warming up after backend startup. You can keep using the other workstation tools.".into(),
        now - 120.0,
        StatusTone::Info,
    );
    inbox.push(
        job.clone(),
        job_title.into(),
        "Job completed".into(),
        format!("{job_title} is complete. Open Jobs for details."),
        now - 120.0,
        StatusTone::Ok,
    );
    inbox.push(
        readiness.clone(),
        "Actor search".into(),
        "Actor search is ready".into(),
        "Actor search changed from running to ready.".into(),
        now - 28.0,
        StatusTone::Ok,
    );
    inbox.expanded.extend([readiness, job]);
    inbox.selected = inbox.items.get(1).map(|item| item.id);
    inbox.open = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(scope: u64, link: Link) -> Observation {
        Observation {
            scope,
            link,
            ..Observation::default()
        }
    }

    fn job(id: &str, state: &str) -> (String, String, String) {
        (id.into(), format!("Title {id}"), state.into())
    }

    #[test]
    fn assistant_notification_summary_ranks_unread_severity_and_omits_private_jobs() {
        use QaInboxNotificationSeverity::{Critical, Informational, Warning};
        use QaInboxNotificationTopic::{Connection, Jobs, Readiness};

        let mut inbox = Inbox::default();
        for (topic, tone, read, private) in [
            (Topic::Connection, StatusTone::Err, true, false),
            (Topic::Connection, StatusTone::Warn, false, false),
            (
                Topic::Readiness(ReadinessCheckId::ActorSearch),
                StatusTone::Err,
                false,
                false,
            ),
            (
                Topic::Readiness(ReadinessCheckId::Registration),
                StatusTone::Ok,
                false,
                false,
            ),
            (
                Topic::Job("shared-1".into()),
                StatusTone::Info,
                false,
                false,
            ),
            (
                Topic::Job("shared-2".into()),
                StatusTone::Info,
                false,
                false,
            ),
            (Topic::Job("private-1".into()), StatusTone::Err, false, true),
        ] {
            inbox.push(
                topic,
                "Private display title".into(),
                "Private item title".into(),
                "Untrusted item detail".into(),
                0.0,
                tone,
            );
            let item = inbox.items.back_mut().unwrap();
            item.read = read;
            item.private_job = private;
        }
        let groups = inbox.assistant_notifications(true);
        assert_eq!(
            groups,
            [
                QaInboxNotificationGroup::new(
                    Readiness(ReadinessCheckId::ActorSearch),
                    Critical,
                    1,
                    1
                ),
                QaInboxNotificationGroup::new(Connection, Warning, 1, 2),
                QaInboxNotificationGroup::new(Jobs, Informational, 2, 2),
            ]
        );
        let serialized = serde_json::to_string(&groups).unwrap();
        assert_eq!(
            inbox.assistant_notifications(false),
            [
                groups[0],
                groups[1],
                QaInboxNotificationGroup::new(
                    Readiness(ReadinessCheckId::Registration),
                    Informational,
                    1,
                    1,
                ),
            ]
        );
        for private_value in ["private-1", "shared-1", "Private", "Untrusted"] {
            assert!(!serialized.contains(private_value));
        }
    }

    #[test]
    fn first_observation_is_only_a_baseline() {
        let mut inbox = Inbox::default();
        let mut first = obs(1, Link::Connected);
        first.jobs = vec![job("a", "completed")];
        first.checks = vec![(ReadinessCheckId::Jobs, ReadinessState::NotReady)];
        assert!(!inbox.observe(1.0, first));
        assert_eq!(inbox.unread(), 0);
    }

    #[test]
    fn a_job_leaving_active_state_is_recorded_once() {
        let mut inbox = Inbox::default();
        let mut base = obs(1, Link::Connected);
        base.jobs = vec![job("a", "running")];
        inbox.observe(1.0, base.clone());
        let mut done = base.clone();
        done.jobs = vec![job("a", "completed")];
        assert!(inbox.observe(2.0, done.clone()));
        assert!(!inbox.observe(3.0, done));
        assert_eq!(inbox.unread(), 1);
        let item = inbox.items().next().expect("item");
        assert_eq!(item.title, "Job completed");
        assert!(item.detail.contains("Title a"));
        // The same job transition after a flap is not recorded twice.
        let mut again = base.clone();
        again.jobs = vec![job("a", "running")];
        inbox.observe(4.0, again);
        let mut finished = base;
        finished.jobs = vec![job("a", "completed")];
        assert!(!inbox.observe(5.0, finished));
        assert_eq!(inbox.items().count(), 1);
    }

    #[test]
    fn a_job_first_seen_finished_is_not_announced() {
        let mut inbox = Inbox::default();
        inbox.observe(1.0, obs(1, Link::Connected));
        let mut later = obs(1, Link::Connected);
        later.jobs = vec![job("old", "failed")];
        assert!(!inbox.observe(2.0, later));
    }

    #[test]
    fn connection_and_readiness_changes_use_fixed_text_only() {
        let mut inbox = Inbox::default();
        let mut base = obs(1, Link::Connecting);
        base.checks = vec![(ReadinessCheckId::ActorSearch, ReadinessState::Ready)];
        inbox.observe(1.0, base);
        let mut next = obs(1, Link::Connected);
        next.checks = vec![(ReadinessCheckId::ActorSearch, ReadinessState::Degraded)];
        assert!(inbox.observe(2.0, next));
        let titles: Vec<_> = inbox.items().map(|item| item.title.clone()).collect();
        assert_eq!(titles, ["Actor search is degraded", "Connected"]);
        let failed = obs(1, Link::Failed);
        inbox.observe(3.0, failed);
        let latest = inbox.items().next().expect("item");
        assert_eq!(latest.title, "Connection failed");
        assert!(!latest.detail.contains("http"));
    }

    #[test]
    fn running_and_unknown_readiness_flaps_stay_quiet() {
        let mut inbox = Inbox::default();
        let mut base = obs(1, Link::Connected);
        base.checks = vec![(ReadinessCheckId::Jobs, ReadinessState::Unknown)];
        inbox.observe(1.0, base);
        let mut next = obs(1, Link::Connected);
        next.checks = vec![(ReadinessCheckId::Jobs, ReadinessState::Running)];
        assert!(!inbox.observe(2.0, next));
    }

    #[test]
    fn a_new_authority_clears_items_and_selection() {
        let mut inbox = Inbox::default();
        let mut base = obs(1, Link::Connected);
        base.jobs = vec![job("a", "running")];
        inbox.observe(1.0, base.clone());
        let mut done = base.clone();
        done.jobs = vec![job("a", "completed")];
        inbox.observe(2.0, done);
        let id = inbox.items().next().expect("item").id;
        inbox.select(id);
        assert!(inbox.selected.is_some());
        let mut other = obs(2, Link::Connected);
        other.jobs = vec![job("a", "running")];
        assert!(inbox.observe(3.0, other));
        assert_eq!(inbox.items().count(), 0);
        assert!(inbox.selected.is_none());
    }

    #[test]
    fn retention_is_capped_and_oldest_goes_first() {
        let mut inbox = Inbox::default();
        let mut base = obs(1, Link::Connected);
        base.jobs = (0..MAX_ITEMS + 10)
            .map(|n| job(&n.to_string(), "running"))
            .collect();
        inbox.observe(0.0, base.clone());
        let mut done = base;
        done.jobs = (0..MAX_ITEMS + 10)
            .map(|n| job(&n.to_string(), "completed"))
            .collect();
        inbox.observe(1.0, done);
        assert_eq!(inbox.items().count(), MAX_ITEMS);
        assert!(inbox.items().all(|item| !item.detail.contains("Title 0 ")));
    }

    #[test]
    fn groups_use_latest_item_without_reordering_when_read() {
        let mut inbox = Inbox::default();
        seed_drawer(&mut inbox, 900.0);
        let actor = Topic::Readiness(ReadinessCheckId::ActorSearch);
        let job = Topic::Job("fixture-index-job".into());

        let groups = inbox.groups();
        assert_eq!(
            groups.iter().map(|group| group.topic).collect::<Vec<_>>(),
            [&actor, &job, &Topic::Connection],
        );
        assert_eq!(groups[0].unread, 2);
        let [latest, earliest] = groups[0].items.as_slice() else {
            panic!("two ordered actor notifications");
        };
        assert!(earliest.at < latest.at);
        let earliest_at = earliest.at;
        assert_eq!(earliest_at, groups[1].items[0].at);
        let earliest_id = earliest.id;
        let latest_id = latest.id;
        inbox.toggle_group(&actor);
        assert_eq!(inbox.selected, None);
        assert_eq!(inbox.unread(), 2);
        let groups = inbox.groups();
        assert_eq!(groups[0].topic, &actor);
        assert_eq!(groups[1].topic, &job);
        assert_eq!(groups[0].unread, 1);
        assert!(!groups[0].latest_item().read);

        inbox.toggle_group(&actor);
        inbox.select(latest_id);
        inbox.toggle_group(&job);
        assert_eq!(inbox.selected, Some(latest_id));
        assert_eq!(inbox.unread(), 2);
        inbox.select(earliest_id);
        assert_eq!(inbox.selected, Some(earliest_id));
        assert_eq!(inbox.unread(), 1);
        assert_eq!(inbox.groups()[0].topic, &actor);
        inbox.mark_group_read(&job);
        assert_eq!(inbox.unread(), 0);
        assert_eq!(inbox.groups()[0].topic, &actor);

        let latest_at = inbox.groups()[0].latest_item().at;
        inbox.push(
            Topic::Connection,
            "Connection".into(),
            "Connected".into(),
            "The connection to the backend is ready.".into(),
            latest_at,
            StatusTone::Ok,
        );
        inbox.mark_group_read(&Topic::Connection);
        inbox.push(
            job.clone(),
            "Actor index".into(),
            "Job completed".into(),
            "The actor index is ready.".into(),
            earliest_at,
            StatusTone::Ok,
        );
        let groups = inbox.groups();
        assert_eq!(
            groups.iter().map(|group| group.topic).collect::<Vec<_>>(),
            [&Topic::Connection, &actor, &job],
        );
        assert_eq!(groups[0].unread, 0);
        assert_eq!(groups[2].unread, 1);
        let [newer, older] = groups[2].items.as_slice() else {
            panic!("two actor index notifications at the same time");
        };
        assert_eq!(newer.at, older.at);
        assert!(newer.id > older.id);
        assert_eq!(groups[2].title, "Actor index");
    }

    #[test]
    fn background_actor_progress_requires_catch_up_evidence() {
        for catching_up in [false, true] {
            let mut inbox = Inbox::default();
            let mut base = obs(1, Link::Connected);
            base.checks = vec![(ReadinessCheckId::ActorSearch, ReadinessState::Unknown)];
            inbox.observe(0.0, base.clone());

            base.actor_index_catching_up = catching_up;
            base.checks[0].1 = ReadinessState::Running;
            assert_eq!(inbox.observe(1.0, base), catching_up);
            if !catching_up {
                assert_eq!(inbox.unread(), 0);
            } else {
                let item = inbox.items().next().expect("actor readiness item");
                assert_eq!(item.topic, Topic::Readiness(ReadinessCheckId::ActorSearch));
                assert_eq!(item.title, crate::readiness_cards::ACTOR_INDEX_CATCH_UP);
            }
        }
    }

    #[test]
    fn actor_search_running_on_an_unseeded_workstation_does_not_notify() {
        use fleetworks_contracts::readiness::ReadinessCheck;
        use fleetworks_contracts::readiness::WorkstationReadiness;

        for (catalog_state, fresh_for_ms, expected_notice) in [
            (ReadinessState::NotReady, 30_000, false),
            (ReadinessState::Running, 30_000, false),
            (ReadinessState::Ready, 0, false),
            (ReadinessState::Ready, 30_000, true),
        ] {
            let mut state = crate::tests::registered_fixture();
            state.fixture = false;
            let stamp = "2026-01-01T00:00:00Z";
            let mut catalog = ReadinessCheck::new(
                ReadinessCheckId::ActorCatalog,
                catalog_state,
                "synthetic_catalog".into(),
                String::new(),
                stamp.into(),
            );
            catalog.fresh_for_ms = fresh_for_ms;
            let mut search = ReadinessCheck::new(
                ReadinessCheckId::ActorSearch,
                ReadinessState::Unknown,
                "index_catching_up".into(),
                String::new(),
                stamp.into(),
            );
            search.fresh_for_ms = 30_000;
            for phase in [ReadinessState::Unknown, ReadinessState::Running] {
                search.state = phase;
                state.readiness = crate::app::Load::Ready(WorkstationReadiness::new(
                    state.connection.deployment_label().into(),
                    stamp.into(),
                    vec![catalog.clone(), search.clone()],
                ));
                state.readiness_received_at = Some(state.clock);
                state.observe_inbox();
            }
            assert_eq!(
                state.inbox.unread(),
                usize::from(expected_notice),
                "{catalog_state:?}"
            );
        }
    }

    #[test]
    fn known_jobs_survive_pagination_and_reconcile_without_initial_hydration_burst() {
        let mut inbox = Inbox::default();
        let mut head = obs(1, Link::Connected);
        head.jobs = vec![job("j1", "running"), job("j0", "completed")];
        assert!(!inbox.observe(1.0, head));
        assert_eq!(inbox.items().count(), 0);

        // Pagination/filtering hides j1 from the current head page; j1 must stay remembered.
        let mut filtered_page = obs(1, Link::Connected);
        filtered_page.jobs = vec![job("j2", "completed"), job("j3", "failed")];
        assert!(
            !inbox.observe(2.0, filtered_page),
            "initial observation of terminal jobs on another page must not emit a burst"
        );
        assert!(inbox.active_known_job_ids().contains(&"j1".to_owned()));

        // Reconciling j1 from an authorized status update records its completion once.
        assert!(inbox.reconcile_job_statuses(
            3.0,
            1,
            [JobStatusUpdate {
                id: "j1".into(),
                title: "Title j1".into(),
                state: "completed".into(),
                transition_id: Some("rev-9".into()),
            }],
        ));
        assert_eq!(inbox.items().count(), 1);
        assert_eq!(inbox.items().next().expect("item").title, "Job completed");

        // Re-delivering the same job + authoritative transition identity is deduplicated.
        assert!(!inbox.reconcile_job_statuses(
            4.0,
            1,
            [JobStatusUpdate {
                id: "j1".into(),
                title: "Title j1".into(),
                state: "completed".into(),
                transition_id: Some("rev-9".into()),
            }],
        ));
        assert_eq!(inbox.items().count(), 1);

        // Mismatched scope updates are ignored.
        assert!(!inbox.reconcile_job_statuses(
            5.0,
            2,
            [JobStatusUpdate {
                id: "j4".into(),
                title: "Title j4".into(),
                state: "failed".into(),
                transition_id: None,
            }],
        ));
    }

    #[test]
    fn retry_scheduled_transition_does_not_emit_false_terminal_item() {
        let mut inbox = Inbox::default();
        let mut active = obs(1, Link::Connected);
        active.jobs = vec![job("j1", "running")];
        inbox.observe(1.0, active);

        let mut retrying = obs(1, Link::Connected);
        retrying.jobs = vec![job("j1", "retry_scheduled")];
        assert!(
            !inbox.observe(2.0, retrying),
            "active -> retry_scheduled is nonterminal and must not produce an Inbox item"
        );
        assert_eq!(inbox.items().count(), 0);

        let mut failed = obs(1, Link::Connected);
        failed.jobs = vec![job("j1", "failed")];
        assert!(inbox.observe(3.0, failed));
        assert_eq!(inbox.items().count(), 1);
        assert_eq!(inbox.items().next().expect("item").title, "Job failed");
    }

    #[test]
    fn humanizes_check_ids_and_ages() {
        assert_eq!(
            readiness_name(ReadinessCheckId::ActorSearch),
            "Actor search"
        );
        assert_eq!(readiness_name(ReadinessCheckId::Jobs), "Jobs");
        assert_eq!(readiness_name(ReadinessCheckId::Nlp), "Language service");
        assert_eq!(readiness_name(ReadinessCheckId::Control), "Backend control");
        assert_eq!(
            readiness_name(ReadinessCheckId::ClassifierInference),
            "Atlas BERT inference"
        );
        assert_eq!(age_label(100.0, 99.0), "just now");
        assert_eq!(age_label(100.0, 70.0), "30s ago");
        assert_eq!(age_label(400.0, 100.0), "5m ago");
        assert_eq!(age_label(8000.0, 0.0), "2h ago");
    }

    fn runtime(state: State, size: (f32, f32)) -> rune::Runtime<State> {
        let mut runtime = rune::Runtime::new(
            state,
            crate::app::view,
            size,
            rune::Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        runtime.frame(0.25);
        runtime.frame(0.5);
        runtime
    }

    fn click(runtime: &mut rune::Runtime<State>, key: &str, now: f64) {
        let (x, y) = runtime.find(key).unwrap_or_else(|| panic!("visible {key}"));
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(now);
    }

    fn click_notification(runtime: &mut rune::Runtime<State>, key: &str, now: f64) {
        runtime.update(|_, tx| tx.scroll_into_view(key));
        runtime.frame(now);
        let (x, y) = runtime.find(key).unwrap_or_else(|| panic!("visible {key}"));
        assert!(
            runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(key)
                    && x >= element.visible[0]
                    && x < element.visible[0] + element.visible[2]
                    && y >= element.visible[1]
                    && y < element.visible[1] + element.visible[3]
                    && !element.exiting
            }),
            "{key} center must be visible before clicking"
        );
        click(runtime, key, now);
    }

    fn focused(runtime: &rune::Runtime<State>, key: &str) -> bool {
        runtime.elements().into_iter().any(|element| {
            element.key.as_deref() == Some(key) && element.focused && !element.exiting
        })
    }

    #[test]
    fn venture_inbox_shares_workstation_notices_without_opening_another_route() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = crate::tests::registered_fixture();
            state.fixture_venture("inbox");
            state.seed_inbox_drawer_fixture();
            let route = state.workspace_route();
            assert!(state.inbox_available());
            assert!(state.inbox.unread() > 0);
            let mut runtime = runtime(state, size);
            assert!(runtime.find("inbox-filter").is_some());
            assert!(runtime.find("inbox-list").is_some());
            click_notification(&mut runtime, "venture-read", 0.2);
            assert_eq!(runtime.state.inbox.unread(), 0);
            assert_eq!(runtime.state.workspace_route(), route);
            assert!(runtime.state.venture.open);
            assert!(runtime.find("venture-read").is_none());
        }
    }

    #[test]
    fn new_notification_rises_above_older_notifications() {
        for reduced_motion in [false, true] {
            let mut state = crate::tests::registered_fixture();
            state.accessibility.fixture_override =
                Some(crate::accessibility::FixtureAccessibility {
                    reduced_motion,
                    ..Default::default()
                });
            state.seed_inbox_qa_drawer_fixture();
            state.inbox.expanded.insert(Topic::Connection);
            let mut runtime = runtime(state, (640.0, 480.0));
            runtime.update(|state, _| {
                state.inbox.push(
                    Topic::Connection,
                    "Connection".into(),
                    "Connecting".into(),
                    "The workstation started connecting to the backend.".into(),
                    state.clock + 1.0,
                    StatusTone::Info,
                );
            });
            runtime.frame(0.0);
            let entering = runtime.presented("inbox-item-2-row").unwrap().0;
            let older = runtime.presented("inbox-item-1-row").unwrap().0;
            runtime.frame(0.5);
            let settled = runtime.presented("inbox-item-2-row").unwrap().0;
            assert_eq!(runtime.presented("inbox-item-1-row").unwrap().0, older);
            assert!(settled[1] < older[1]);
            if reduced_motion {
                assert_eq!(entering, settled);
            } else {
                assert!(entering[1] > settled[1] + 1.0);
            }
        }
    }

    #[test]
    fn modal_drawer_dismisses_with_close_escape_or_backdrop_at_minimum_size() {
        let mut state = crate::tests::registered_fixture();
        state.page = crate::app::Page::Workstation;
        state.assistant.enabled = true;
        state.assistant.preference = crate::assistant::Preference::Open;
        state.inbox.observe(0.0, obs(1, Link::Connecting));
        state.inbox.observe(1.0, obs(1, Link::Connected));
        let mut runtime = runtime(state, (640.0, 480.0));
        let (rail, _) = runtime
            .presented("context-rail")
            .expect("context rail geometry");
        let (bell, _) = runtime
            .presented("inbox-toggle")
            .expect("Inbox bell geometry");
        assert!(bell[0] >= rail[0] && bell[0] + bell[2] <= rail[0] + rail[2]);

        for (step, close) in [CLOSE_TOGGLE, "Enter", "Escape", "inbox-backdrop-left"]
            .into_iter()
            .enumerate()
        {
            let now = 1.0 + step as f64 * 2.0;
            click(&mut runtime, "inbox-toggle", now);
            runtime.frame(now + 0.3);
            assert!(
                runtime.state.inbox.open,
                "The context rail bell opens Inbox"
            );
            assert_eq!(runtime.state.inbox.unread(), 1);
            assert!(focused(&runtime, CLOSE_TOGGLE));
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(CLOSE_TOGGLE)
                    && element.label.as_deref() == Some("Close Inbox")
                    && element.role == "button"
                    && element.focusable
                    && element.path.contains("inbox-tab-strip")
                    && !element.path.contains("inbox-tab-list")
            }));
            assert!(runtime.find("inbox-header").is_none());
            assert!(runtime.find("inbox-helper").is_none());
            assert!(runtime.find("assistant-dock").is_none());
            assert!(runtime.find("screen-workstation").is_some());
            let (panel, _) = runtime.presented("inbox-body").expect("drawer geometry");
            for (coordinate, expected) in
                panel
                    .into_iter()
                    .zip([640.0 - DRAWER_WIDTH, 0.0, DRAWER_WIDTH, 480.0])
            {
                assert!((coordinate - expected).abs() < 0.5, "{panel:?}");
            }
            for key in [
                CLOSE_TOGGLE,
                "inbox-group-connection-mark-read",
                "inbox-tab-strip",
                "inbox-filter",
                NOTIFICATIONS_SCROLL,
            ] {
                let (rect, _) = runtime.presented(key).expect(key);
                assert!(
                    rect[0] >= panel[0] && rect[0] + rect[2] <= 640.5,
                    "{key}: {rect:?}"
                );
                assert!(
                    rect[1] >= panel[1] && rect[1] + rect[3] <= 480.5,
                    "{key}: {rect:?}"
                );
            }
            let mut reached_group = false;
            for seq in 0..5 {
                runtime.key(rune::KeyEvent {
                    key: rune::Key::Tab,
                    mods: rune::Mods::default(),
                });
                runtime.frame(now + 0.4 + f64::from(seq) * 0.01);
                if focused(&runtime, "inbox-group-connection-toggle") {
                    reached_group = true;
                    if step == 0 {
                        runtime.key(rune::KeyEvent {
                            key: rune::Key::Text(" ".into()),
                            mods: rune::Mods::default(),
                        });
                        runtime.frame(now + 0.45 + f64::from(seq) * 0.01);
                        assert!(runtime.find("inbox-item-1-row").is_some());
                        break;
                    }
                }
                assert!(runtime
                    .elements()
                    .into_iter()
                    .any(|element| { element.focused && element.path.contains("inbox-body") }));
            }
            assert!(reached_group);
            if matches!(close, "Enter" | "Escape") {
                let key = if close == "Enter" {
                    runtime.update(|_, tx| tx.focus(CLOSE_TOGGLE, true));
                    runtime.frame(now + 0.5);
                    rune::Key::Enter
                } else {
                    rune::Key::Escape
                };
                runtime.key(rune::KeyEvent {
                    key,
                    mods: rune::Mods::default(),
                });
                runtime.frame(now + 0.6);
            } else {
                click(&mut runtime, close, now + 0.6);
            }
            runtime.frame(now + 0.9);
            assert!(!runtime.state.inbox.open, "{close}");
            assert!(runtime.find("inbox-body").is_none(), "{close}");
            assert!(focused(&runtime, "inbox-toggle"), "{close}");
            assert_eq!(
                runtime.state.assistant.preference,
                crate::assistant::Preference::Open
            );
            assert_eq!(runtime.state.page, crate::app::Page::Workstation);
        }
    }

    #[test]
    fn modal_card_floats_when_tall_enough_and_backdrop_press_restores_focus() {
        for (size, floating) in [
            ((640.0, 480.0), false),
            ((640.0, 800.0), false),
            ((1280.0, 480.0), false),
            ((1000.0, 800.0), true),
        ] {
            let mut runtime = runtime(crate::tests::registered_fixture(), size);
            let (header, _) = runtime.presented("toolbar").expect("toolbar geometry");
            let (top, edge) = if floating {
                (
                    header[1] + header[3] + FLOATING_DRAWER_GAP,
                    FLOATING_DRAWER_GAP,
                )
            } else {
                (0.0, 0.0)
            };
            let expected = [
                size.0 - DRAWER_WIDTH - edge,
                top,
                DRAWER_WIDTH,
                size.1 - top - edge,
            ];
            let close_targets: &[&str] = if floating {
                &[
                    "inbox-backdrop-left",
                    "inbox-backdrop-top",
                    "inbox-backdrop-right",
                    "inbox-backdrop-bottom",
                    "Escape",
                ]
            } else {
                &["inbox-backdrop-left"]
            };
            for (step, &target) in close_targets.iter().enumerate() {
                let now = 1.0 + step as f64 * 2.0;
                click(&mut runtime, "inbox-toggle", now);
                runtime.frame(now + 0.3);
                let (panel, _) = runtime.presented("inbox-body").expect("drawer geometry");
                for (actual, expected) in panel.into_iter().zip(expected) {
                    assert!((actual - expected).abs() < 0.5, "{panel:?} at {size:?}");
                }
                assert!(focused(&runtime, CLOSE_TOGGLE), "{size:?}");
                click(&mut runtime, "inbox-filter", now + 0.4);
                assert!(
                    runtime.state.inbox.open,
                    "a press inside the panel must keep it open"
                );

                if target == "Escape" {
                    runtime.key(rune::KeyEvent {
                        key: rune::Key::Escape,
                        mods: rune::Mods::default(),
                    });
                } else {
                    let center_x = panel[0] + panel[2] * 0.5;
                    let (x, y) = match target {
                        "inbox-backdrop-top" => (center_x, panel[1] - edge * 0.5),
                        "inbox-backdrop-bottom" => (center_x, panel[1] + panel[3] + edge * 0.5),
                        _ => runtime.find(target).expect(target),
                    };
                    runtime.pointer_down(x, y);
                    runtime.pointer_up(x, y);
                }
                runtime.frame(now + 0.6);
                runtime.frame(now + 0.9);
                assert!(!runtime.state.inbox.open, "{target} at {size:?}");
                assert!(focused(&runtime, "inbox-toggle"), "{target} at {size:?}");
            }
        }
    }

    #[test]
    fn inbox_opens_in_place_and_tab_motion_stays_inside_the_panel() {
        for size in [(640.0, 480.0), (1440.0, 800.0)] {
            for reduced_motion in [false, true] {
                let mut state = crate::tests::registered_fixture();
                state.accessibility.fixture_override =
                    Some(crate::accessibility::FixtureAccessibility {
                        reduced_motion,
                        ..Default::default()
                    });
                let mut runtime = runtime(state, size);
                let rail = |runtime: &rune::Runtime<State>| {
                    runtime
                        .presented("suite-product-rail")
                        .expect("product rail")
                };
                let rail_at_rest = rail(&runtime);
                let actions_at_rest = runtime.presented("venture-actions");
                click(&mut runtime, "inbox-toggle", 1.0);
                let panel = runtime.presented("inbox-body").expect("Inbox panel");
                let tabs = runtime.presented("inbox-tab-strip").expect("Inbox tabs");
                assert_eq!(rail(&runtime), rail_at_rest);
                assert_eq!(runtime.presented("venture-actions"), actions_at_rest);
                runtime.frame(1.3);
                assert_eq!(runtime.presented("inbox-body"), Some(panel));
                assert_eq!(runtime.presented("inbox-tab-strip"), Some(tabs));
                assert_eq!(panel.1, 1.0);
                let expected_width = if size.0 == 640.0 {
                    DRAWER_WIDTH
                } else {
                    CONTEXT_DOCK_WIDTH
                };
                assert!((panel.0[2] - expected_width).abs() < 0.5);
                let right_edge = if runtime.state.inbox_is_docked() {
                    size.0 - crate::app::CONTEXT_RAIL_WIDTH
                } else {
                    size.0
                };
                assert!((panel.0[0] + panel.0[2] - right_edge).abs() < 0.5);
                assert!(panel.0[1] >= 0.0 && panel.0[1] + panel.0[3] <= size.1 + 0.5);

                let notifications_search = runtime.presented("inbox-filter").unwrap().0;
                let (services_tab, _) = runtime
                    .presented(DrawerTab::Services.key())
                    .expect("Services tab geometry");
                assert!(services_tab[2] >= 24.0, "Services tab: {services_tab:?}");
                // Runtime frames take elapsed time. Sample the start of the entrance.
                click(&mut runtime, DrawerTab::Services.key(), 0.0);
                let key = "inbox-tab-services-content";
                let entering = runtime.presented(key).expect("Services tab content");
                let visible = runtime
                    .elements()
                    .into_iter()
                    .find(|element| element.key.as_deref() == Some(key) && !element.exiting)
                    .expect("Visible Services tab content")
                    .visible;
                assert!(visible[0] >= panel.0[0] - 0.5);
                assert!(visible[0] + visible[2] <= panel.0[0] + panel.0[2] + 0.5);
                let services_search = runtime.presented("inbox-services-filter").unwrap().0;
                assert_eq!(services_search, notifications_search);
                assert_eq!(runtime.presented("inbox-body"), Some(panel));
                assert_eq!(runtime.presented("inbox-tab-strip"), Some(tabs));
                assert!(runtime.find(NOTIFICATIONS_SCROLL).is_none());
                runtime.frame(0.3);
                let settled = runtime.presented(key).unwrap();
                if reduced_motion {
                    assert_eq!(entering, settled);
                } else {
                    assert!(
                        entering.0[0] < settled.0[0] - 1.0,
                        "{entering:?} at {size:?}"
                    );
                    assert!(entering.1 < settled.1);
                }
                assert_eq!(
                    runtime.presented("inbox-services-filter").unwrap().0,
                    services_search
                );
                click(&mut runtime, CLOSE_TOGGLE, 1.8);
                assert!(runtime.find("inbox-body").is_none());
                assert!(runtime
                    .presented("inbox-body")
                    .is_none_or(|(_, opacity)| opacity == 0.0));
                assert_eq!(rail(&runtime), rail_at_rest);
                assert!(focused(&runtime, "inbox-toggle"));
            }
        }
    }

    #[test]
    fn inbox_blends_with_the_canvas_and_respects_reduced_transparency() {
        for size in [(640.0, 480.0), (1280.0, 800.0), (1440.0, 800.0)] {
            for reduced_transparency in [false, true] {
                let mut state = crate::tests::registered_fixture();
                state.inbox.open = true;
                state.accessibility.fixture_override =
                    Some(crate::accessibility::FixtureAccessibility {
                        reduced_transparency,
                        ..Default::default()
                    });
                let runtime = runtime(state, size);
                let elements = runtime.elements();
                let find = |key| elements.iter().find(|el| el.key.as_deref() == Some(key));
                let tint = find("inbox-body").expect("Inbox panel").fill;
                assert_eq!(tint.alpha(1.0), theme::hex(theme::SURFACE));
                assert_eq!(tint.a == 1.0, reduced_transparency);
                if let Some(scrim) = find("inbox-scrim") {
                    assert_eq!(scrim.fill.a > 0.25, reduced_transparency);
                }
            }
        }
    }

    #[test]
    fn docked_inbox_keeps_the_workspace_scrolled_and_usable() {
        use fleetworks_contracts::readiness::ReadinessCheck;
        use fleetworks_contracts::readiness::WorkstationReadiness;

        use crate::app::Page;

        for reduced_motion in [false, true] {
            let mut state = crate::tests::registered_fixture();
            state.seed_inbox_drawer_fixture();
            state.inbox.close();
            state.complete_readiness(Ok(WorkstationReadiness::new(
                "synthetic-deployment".into(),
                "2026-01-01T00:00:00Z".into(),
                vec![ReadinessCheck::new(
                    ReadinessCheckId::Jobs,
                    ReadinessState::Ready,
                    "synthetic_check".into(),
                    "Synthetic status detail for scroll retention. ".repeat(300),
                    "2026-01-01T00:00:00Z".into(),
                )],
            )));
            state.expanded_readiness.insert(ReadinessCheckId::Jobs);
            state.accessibility.fixture_override =
                Some(crate::accessibility::FixtureAccessibility {
                    reduced_motion,
                    ..Default::default()
                });
            let mut runtime = runtime(state, (1440.0, 800.0));
            runtime.on_key = crate::app::spec().on_key;
            runtime.update(|_, tx| {
                tx.scroll_to_y("workstation-body", 84.0);
                tx.instant();
            });
            runtime.frame(1.0);
            runtime.frame(1.4);
            let page = |runtime: &rune::Runtime<State>| {
                runtime
                    .elements()
                    .into_iter()
                    .find(|element| element.key.as_deref() == Some("workstation-status-content"))
                    .expect("keyed workspace")
            };
            let before = page(&runtime);
            assert!(before.scrolled[1] > 1.0);
            let open_bounds = runtime.presented("page-content").unwrap().0;

            click(&mut runtime, "inbox-toggle", 1.5);
            runtime.frame(1.9);
            let panel = runtime.presented("inbox-body").unwrap().0;
            let main = runtime.presented("main-area").unwrap().0;
            let center = runtime.presented("page-content").unwrap().0;
            assert!(runtime.find("inbox-scrim").is_none());
            assert!(focused(&runtime, CLOSE_TOGGLE));
            assert!(center[2] >= crate::assistant::MIN_CENTER);
            assert!((center[0] + center[2] - panel[0]).abs() < 0.5);
            assert!((open_bounds[2] - center[2] - CONTEXT_DOCK_WIDTH).abs() < 0.5);
            assert!(
                (panel[0] + panel[2] + crate::app::CONTEXT_RAIL_WIDTH - main[0] - main[2]).abs()
                    < 0.5
            );
            assert_eq!(page(&runtime).path, before.path);
            assert!((page(&runtime).scrolled[1] - before.scrolled[1]).abs() < 0.5);

            runtime.key(rune::KeyEvent {
                key: rune::Key::Text(" ".into()),
                mods: rune::Mods::default(),
            });
            runtime.frame(2.0);
            runtime.frame(2.4);
            assert!(!runtime.state.inbox.open);
            assert!(focused(&runtime, "inbox-toggle"));
            assert_eq!(page(&runtime).path, before.path);
            assert!((page(&runtime).scrolled[1] - before.scrolled[1]).abs() < 0.5);
            assert_eq!(runtime.presented("page-content").unwrap().0, open_bounds);

            click(&mut runtime, "inbox-toggle", 2.5);
            runtime.frame(2.9);
            click(&mut runtime, "nav-studio", 3.0);
            runtime.frame(3.4);
            assert_eq!(
                runtime.state.workspace_route(),
                crate::workspace_navigation::WorkspaceRoute::Studio
            );
            assert!(runtime.state.inbox.open);
            runtime.update(|_, tx| tx.scroll_into_view(crate::data_catalog::FILTER_INPUT));
            runtime.frame(3.45);
            click(&mut runtime, crate::data_catalog::FILTER_INPUT, 3.5);
            runtime.key(rune::KeyEvent {
                key: rune::Key::Text("fixture dataset".into()),
                mods: rune::Mods::default(),
            });
            runtime.frame(3.9);
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains("fixture dataset"));
            assert!(runtime.state.brain.query.text.is_empty());
            click(&mut runtime, "nav-jobs", 4.0);
            assert_eq!(runtime.state.page, Page::Jobs);
            assert!(runtime.state.inbox.open);
            assert!(runtime.find("inbox-scrim").is_none());
        }
    }

    #[test]
    fn resizing_the_inbox_preserves_state_and_releases_the_compact_focus_trap() {
        use crate::app::Page;
        use crate::assistant::Preference;

        let mut state = crate::tests::registered_fixture();
        state.seed_inbox_drawer_fixture();
        state.inbox.close();
        state.assistant.enabled = true;
        state.assistant.preference = Preference::Open;
        state.assistant.draft = TextEdit::new("retained contextual draft");
        let mut runtime = runtime(state, (1440.0, 800.0));
        runtime.on_key = crate::app::spec().on_key;
        assert!(runtime.find("assistant-dock").is_some());
        click(&mut runtime, "inbox-toggle", 1.0);
        runtime.frame(1.4);
        assert!(runtime.find("inbox-scrim").is_none());
        assert!(runtime.find("assistant-dock").is_none());
        assert!(runtime.find("nav-assistant").is_none());
        assert!(runtime.find("toolbar-inspector").is_none());

        click(&mut runtime, "inbox-filter/value/input", 1.5);
        runtime.key(rune::KeyEvent {
            key: rune::Key::Text("connection".into()),
            mods: rune::Mods::default(),
        });
        runtime.frame(1.6);
        assert_eq!(runtime.state.inbox.query.text, "connection");

        runtime.set_viewport((640.0, 480.0), 1.0);
        runtime.frame(2.0);
        runtime.frame(2.4);
        assert!(runtime.find("inbox-scrim").is_some());
        assert!(focused(&runtime, CLOSE_TOGGLE));
        assert_eq!(runtime.state.inbox.query.text, "connection");
        runtime.key(rune::KeyEvent {
            key: rune::Key::Command('2'),
            mods: rune::Mods::default(),
        });
        runtime.frame(2.5);
        assert_eq!(runtime.state.page, Page::Workstation);

        runtime.set_viewport((1800.0, 800.0), 1.0);
        runtime.frame(3.0);
        runtime.frame(3.4);
        assert!(runtime.find("inbox-scrim").is_none());
        assert!(focused(&runtime, CLOSE_TOGGLE));
        assert_eq!(runtime.state.inbox.query.text, "connection");
        assert_eq!(runtime.state.assistant.preference, Preference::Open);
        assert_eq!(
            runtime.state.assistant.draft.text,
            "retained contextual draft"
        );
        let center = runtime.presented("page-content").unwrap().0;
        assert!(runtime.find("assistant-dock").is_none());
        let inbox = runtime.presented("inbox-body").unwrap().0;
        assert!(center[2] >= crate::assistant::MIN_CENTER);
        assert!((center[0] + center[2] - inbox[0]).abs() < 0.5);

        click(&mut runtime, "inbox-filter/value/input", 3.5);
        runtime.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        });
        runtime.frame(3.9);
        assert!(!runtime.state.inbox.open);
        assert!(focused(&runtime, "inbox-toggle"));
        assert!(runtime.find("assistant-dock").is_some());
    }

    #[test]
    fn glass_and_opaque_chrome_and_inbox_keep_the_same_hit_bounds() {
        use crate::accessibility::FixtureAccessibility;

        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let build = |opaque| {
                let mut state = crate::tests::registered_fixture();
                state.seed_inbox_drawer_fixture();
                state.accessibility.fixture_override = Some(FixtureAccessibility {
                    reduced_transparency: opaque,
                    matte_fallback: opaque,
                    ..FixtureAccessibility::default()
                });
                runtime(state, size)
            };
            let glass = build(false);
            let opaque = build(true);
            for key in [
                "toolbar",
                "suite-product-rail",
                "venture-actions",
                "workspace-command-trigger",
                "context-rail",
                "inbox-body",
                "inbox-filter",
            ] {
                let glass_bounds = glass.presented(key).unwrap_or_else(|| panic!("{key}"));
                assert_eq!(
                    Some(glass_bounds),
                    opaque.presented(key),
                    "{key} at {size:?}"
                );
            }
            assert_eq!(glass.accessibility_json(), opaque.accessibility_json());
        }
    }

    #[test]
    fn notifications_without_assistant_fill_the_drawer_and_keep_the_footer_pinned() {
        use fleetworks_contracts::chat::QaPhase;
        use fleetworks_contracts::chat::QaSettings;
        use fleetworks_workstation::native::BackendKind;

        let assert_pinned = |runtime: &rune::Runtime<State>| {
            let (drawer, _) = runtime.presented("inbox-body").unwrap();
            let (footer, _) = runtime.presented("inbox-qa-footer").unwrap();
            let (viewport, _) = runtime.presented(NOTIFICATIONS_SCROLL).unwrap();
            let (tabs, _) = runtime.presented("inbox-tab-strip").unwrap();
            let (filter, _) = runtime
                .presented("inbox-filter")
                .expect("Notifications search");
            let header_bottom = if runtime.state.inbox_is_docked() {
                let (header, _) = runtime
                    .presented("inbox-workstation-context-title")
                    .expect("Workstation status above dock tabs");
                assert!((header[1] - drawer[1]).abs() < 0.5 && header[3] > 0.0);
                header[1] + header[3]
            } else {
                assert!(runtime.find("inbox-workstation-context-title").is_none());
                drawer[1]
            };
            assert!(
                (tabs[1] - header_bottom).abs() < 0.5,
                "tabs {tabs:?} must follow the header or start at the drawer top {header_bottom}"
            );
            assert!(
                (footer[1] + footer[3] - drawer[1] - drawer[3]).abs() < 0.5,
                "footer {footer:?} must reach the drawer bottom {drawer:?}",
            );
            assert!(
                (filter[1] - tabs[1] - tabs[3] - 8.0).abs() < 0.5,
                "filter {filter:?} must follow the tabs {tabs:?} with 8 points of padding",
            );
            assert!(
                (viewport[1] - filter[1] - filter[3] - 4.0).abs() < 0.5,
                "viewport {viewport:?} must follow the filter {filter:?} with 4 points of padding",
            );
            assert!((viewport[1] + viewport[3] + 1.0 - footer[1]).abs() < 0.5);
            assert!(runtime.find(SCROLL).is_none());
        };
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = crate::tests::registered_fixture();
            state.backend_kind = BackendKind::Local;
            state.connection.origin = TextEdit::new("local://embedded");
            state.seed_inbox_qa_overflow_fixture();
            // Use distinct groups so the fixture still overflows when compact chrome
            // leaves a taller notification viewport.
            for number in 0..24 {
                state.inbox.push(
                    Topic::Job(format!("fixture-overflow-{number}")),
                    format!("Fixture job {number}"),
                    "Job started".to_owned(),
                    "The backend accepted this job.".to_owned(),
                    state.clock,
                    StatusTone::Info,
                );
            }
            state.seed_inbox_qa_fixture(QaSettings::new(false, QaPhase::Off, 1, 1, true), None);
            let mut runtime = runtime(state, size);
            let (viewport, _) = runtime.presented(NOTIFICATIONS_SCROLL).unwrap();
            assert_eq!(runtime.scroll_at_bottom(NOTIFICATIONS_SCROLL), Some(false));
            assert_pinned(&runtime);

            runtime.update(|_, tx| tx.scroll_to_bottom_instant(NOTIFICATIONS_SCROLL));
            runtime.frame(1.0);
            assert_eq!(runtime.scroll_at_bottom(NOTIFICATIONS_SCROLL), Some(true));
            assert_eq!(runtime.presented(NOTIFICATIONS_SCROLL).unwrap().0, viewport);

            runtime.update(|state, _| {
                state.inbox.query = TextEdit::new("unmatched notification");
            });
            runtime.frame(1.25);
            assert!(runtime.find("inbox-empty").is_some());
            assert_eq!(runtime.presented(NOTIFICATIONS_SCROLL).unwrap().0, viewport);
            assert_pinned(&runtime);

            runtime.update(|state, _| {
                state.connection.status = crate::connection::ConnectionStatus::Disconnected;
            });
            runtime.frame(1.5);
            assert_pinned(&runtime);
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains("Reconnect the selected backend to check inference."));
        }
    }

    #[test]
    fn inbox_filter_and_unread_totals_survive_collapse_and_reopen() {
        let mut state = crate::tests::registered_fixture();
        state.seed_inbox_drawer_fixture();
        let mut runtime = runtime(state, (1280.0, 800.0));
        assert!(runtime.find("inbox-time-inbox-group-connection").is_some());
        assert!(runtime.find("inbox-group-connection/near-lip").is_some());
        assert!(runtime.find("inbox-group-job-fixture-index-job").is_some());

        click(&mut runtime, "inbox-filter/value/input", 1.0);
        runtime.key(rune::KeyEvent {
            key: rune::Key::Text("WARMING UP".into()),
            mods: rune::Mods::default(),
        });
        runtime.frame(1.25);
        assert!(runtime.find("inbox-group-readiness-Actor search").is_some());
        assert!(runtime.find("inbox-group-job-fixture-index-job").is_none());
        assert!(runtime.find("inbox-group-connection").is_none());
        assert_eq!(runtime.state.inbox.unread(), 3);

        click(&mut runtime, CLOSE_TOGGLE, 1.5);
        click(&mut runtime, "inbox-toggle", 1.75);
        assert_eq!(runtime.state.inbox.query.text, "WARMING UP");
        assert!(runtime.find("inbox-group-readiness-Actor search").is_some());
        assert!(runtime.find("inbox-group-job-fixture-index-job").is_none());
        assert!(runtime.find("inbox-group-connection").is_none());
        assert_eq!(runtime.state.inbox.unread(), 3);

        click(&mut runtime, "inbox-filter/value/input", 2.0);
        runtime.key(rune::KeyEvent {
            key: rune::Key::Command('a'),
            mods: rune::Mods {
                cmd: cfg!(target_os = "macos"),
                ctrl: cfg!(not(target_os = "macos")),
                ..rune::Mods::default()
            },
        });
        runtime.frame(2.1);
        runtime.key(rune::KeyEvent {
            key: rune::Key::Backspace,
            mods: rune::Mods::default(),
        });
        runtime.frame(2.25);
        assert!(runtime.state.inbox.query.text.is_empty());
        assert!(runtime.find("inbox-group-job-fixture-index-job").is_some());
        assert!(runtime.find("inbox-group-connection").is_some());
        assert_eq!(runtime.state.inbox.unread(), 3);
    }

    #[test]
    fn drawer_view_status_reveals_the_matching_readiness_disclosure() {
        use fleetworks_contracts::readiness::ReadinessCheck;
        use fleetworks_contracts::readiness::ReadinessCheckId;
        use fleetworks_contracts::readiness::WorkstationReadiness;

        let mut state = crate::tests::registered_fixture();
        state.page = crate::app::Page::Tools;
        let stamp = "2026-01-01T00:00:00Z";
        let mut check = ReadinessCheck::new(
            ReadinessCheckId::ActorSearch,
            ReadinessState::Running,
            "index_catching_up".into(),
            "Synthetic actor index catch-up".into(),
            stamp.into(),
        );
        check.fresh_for_ms = 30_000;
        state.readiness = crate::app::Load::Ready(WorkstationReadiness::new(
            "synthetic-deployment".into(),
            stamp.into(),
            vec![check],
        ));
        state.readiness_received_at = Some(0.0);
        seed_drawer(&mut state.inbox, 900.0);
        let mut runtime = runtime(state, (640.0, 480.0));
        click_notification(&mut runtime, "inbox-item-2-action", 1.0);
        runtime.frame(1.3);

        assert_eq!(runtime.state.page, crate::app::Page::Workstation);
        assert!(!runtime.state.inbox.open);
        assert!(runtime.state.workstation_status_checks_open);
        assert!(runtime.find("readiness-details-actor_search").is_some());
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some("readiness-trigger-actor_search") && element.focused
        }));
        assert_eq!(runtime.state.inbox.unread(), 3);
    }

    #[test]
    fn job_notice_opens_its_scoped_logs_after_the_matching_detail_arrives() {
        use crate::app::Intent;
        use crate::app::Page;
        use crate::backend::JobDetail;
        use crate::backend::ReadKind;
        use crate::backend::ReadResult;
        use crate::logs::ActivityTab;
        use crate::logs::LogAction;
        use crate::logs::LogTarget;

        const JOB: &str = "fixture-index-job";
        const ACTION: &str = "inbox-item-3-action";
        let mut state = crate::tests::registered_fixture();
        state.page = Page::Tools;
        state.backend.selected_job = Some("prior-job".into());
        state.scoped_logs.window_focused = true;
        seed_drawer(&mut state.inbox, 900.0);
        let mut runtime = runtime(state, (640.0, 480.0));
        runtime.update(|_, tx| tx.scroll_into_view(ACTION));
        runtime.frame(0.8);
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some(ACTION)
                && element.label.as_deref() == Some("Open job logs")
                && element.visible == element.rect
        }));
        click(&mut runtime, ACTION, 1.0);

        let state = &runtime.state;
        assert!(!state.inbox.open);
        assert_eq!(state.page, Page::Jobs);
        assert_eq!(state.activity_tab, ActivityTab::Logs);
        assert_eq!(state.backend.selected_job.as_deref(), Some(JOB));
        assert_eq!(
            state.scoped_logs.target,
            LogTarget::Job {
                id: JOB.into(),
                descendants: false,
            }
        );
        assert!(state.intents.contains(&Intent::OperationalLogs {
            action: LogAction::Refresh
        }));

        let detail: JobDetail = serde_json::from_value(serde_json::json!({
            "job": {
                "id": JOB,
                "app": "Workstation",
                "title": "Fixture index job",
                "operation": "actor_reindex",
                "state": "completed",
                "phase": "completed",
                "error_summary": "",
                "private_details_available": true,
                "activity_actions_available": false,
                "status_only": false,
            },
            "stages": [],
            "private_details_available": true,
            "activity_actions_available": false,
        }))
        .unwrap();
        runtime.update(|state, _| {
            state.backend.revisions.insert(ReadKind::JobDetail, 1);
            state.complete_backend_read(
                ReadKind::JobDetail,
                1,
                Ok(ReadResult::JobDetail(Box::new(detail))),
            );
            assert_eq!(state.reveal.as_deref(), Some(crate::logs::SECTION_KEY));
        });
        runtime.poll = crate::app::spec().poll;
        runtime.frame(1.25);
        runtime.frame(1.75);
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some(crate::logs::SECTION_KEY)
                && element.visible == element.rect
        }));
    }

    #[test]
    fn job_notice_uses_the_jobs_slide_only_within_the_destination() {
        use crate::accessibility::FixtureAccessibility;
        use crate::app::Page;
        use crate::logs::ActivityTab;

        const ACTION: &str = "inbox-item-3-action";
        const SCREEN: &str = "screen-jobs";
        const DETAIL: &str = "jobs-detail-view";
        for page in [Page::Jobs, Page::Tools] {
            for reduced_motion in [false, true] {
                let mut state = crate::tests::registered_fixture();
                state.page = page;
                state.accessibility.fixture_override = Some(FixtureAccessibility {
                    reduced_motion,
                    ..Default::default()
                });
                seed_drawer(&mut state.inbox, 900.0);
                let mut runtime = runtime(state, (640.0, 480.0));
                assert_eq!(runtime.find("jobs-list-view").is_some(), page == Page::Jobs);
                runtime.update(|_, tx| tx.scroll_into_view(ACTION));
                runtime.frame(0.3);
                click_notification(&mut runtime, ACTION, 0.0);

                assert!(!runtime.state.inbox.open);
                assert_eq!(runtime.state.page, Page::Jobs);
                assert_eq!(runtime.state.activity_tab, ActivityTab::Logs);
                assert!(runtime.find("jobs-list-view").is_none());
                let elements = runtime.elements();
                let element = |key| {
                    elements
                        .iter()
                        .find(|element| element.key.as_deref() == Some(key) && !element.exiting)
                        .unwrap_or_else(|| panic!("missing {key}"))
                };
                let screen = element(SCREEN);
                let detail = element(DETAIL);
                assert_eq!(screen.rect, screen.target);
                if reduced_motion {
                    assert_eq!(screen.opacity, 1.0);
                    assert_eq!(detail.opacity, 1.0);
                    assert_eq!(detail.rect, detail.target);
                } else if page == Page::Jobs {
                    assert_eq!(screen.opacity, 1.0);
                    assert!(detail.rect[0] > detail.target[0] + 1.0, "{detail:?}");
                } else {
                    assert!((0.87..1.0).contains(&screen.opacity), "{screen:?}");
                    assert_eq!(detail.opacity, screen.opacity);
                    assert_eq!(detail.rect, detail.target);
                }
                let settled_rect = detail.target;
                runtime.frame(0.5);
                let (rect, opacity) = runtime.presented(DETAIL).expect("settled job logs");
                assert_eq!(rect, settled_rect);
                assert!(opacity >= 0.999);
            }
        }
    }

    #[test]
    fn drawer_actions_update_badges_and_keep_the_selected_notification_on_screen() {
        let mut state = crate::tests::registered_fixture();
        seed_drawer(&mut state.inbox, 900.0);
        let mut runtime = runtime(state, (640.0, 480.0));
        let row = "inbox-item-2-row";
        let later_row = "inbox-item-4-row";
        let unread = "inbox-item-2-unread";
        let later_unread = "inbox-item-4-unread";
        let status = "inbox-item-2-action";
        let group = "inbox-group-job-fixture-index-job-toggle";
        let mark_job = "inbox-group-job-fixture-index-job-mark-read";
        let mark_connection = "inbox-group-connection-mark-read";
        let label = |runtime: &rune::Runtime<State>, key: &str| {
            runtime
                .elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some(key))
                .and_then(|element| element.label)
                .unwrap_or_else(|| panic!("accessible {key}"))
        };
        let assert_unread_badges = |runtime: &rune::Runtime<State>, unread: usize| {
            let suffix = if unread == 0 {
                String::new()
            } else {
                format!(", {unread} unread")
            };
            assert_eq!(
                label(runtime, "inbox-toggle"),
                format!("Close Inbox{suffix}")
            );
            assert_eq!(
                label(runtime, DrawerTab::Notifications.key()),
                format!("Notifications{suffix}")
            );
            assert_eq!(runtime.find("inbox-unread-badge").is_some(), unread != 0);
            assert_eq!(
                runtime.find("inbox-tab-notifications-badge").is_some(),
                unread != 0
            );
        };
        assert_unread_badges(&runtime, 3);
        assert_eq!(label(&runtime, status), "View status");
        assert!(label(&runtime, group).contains("1 unread"));
        assert!(label(&runtime, row).starts_with("Unread, "));
        assert!(runtime.find(unread).is_some());
        assert!(runtime.find("inbox-item-2-mark").is_none());

        click_notification(&mut runtime, row, 1.0);
        runtime.frame(1.3);
        assert_unread_badges(&runtime, 2);
        assert_eq!(
            runtime.state.inbox.groups()[0].topic,
            &Topic::Readiness(ReadinessCheckId::ActorSearch)
        );
        assert!(runtime.find("inbox-item-2-detail").is_none());
        assert!(label(&runtime, row).starts_with("Read, "));
        assert!(runtime.find(unread).is_none());
        assert!(runtime.find(later_unread).is_some());

        runtime.update(|state, tx| {
            tx.focus(row, true);
            state.inbox.push(
                Topic::Connection,
                "Connection".into(),
                "Connected".into(),
                "The connection to the backend is ready.".into(),
                901.0,
                StatusTone::Ok,
            );
        });
        runtime.frame(1.5);
        assert_unread_badges(&runtime, 3);
        assert_eq!(runtime.state.inbox.groups()[0].topic, &Topic::Connection);
        assert!(focused(&runtime, row));
        assert!(runtime.find(later_unread).is_some());

        click_notification(&mut runtime, later_row, 1.6);
        assert!(runtime.find("inbox-item-4-detail").is_some());
        assert!(runtime.find(later_unread).is_some());
        click_notification(
            &mut runtime,
            "inbox-group-readiness-Actor search-toggle",
            1.7,
        );
        assert!(runtime.find(later_row).is_none());
        assert_unread_badges(&runtime, 2);
        assert_eq!(
            label(&runtime, mark_connection),
            "Mark Connection notifications as read"
        );
        click_notification(&mut runtime, mark_job, 1.8);
        assert_unread_badges(&runtime, 1);
        assert!(label(&runtime, "inbox-group-connection-toggle").contains("1 unread"));
        assert!(label(&runtime, group).contains("0 unread"));
        assert!(focused(&runtime, group));
        assert!(runtime
            .state
            .inbox
            .expanded
            .contains(&Topic::Job("fixture-index-job".into())));
        click_notification(&mut runtime, mark_connection, 1.9);
        assert_unread_badges(&runtime, 0);
        assert_eq!(runtime.state.inbox.unread(), 0);
    }

    #[test]
    fn retained_job_action_deletes_one_notice_and_preserves_its_group() {
        let mut state = crate::tests::registered_fixture();
        state.seed_inbox_retained_job_fixture();
        let mut runtime = runtime(state, (1060.0, 960.0));
        let failed_action = "inbox-item-2-delete";
        let started_action = "inbox-item-1-delete";
        let group = "inbox-group-job-fixture-retained-work-toggle";
        assert!(runtime.find(started_action).is_some());
        assert!(runtime.find(failed_action).is_some());
        assert_eq!(runtime.state.inbox.unread(), 2);
        click_notification(&mut runtime, failed_action, 0.75);
        assert!(runtime.find(failed_action).is_none());
        assert!(runtime.find(started_action).is_some());
        assert!(runtime.find(group).is_some());
        assert_eq!(runtime.state.inbox.unread(), 1);
        click_notification(&mut runtime, started_action, 1.0);
        assert!(runtime.find(group).is_none());
        assert_eq!(runtime.state.inbox.unread(), 0);
    }

    #[test]
    fn drawer_tabs_switch_with_clicks_and_roving_arrows_and_survive_collapse() {
        let mut state = crate::tests::registered_fixture();
        state.seed_inbox_drawer_fixture();
        for id in 0..24 {
            state.inbox.push(
                Topic::Job(format!("fixture-tab-job-{id}")),
                format!("Import job {id}"),
                "Started".into(),
                "Waiting for the next refresh.".into(),
                f64::from(id),
                StatusTone::Neutral,
            );
        }
        let selected = state.inbox.items.front().expect("fixture notification").id;
        let mut runtime = runtime(state, (1280.0, 800.0));
        runtime.update(|state, tx| {
            state.inbox.select(selected);
            tx.scroll_to_y(NOTIFICATIONS_SCROLL, 128.0);
        });
        runtime.frame(0.75);
        let notification_offset = |runtime: &rune::Runtime<State>| {
            runtime
                .elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some("inbox-list"))
                .expect("notification list")
                .scrolled[1]
        };
        let scrolled = notification_offset(&runtime);
        assert!(scrolled > 1.0);

        assert_eq!(runtime.state.inbox.tab, DrawerTab::Notifications);
        assert!(runtime.find("inbox-tab-strip").is_some());
        let assert_filter_below_tabs = |runtime: &rune::Runtime<State>, key| {
            let (tabs, _) = runtime.presented("inbox-tab-strip").expect("Inbox tabs");
            let (filter, _) = runtime.presented(key).expect("active Inbox filter");
            assert!(filter[1] >= tabs[1] + tabs[3] - 0.5);
        };
        assert_filter_below_tabs(&runtime, "inbox-filter");
        assert!(runtime.find("inbox-tab-notifications-badge").is_some());

        click(&mut runtime, "inbox-tab-services", 1.0);
        assert_eq!(runtime.state.inbox.tab, DrawerTab::Services);
        assert!(runtime.find("inbox-services-scroll").is_some());
        assert!(runtime.find("inbox-filter").is_none());
        assert_filter_below_tabs(&runtime, "inbox-services-filter");

        click(&mut runtime, "inbox-tab-assistant", 1.25);
        assert_eq!(runtime.state.inbox.tab, DrawerTab::Assistant);
        assert!(runtime.find("inbox-services-scroll").is_none());

        runtime.update(|_, tx| tx.focus("inbox-tab-assistant", true));
        runtime.frame(1.3);
        runtime.key(rune::KeyEvent {
            key: rune::Key::Left,
            mods: rune::Mods::default(),
        });
        runtime.frame(1.4);
        assert_eq!(runtime.state.inbox.tab, DrawerTab::Services);
        assert!(focused(&runtime, "inbox-tab-services"));

        runtime.key(rune::KeyEvent {
            key: rune::Key::Right,
            mods: rune::Mods::default(),
        });
        runtime.frame(1.5);
        assert_eq!(runtime.state.inbox.tab, DrawerTab::Assistant);
        assert!(focused(&runtime, "inbox-tab-assistant"));

        runtime.key(rune::KeyEvent {
            key: rune::Key::Right,
            mods: rune::Mods::default(),
        });
        runtime.frame(1.6);
        assert_eq!(runtime.state.inbox.tab, DrawerTab::Notifications);
        assert!(focused(&runtime, "inbox-tab-notifications"));
        assert!((notification_offset(&runtime) - scrolled).abs() < 0.5);
        assert_eq!(runtime.state.inbox.selected, Some(selected));

        click(&mut runtime, "inbox-tab-services", 1.7);
        assert_eq!(runtime.state.inbox.tab, DrawerTab::Services);
        click(&mut runtime, CLOSE_TOGGLE, 1.8);
        assert!(!runtime.state.inbox.open);
        assert_eq!(runtime.state.inbox.tab, DrawerTab::Services);
        assert!(runtime.state.inbox.chat_popout.is_none());
        click(&mut runtime, "inbox-toggle", 1.9);
        assert_eq!(runtime.state.inbox.tab, DrawerTab::Services);
        assert!(runtime.find(SERVICES_SCROLL).is_some());
    }

    #[test]
    fn services_tab_count_tracks_active_rows_across_refreshes_and_search() {
        use fleetworks_contracts::context::ActivityScope;
        use fleetworks_contracts::ClientError;

        use crate::jobs_query::JobsDashboardCounts;
        use crate::jobs_query::JobsEvent;
        use crate::jobs_query::JobsPage;

        const BADGE: &str = "inbox-tab-services-badge";
        let mut state = crate::tests::registered_fixture();
        state.inbox.open = true;
        state.inbox.tab = DrawerTab::Services;
        state.inbox.push(
            Topic::Connection,
            "Connection".into(),
            "Connected".into(),
            "The workstation is connected.".into(),
            0.0,
            StatusTone::Ok,
        );
        let mut runtime = runtime(state, (640.0, 480.0));
        let assert_counts = |runtime: &rune::Runtime<State>, label, count, header| {
            let elements = runtime.elements();
            let tab = elements
                .iter()
                .find(|node| {
                    !node.exiting && node.key.as_deref() == Some(DrawerTab::Services.key())
                })
                .expect("Services tab");
            assert_eq!(tab.role, "tab");
            assert_eq!(tab.label.as_deref(), Some(label));
            let header_count = elements
                .iter()
                .find(|node| {
                    !node.exiting && node.key.as_deref() == Some("inbox-services-active-job-count")
                })
                .expect("active jobs header count");
            assert_eq!(header_count.text.as_deref(), Some(header));
            if let Some(count) = count {
                let badge = elements
                    .iter()
                    .find(|node| !node.exiting && node.key.as_deref() == Some(BADGE))
                    .expect("active jobs badge");
                let unread = elements
                    .iter()
                    .find(|node| {
                        !node.exiting
                            && node.key.as_deref() == Some("inbox-tab-notifications-badge")
                    })
                    .expect("unread badge");
                assert!(badge.rect[0] >= tab.rect[0]);
                assert!(badge.rect[0] + badge.rect[2] <= tab.rect[0] + tab.rect[2]);
                assert_eq!(badge.rect[3], unread.rect[3]);
                assert_eq!(badge.fill, unread.fill);
                assert!(elements.iter().any(|node| {
                    !node.exiting
                        && node.path.contains(BADGE)
                        && node.text.as_deref() == Some(count)
                }));
            } else {
                assert!(runtime.find(BADGE).is_none());
            }
        };
        assert_counts(&runtime, "Services", None, "0");

        let job = |id: &str, operation: &str, job_state: &str| -> ActivityJob {
            serde_json::from_value(serde_json::json!({
                "id": id,
                "app": "Workstation",
                "operation": operation,
                "title": "Fixture job",
                "state": job_state,
                "phase": job_state,
                "error_summary": "",
                "private_details_available": true,
                "activity_actions_available": false,
                "status_only": false
            }))
            .expect("fixture job row")
        };
        let response = |state: &mut State, rows: Vec<ActivityJob>| {
            state.request_jobs(JobsEvent::Poll);
            let ticket = state
                .scoped_jobs
                .active_ticket()
                .expect("scoped poll")
                .clone();
            let page = JobsPage {
                matched_total: Some(rows.len() as u64),
                rows,
                activity_scope: ActivityScope::for_workstation(&ticket.binding.context),
                relation_counts_available: false,
                activity_actions_available: false,
                counts: Some(JobsDashboardCounts {
                    active: 1,
                    queued: 7,
                    retrying: 3,
                    failed: 0,
                    completed_recent: 0,
                }),
                dashboard_counts_scope: "unfiltered_top_level_workstation_activity".into(),
                observed_at: "2026-11-30T12:00:00Z".into(),
                apps: Vec::new(),
                apps_complete: true,
                has_more: false,
                page_cursor: "a".repeat(64),
                next_cursor: None,
            };
            state.complete_scoped_jobs(ticket, Ok(page));
        };
        let seed = job("seed", "actor_seed", "running");
        let index = job("index", "actor_reindex", "queued");
        let completed = job("done", "actor_seed", "completed");
        runtime.update(|state, _| {
            response(
                state,
                vec![seed.clone(), index.clone(), seed.clone(), completed.clone()],
            );
        });
        runtime.frame(1.0);
        assert_counts(&runtime, "Services, 2 active jobs", Some("2"), "2");
        assert!(runtime.find("inbox-service-job-seed").is_some());
        assert!(runtime.find("inbox-service-job-index").is_some());
        assert!(runtime.find("inbox-service-job-done").is_none());

        runtime.update(|state, _| state.inbox.services_query = TextEdit::new("queued"));
        runtime.frame(1.25);
        assert_counts(&runtime, "Services, 2 active jobs", Some("2"), "1 of 2");
        assert!(runtime.find("inbox-service-job-index").is_some());
        assert!(runtime.find("inbox-service-job-seed").is_none());

        runtime.update(|state, _| {
            state.request_jobs(JobsEvent::Poll);
            let ticket = state
                .scoped_jobs
                .active_ticket()
                .expect("scoped poll")
                .clone();
            state.complete_scoped_jobs(ticket, Err(ClientError::Transport));
        });
        runtime.frame(1.5);
        assert_counts(&runtime, "Services, 2 active jobs", Some("2"), "1 of 2");

        runtime.update(|state, _| response(state, vec![seed, completed.clone()]));
        runtime.frame(1.75);
        assert_counts(&runtime, "Services, 1 active job", Some("1"), "0 of 1");

        runtime.update(|state, _| {
            state.inbox.services_query = TextEdit::default();
            response(state, vec![completed]);
        });
        runtime.frame(2.0);
        assert_counts(&runtime, "Services", None, "0");
    }

    #[test]
    fn services_tab_shows_jobs_and_readiness_with_metrics_in_the_dock_footer() {
        use fleetworks_contracts::context::ActivityScope;
        use fleetworks_contracts::readiness::ReadinessCheck;
        use fleetworks_contracts::readiness::WorkstationReadiness;

        use crate::jobs_query::JobsPage;
        use crate::workstation_dashboard::HostMetrics;

        let mut state = crate::tests::registered_fixture();
        state.page = crate::app::Page::Tools;
        let context = state
            .registration
            .context
            .clone()
            .expect("registered fixture context");
        let active_row = serde_json::from_value(serde_json::json!({
            "id": "fixture-active-sync",
            "app": "Workstation",
            "operation": "actor_seed",
            "title": "Actor seed sync",
            "state": "running",
            "phase": "running",
            "progress_done": null,
            "progress_total": null,
            "error_summary": "",
            "private_details_available": true,
            "activity_actions_available": false,
            "status_only": false
        }))
        .expect("active job row");
        let completed_row = serde_json::from_value(serde_json::json!({
            "id": "fixture-done-job",
            "app": "Workstation",
            "operation": "actor_reindex",
            "title": "Completed reindex",
            "state": "completed",
            "phase": "completed",
            "progress_done": null,
            "progress_total": null,
            "error_summary": "",
            "private_details_available": true,
            "activity_actions_available": false,
            "status_only": false
        }))
        .expect("completed job row");
        state.scoped_jobs.page = Some(JobsPage {
            rows: vec![active_row, completed_row],
            activity_scope: ActivityScope::for_workstation(&context),
            relation_counts_available: false,
            activity_actions_available: false,
            counts: None,
            dashboard_counts_scope: "unfiltered_top_level_workstation_activity".into(),
            matched_total: Some(2),
            observed_at: "2026-11-30T12:00:00Z".into(),
            apps: vec!["Workstation".into()],
            apps_complete: true,
            has_more: false,
            page_cursor: String::new(),
            next_cursor: None,
        });
        let stamp = "2026-11-30T12:00:00Z";
        let mut datastore = ReadinessCheck::new(
            ReadinessCheckId::Datastore,
            ReadinessState::Ready,
            "ready".into(),
            String::new(),
            stamp.into(),
        );
        datastore.fresh_for_ms = 30_000;
        let mut actor_search = ReadinessCheck::new(
            ReadinessCheckId::ActorSearch,
            ReadinessState::Running,
            "index_catching_up".into(),
            String::new(),
            stamp.into(),
        );
        actor_search.fresh_for_ms = 30_000;
        let mut training = ReadinessCheck::new(
            ReadinessCheckId::ClassifierTraining,
            ReadinessState::Ready,
            "ready".into(),
            String::new(),
            stamp.into(),
        );
        training.fresh_for_ms = 30_000;
        state.readiness = crate::app::Load::Ready(WorkstationReadiness::new(
            "synthetic-deployment".into(),
            stamp.into(),
            vec![datastore, actor_search, training],
        ));
        state.readiness_received_at = Some(0.0);
        state.host_metrics = crate::app::Load::Ready(HostMetrics {
            cpu_percent: Some(22.0),
            memory_percent: Some(85.0),
            disk_percent: Some(95.0),
            ..HostMetrics::default()
        });
        state.inbox.open = true;
        state.inbox.tab = DrawerTab::Services;

        let mut runtime = runtime(state, (1280.0, 800.0));
        assert!(runtime.find("inbox-services-scroll").is_some());
        assert!(runtime.find("inbox-services-filter").is_some());
        assert!(runtime.find("inbox-services-jobs").is_some());
        assert!(runtime
            .find("inbox-service-job-fixture-active-sync")
            .is_some());
        assert!(runtime.find("inbox-service-job-fixture-done-job").is_none());
        assert!(runtime.find("inbox-services-checks").is_some());
        assert!(runtime.find("inbox-service-check-datastore").is_some());
        assert!(runtime.find("inbox-service-check-actor_search").is_some());
        assert!(runtime
            .find("inbox-service-check-classifier_training")
            .is_none());
        assert!(runtime.find("inbox-services-telemetry").is_none());
        click(&mut runtime, "toolbar-telemetry", 0.75);
        assert!(runtime.find("host-pulse-details").is_some());
        assert!(runtime.state.inbox_is_docked());
        let health = runtime.accessibility_json().to_string();
        for reading in ["CPU · 22.0%", "Memory · 85.0%", "Disk · 95.0%"] {
            assert!(health.contains(reading), "Host Pulse includes {reading}");
        }
        runtime.update(|state, _| state.apply_host_metrics(Err("fixture timed out".into())));
        runtime.frame(0.85);
        let stale = runtime.accessibility_json().to_string();
        assert!(stale.contains("fixture timed out"));
        assert!(stale.contains("CPU · 22.0% · stale"));
        runtime.update(|state, tx| {
            state.host_pulse_open = false;
            state.open_inbox();
            state.select_inbox_tab(DrawerTab::Services, tx);
            state.inbox.services_query = TextEdit::new("actor");
        });
        runtime.frame(1.0);
        assert!(runtime.find("inbox-service-check-actor_search").is_some());
        assert!(runtime.find("inbox-service-check-datastore").is_none());

        click(&mut runtime, "inbox-service-check-actor_search", 1.25);
        runtime.frame(1.5);
        assert!(!runtime.state.inbox.open);
        assert_eq!(runtime.state.page, crate::app::Page::Workstation);
    }
}
