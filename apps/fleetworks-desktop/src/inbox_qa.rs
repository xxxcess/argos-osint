//! Runtime-neutral Inbox QA state and views. The selected registered backend owns admission,
//! model execution, evidence, and the authoritative latest exchange.

use std::cell::Cell;
use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use chrono::DateTime;
use chrono::Local;
use chrono::Utc;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::chat::is_inbox_notification_question;
use fleetworks_contracts::chat::ChatInputError;
use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::chat::ChatSourceReference;
use fleetworks_contracts::chat::QaAvailabilityReason;
use fleetworks_contracts::chat::QaCancelRequest;
use fleetworks_contracts::chat::QaEventPage;
use fleetworks_contracts::chat::QaEventQuery;
use fleetworks_contracts::chat::QaFinding;
use fleetworks_contracts::chat::QaInboxNotificationGroup;
use fleetworks_contracts::chat::QaNextRoute;
use fleetworks_contracts::chat::QaPhase;
use fleetworks_contracts::chat::QaSettings;
use fleetworks_contracts::chat::QaSettingsUpdate;
use fleetworks_contracts::chat::QaStartupStage;
use fleetworks_contracts::chat::QaThinkingTrace;
use fleetworks_contracts::chat::QaThreadScope;
use fleetworks_contracts::chat::QaTurn;
use fleetworks_contracts::chat::QaTurnLimitation;
use fleetworks_contracts::chat::QaTurnRequest;
use fleetworks_contracts::chat::QaTurnStage;
use fleetworks_contracts::chat::QaTurnState;
use fleetworks_contracts::chat::INBOX_QA_V2_FEATURE;
use fleetworks_contracts::chat::MAX_EVENT_WAIT_SECS;
use fleetworks_contracts::chat::MAX_INPUT_BYTES;
use fleetworks_contracts::chat::QA_HISTORY_FEATURE;
use fleetworks_contracts::chat::QA_INBOX_NOTIFICATIONS_FEATURE;
use fleetworks_contracts::chat::QA_JOB_NOTIFICATION_LOGS_FEATURE;
use fleetworks_contracts::chat::QA_MAX_RETAINED_TURNS;
use fleetworks_contracts::chat::QA_MAX_THREADS;
use fleetworks_contracts::chat::QA_MODEL_SETTINGS_FEATURE;
use fleetworks_contracts::chat::QA_TRIAGE_FEATURE;
use fleetworks_contracts::context::MutationContext;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::qa_worker::QaContextUsage;
use fleetworks_contracts::readiness::ReadinessCheckId;
use fleetworks_contracts::readiness::ReadinessState;
use fleetworks_contracts::Client;
use fleetworks_contracts::ClientError;
use fleetworks_workstation::native::BackendKind;
use rune::Cx;
use rune::El;
use rune::Icon;
use rune::Key;
use rune::KeyEvent;
use rune::LiveRegion;
use rune::TextEdit;
use rune::Tx;
use rune_kit::ControlSize;
use rune_kit::IconButton;
use rune_kit::IconButtonVariant;
use rune_kit::Kit;
use rune_kit::ProgressCircle;
use rune_kit::Switch;

use crate::accessibility::ViewPreferences;
use crate::app::Page;
use crate::assistant;
use crate::chat_ui;
use crate::connection::GatewayEffects;
use crate::connection::RequestTask;
use crate::icons;
use crate::inbox;
use crate::material::{self, GlassSurface, MetalFinish};
use crate::theme;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::workspace_navigation::WorkspaceRoute;
use crate::State;

mod execution;
mod guide;
mod presentation;
mod threads;
#[cfg(test)]
mod transcript_layout_tests;

pub(crate) use execution::AssistantLifecycle;
pub(crate) use presentation::contextual_header;

const SETTINGS_REFRESH: f64 = 5.0;
const HISTORY_REFRESH: f64 = 15.0;
const STARTUP_REFRESH: f64 = 1.0;
const MIN_EVENT_INTERVAL: f64 = 0.2;
const QUESTION_RETRY_DELAY: f64 = 0.5;
const QUESTION_RETRY_LIMIT: u8 = 2;
const QUESTION_ROW: &str = "inbox-qa-question-row";
const SHORTCUT_REQUEST_ID_PREFIX: &str = "goto-thread-";
const ANSWER_ROW: &str = "inbox-qa-live-answer";
const COMPOSER: &str = "inbox-qa-composer";
const STARTER_QUESTIONS: &str = "inbox-qa-starter-questions";
const NOTIFICATIONS_QUESTION: &str = "How many unread notifications are in my Inbox?";
const SOURCES_TOGGLE: &str = "inbox-qa-sources-toggle";
const SOURCES_CAPTION: &str = "inbox-qa-sources-caption";
const SOURCES_CONTENT: &str = "inbox-qa-sources";
const SOURCES_BACK: &str = "inbox-qa-sources-back";
const TRACE_TOGGLE: &str = "inbox-qa-trace-toggle";
const TRACE_CONTENT: &str = "inbox-qa-trace";
const TRACE_BACK: &str = "inbox-qa-trace-back";
const HISTORY_NAVIGATION: &str = "inbox-qa-history";
const HISTORY_PREVIOUS: &str = "inbox-qa-history-previous";
const HISTORY_NEXT: &str = "inbox-qa-history-next";
const HISTORY_ARROW_SIZE: f32 = 28.0;
const CONTEXT_DIAL: &str = "inbox-qa-context";
const TRANSCRIPT_HEADER: &str = "inbox-qa-transcript-header";
const TRANSCRIPT_TOGGLE: &str = "inbox-qa-transcript-toggle";
const TRANSCRIPT_COLLAPSED: &str = "inbox-qa-transcript-collapsed";
const TRANSCRIPT_FOOTER: &str = "inbox-qa-transcript-footer";
const TRANSCRIPT_METRICS: &str = "inbox-qa-transcript-metrics";
const MIN_INLINE_TRACE_WIDTH: f32 = 320.0;
const RESPONSE_TIME: &str = "inbox-qa-response-time";
const RETRY_QUESTION: &str = "inbox-qa-retry-question";
const QUESTION_RECOVERY_STATUS: &str = "inbox-qa-question-recovery-status";
const PREVIOUS_EXCHANGE_USED: &str = "inbox-qa-previous-exchange-used";
const EXPLAIN_PREVIEW: &str = "inbox-qa-explain-preview";
const EXPLAIN_SOURCE_ROW: &str = "inbox-qa-explain-source-row";
const SETTINGS_CARD: &str = "inbox-qa-settings-card";
const SETTINGS_STATUS: &str = "inbox-qa-settings-status";
const SETTINGS_ERROR: &str = "inbox-qa-settings-error";
const SETTINGS_CONTROL: &str = "inbox-qa-toggle";
#[cfg(test)]
const REPLY: &str = "chat-message-inbox-qa-answer";
const DETAILS_TOGGLE: &str = "inbox-qa-availability-toggle";
const DETAILS: &str = "inbox-qa-availability-details";

struct Binding {
    kind: BackendKind,
    origin: String,
    context: RegisteredContext,
}

impl Binding {
    fn matches_target(&self, state: &State) -> bool {
        self.kind == state.backend_kind && self.origin == state.connection.origin.text
    }

    fn matches(&self, state: &State) -> bool {
        self.matches_target(state)
            && state.registration.context.as_ref().is_some_and(|context| {
                self.context.workstation_id == context.workstation_id
                    && self.context.same_request_context(context)
            })
    }
}

struct Pending {
    request: QaTurnRequest,
    origin: SubmissionOrigin,
    sent_at: i64,
    attachment: Option<SubmittedAttachment>,
    confirming: bool,
}

struct SubmittedAttachment {
    source: SelectedSource,
    draft_text: String,
}

// Legacy turns do not echo the question's source. Keep the admitted request for recovery.
struct AdmittedQuestion {
    turn_id: String,
    request: QaTurnRequest,
}

struct QuestionRecovery {
    request: QaTurnRequest,
    attempts: u8,
    retry_at: Option<f64>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum RecoveryOutcome {
    Retried,
    Exhausted,
}

impl Pending {
    fn new(request: QaTurnRequest, origin: SubmissionOrigin) -> Self {
        Self {
            request,
            origin,
            sent_at: Utc::now().timestamp(),
            attachment: None,
            confirming: false,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SubmissionOrigin {
    Composer,
    Shortcut,
    NextRoute,
    Recovery,
}

fn question_request_id(from_shortcut: bool) -> anyhow::Result<String> {
    let mut request_id = crate::platform::request_id()?;
    // Turn history preserves request IDs, so the renderer can recognize shortcut questions.
    if from_shortcut {
        request_id.insert_str(0, SHORTCUT_REQUEST_ID_PREFIX);
    }
    Ok(request_id)
}

struct TraceView {
    turn_id: String,
    reply_offset: f32,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    Settings,
    Update,
    Submit,
    Latest,
    History,
    Events,
    Cancel,
}

impl Kind {
    fn changes_backend(self) -> bool {
        matches!(self, Self::Update | Self::Submit | Self::Cancel)
    }
}

enum Request {
    Settings,
    Update(QaSettingsUpdate),
    Submit(Box<QaTurnRequest>),
    Latest,
    History,
    Events(QaEventQuery),
    Cancel(QaCancelRequest),
}

impl Request {
    fn kind(&self) -> Kind {
        match self {
            Self::Settings => Kind::Settings,
            Self::Update(_) => Kind::Update,
            Self::Submit(_) => Kind::Submit,
            Self::Latest => Kind::Latest,
            Self::History => Kind::History,
            Self::Events(_) => Kind::Events,
            Self::Cancel(_) => Kind::Cancel,
        }
    }
}

enum Reply {
    Settings(Result<QaSettings, ClientError>),
    Update(Result<QaSettings, ClientError>),
    Submit(Result<QaTurn, ClientError>),
    Latest(Result<Option<QaTurn>, ClientError>),
    History(Result<Vec<QaTurn>, ClientError>),
    Events(Result<QaEventPage, ClientError>),
    Cancel(Result<QaTurn, ClientError>),
}

struct InFlight {
    kind: Kind,
    _task: RequestTask,
}

#[derive(Clone, Copy)]
struct Ticket {
    epoch: u64,
    origin_revision: u64,
    request_revision: u64,
}

#[derive(Default)]
struct TranscriptHistory {
    turns: Vec<QaTurn>,
    selected: Option<String>,
    next_refresh_at: f64,
}

impl TranscriptHistory {
    fn select(&mut self, turn: Option<String>) {
        self.selected = turn;
    }
}

#[derive(Clone, Copy)]
enum HistoryDirection {
    Previous,
    Next,
}

impl HistoryDirection {
    fn key(self) -> &'static str {
        match self {
            Self::Previous => HISTORY_PREVIOUS,
            Self::Next => HISTORY_NEXT,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum ExplainOrigin {
    Job,
    Analysis,
    Notification,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SourceOrigin {
    Selection,
    Explain(ExplainOrigin),
}

#[derive(Clone)]
struct SelectedSource {
    reference: ChatSourceReference,
    title: String,
    origin: SourceOrigin,
}

impl SelectedSource {
    fn shortcut_question(&self) -> Option<&'static str> {
        match (self.origin, self.reference.kind) {
            (SourceOrigin::Explain(ExplainOrigin::Job), ChatSourceKind::Job) => {
                Some("How far along is it?")
            }
            (SourceOrigin::Explain(ExplainOrigin::Notification), ChatSourceKind::Job) => {
                Some("What happened with this job?")
            }
            (SourceOrigin::Explain(ExplainOrigin::Notification), ChatSourceKind::Readiness) => {
                Some("What happened with this readiness check?")
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum QaStatus {
    Settings(&'static str),
    Composer(&'static str),
    TurnRead(&'static str),
    Conversation(&'static str),
}

impl QaStatus {
    fn message(self) -> &'static str {
        match self {
            Self::Settings(message)
            | Self::Composer(message)
            | Self::TurnRead(message)
            | Self::Conversation(message) => message,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AssistantHealth {
    Checking,
    Starting,
    Startup(QaStartupStage),
    Ready,
    Waiting,
    Busy,
    Stopping,
    Off,
    Failed(QaAvailabilityReason),
    Unavailable,
    Unreachable,
}

impl AssistantHealth {
    pub(crate) fn caption(self) -> &'static str {
        match self {
            Self::Checking => "Checking",
            Self::Starting => "Starting",
            Self::Startup(stage) => startup_captions(stage).0,
            Self::Ready => "Ready",
            Self::Waiting => "Waiting",
            Self::Busy => "Busy",
            Self::Stopping => "Stopping",
            Self::Off => "Off",
            Self::Failed(reason) => match reason {
                QaAvailabilityReason::PackMissing => "Files missing",
                QaAvailabilityReason::PackInvalid => "Files invalid",
                QaAvailabilityReason::SandboxUnsupported => "Sandbox missing",
                QaAvailabilityReason::WorkerStartFailed => "Worker failed",
                QaAvailabilityReason::InsufficientResources => "Low resources",
                QaAvailabilityReason::ModelProvisionFailed => "Model setup failed",
                _ => "Failed",
            },
            Self::Unavailable => "Unavailable",
            Self::Unreachable => "Unreachable",
        }
    }

    pub(crate) fn tone(self) -> StatusTone {
        match self {
            Self::Ready => StatusTone::Ok,
            Self::Failed(_) => StatusTone::Err,
            Self::Stopping | Self::Unavailable | Self::Unreachable => StatusTone::Warn,
            Self::Off => StatusTone::Neutral,
            _ => StatusTone::Info,
        }
    }

    pub(crate) fn diagnostics(self) -> Option<&'static str> {
        match self {
            Self::Failed(reason) => problem_for_reason(reason).map(|problem| problem.details),
            _ => self.detail(),
        }
    }

    pub(crate) fn detail(self) -> Option<&'static str> {
        match self {
            Self::Failed(reason) => problem_for_reason(reason).map(|problem| problem.status),
            Self::Unreachable => Some("The selected backend did not respond."),
            _ => None,
        }
    }
}

pub(crate) struct InboxQa {
    binding: Option<Binding>,
    settings: Option<QaSettings>,
    latest: Option<QaTurn>,
    execution: execution::ObservedPhases,
    lifecycle: VecDeque<AssistantLifecycle>,
    history: TranscriptHistory,
    threads: threads::Threads,
    pending: Option<Pending>,
    /// The source selected by an Ask Assistant shortcut waiting for thread or worker readiness.
    queued_explanation: Option<ChatSourceReference>,
    admitted_question: Option<AdmittedQuestion>,
    recovery: Option<QuestionRecovery>,
    recovery_outcomes: VecDeque<(String, RecoveryOutcome)>,
    draft: TextEdit,
    scoped_drafts: HashMap<QaThreadScope, TextEdit>,
    analysis_sources: HashMap<String, AnalysisScope>,
    retired_analysis_sources: HashSet<String>,
    source: Option<SelectedSource>,
    status: Option<QaStatus>,
    settings_loaded: bool,
    settings_read_error: Option<ClientError>,
    details_open: bool,
    guide: Option<guide::Position>,
    sources_turn_id: Option<String>,
    trace_view: Option<TraceView>,
    trace_returning: bool,
    reply_scroll_offset: Rc<Cell<f32>>,
    disclosure_scroll_offset: Rc<Cell<f32>>,
    pending_inference: Option<bool>,
    settings_refresh_required: bool,
    request: Option<InFlight>,
    request_revision: u64,
    resume: bool,
    next_settings_at: f64,
    next_turn_at: f64,
    retry_count: u32,
}

impl Default for InboxQa {
    fn default() -> Self {
        Self {
            binding: None,
            settings: None,
            latest: None,
            execution: execution::ObservedPhases::default(),
            lifecycle: VecDeque::new(),
            history: TranscriptHistory::default(),
            threads: threads::Threads::default(),
            pending: None,
            queued_explanation: None,
            admitted_question: None,
            recovery: None,
            recovery_outcomes: VecDeque::new(),
            draft: TextEdit::new(""),
            scoped_drafts: HashMap::new(),
            analysis_sources: HashMap::new(),
            retired_analysis_sources: HashSet::new(),
            source: None,
            status: None,
            settings_loaded: false,
            settings_read_error: None,
            details_open: false,
            guide: None,
            sources_turn_id: None,
            trace_view: None,
            trace_returning: false,
            reply_scroll_offset: Rc::default(),
            disclosure_scroll_offset: Rc::default(),
            pending_inference: None,
            settings_refresh_required: false,
            request: None,
            request_revision: 0,
            resume: true,
            next_settings_at: 0.0,
            next_turn_at: 0.0,
            retry_count: 0,
        }
    }
}

impl InboxQa {
    fn selected_thread(&self) -> Option<&QaThreadScope> {
        self.settings
            .is_some_and(|settings| settings.supports_threads)
            .then_some(&self.threads.scope)
    }

    fn matches_thread(&self, scope: Option<&QaThreadScope>) -> bool {
        self.selected_thread()
            .is_none_or(|selected| Some(selected) == scope)
    }

    fn displayed_pending(&self) -> Option<&Pending> {
        self.pending
            .as_ref()
            .filter(|pending| self.matches_thread(pending.request.thread.as_ref()))
    }

    fn displayed_active(&self) -> Option<&QaTurn> {
        self.active()
            .filter(|turn| self.matches_thread(turn.thread.as_ref()))
    }

    fn explanation(&self) -> Option<(&SelectedSource, ExplainOrigin)> {
        if self.selected_thread().is_some() && self.threads.preview == threads::Preview::Closed {
            return None;
        }
        let source = self.source.as_ref()?;
        let origin = match source.origin {
            SourceOrigin::Explain(origin) => origin,
            SourceOrigin::Selection if self.threads.preview != threads::Preview::Closed => {
                if source.reference.kind == ChatSourceKind::Job {
                    ExplainOrigin::Job
                } else {
                    ExplainOrigin::Notification
                }
            }
            SourceOrigin::Selection => return None,
        };
        Some((source, origin))
    }

    fn begin_submission(&mut self, request: QaTurnRequest, origin: SubmissionOrigin) {
        if origin != SubmissionOrigin::Recovery {
            self.recovery = None;
        }
        let mut pending = Pending::new(request, origin);
        self.cancel_queued_explanation();
        if matches!(
            origin,
            SubmissionOrigin::Composer | SubmissionOrigin::Shortcut
        ) {
            let source = if self.selected_thread().is_some() {
                self.source.clone()
            } else {
                self.source.take()
            };
            pending.attachment = source.map(|source| SubmittedAttachment {
                source,
                draft_text: self.draft.text.clone(),
            });
        }
        self.threads.preview = threads::Preview::Closed;
        self.pending = Some(pending);
        self.history.select(None);
        self.reset_transcript_view();
        self.status = None;
    }

    fn composer_submission_pending(&self) -> bool {
        self.displayed_pending()
            .is_some_and(|pending| pending.origin == SubmissionOrigin::Composer)
    }

    /// An ordinary disconnect hides the exchange until the same authority is confirmed again.
    pub(crate) fn detach(&mut self) {
        self.request = None;
        self.cancel_queued_explanation();
        self.recovery = None;
        self.request_revision = self.request_revision.wrapping_add(1);
        self.settings_loaded = false;
        self.settings_read_error = None;
        self.history = TranscriptHistory::default();
        self.threads.detach();
        self.reset_transcript_view();
        self.request_resume();
    }

    fn retire(&mut self) {
        self.latest = None;
        self.execution = execution::ObservedPhases::default();
        self.lifecycle.clear();
        self.history = TranscriptHistory::default();
        self.threads.retire();
        self.reset_transcript_view();
        self.pending = None;
        self.cancel_queued_explanation();
        self.admitted_question = None;
        self.recovery = None;
        self.recovery_outcomes.clear();
        self.draft = TextEdit::new("");
        self.scoped_drafts.clear();
        self.source = None;
    }

    fn reset_sources_view(&mut self) {
        self.sources_turn_id = None;
    }

    pub(crate) fn reset_transcript_view(&mut self) {
        self.guide = None;
        self.reset_sources_view();
        self.trace_view = None;
        self.trace_returning = false;
        self.threads.returning = false;
    }

    pub(crate) fn close_thread_list(&mut self) {
        self.threads.close_list();
    }

    pub(crate) fn cancel_queued_explanation(&mut self) -> bool {
        self.queued_explanation.take().is_some()
    }

    pub(crate) fn request_resume(&mut self) {
        self.resume = true;
        self.next_turn_at = 0.0;
        self.next_settings_at = 0.0;
        self.history.next_refresh_at = 0.0;
        self.retry_count = 0;
    }

    fn active(&self) -> Option<&QaTurn> {
        self.latest.as_ref().filter(|turn| active(turn.state))
    }

    fn mutation_in_flight(&self) -> bool {
        self.request
            .as_ref()
            .is_some_and(|request| request.kind.changes_backend())
    }

    fn settings_change_pending(&self) -> bool {
        self.pending_inference.is_some()
            || self.settings_refresh_required
            || self
                .request
                .as_ref()
                .is_some_and(|task| task.kind == Kind::Update)
    }

    fn excluded_source(&self, source: &ChatSourceReference) -> bool {
        source.kind == ChatSourceKind::VigilObservation
            || (source.kind == ChatSourceKind::Job
                && self.retired_analysis_sources.contains(&source.id))
    }

    fn excluded_turn(&self, turn: &QaTurn) -> bool {
        // Also reject legacy responses which carried a citation without
        // a source-scoped thread. Never republish them in general history.
        turn.thread
            .as_ref()
            .and_then(QaThreadScope::source)
            .is_some_and(|source| self.excluded_source(source))
            || turn
                .thinking_sources
                .iter()
                .any(|source| source.kind == ChatSourceKind::VigilObservation)
            || turn
                .findings
                .iter()
                .any(|finding| finding.source.kind == ChatSourceKind::VigilObservation)
    }

    fn adopt(&mut self, mut turn: Option<QaTurn>) {
        if turn.as_ref().is_some_and(|turn| self.excluded_turn(turn)) {
            return;
        }
        if let (Some(old), Some(next)) = (&self.latest, &turn) {
            if old.turn_id == next.turn_id
                && (old.thread != next.thread || next.cursor < old.cursor)
            {
                return;
            }
        }
        if turn.as_ref().map(|turn| &turn.turn_id) != self.latest.as_ref().map(|turn| &turn.turn_id)
        {
            self.execution = execution::ObservedPhases::default();
        }
        if let Some(turn) = &mut turn {
            if turn.state.is_terminal() {
                turn.provisional_reply = None;
            }
            self.record_execution(&turn.turn_id, turn.cursor, turn.state, turn.stage);
        }
        if self.admitted_question.as_ref().is_some_and(|admitted| {
            turn.as_ref().is_none_or(|turn| {
                turn.turn_id != admitted.turn_id
                    || (turn.state.is_terminal() && !recoverable_question(turn))
            })
        }) {
            self.admitted_question = None;
        }
        let previous = self
            .latest
            .as_ref()
            .filter(|turn| self.matches_thread(turn.thread.as_ref()));
        let updated = turn
            .as_ref()
            .filter(|turn| self.matches_thread(turn.thread.as_ref()));
        if previous.map(|turn| &turn.turn_id) != updated.map(|turn| &turn.turn_id) {
            self.trace_returning = false;
            self.history.next_refresh_at = 0.0;
        } else if previous.is_some_and(|turn| !turn.state.is_terminal())
            && updated.is_some_and(|turn| turn.state.is_terminal())
        {
            self.history.next_refresh_at = 0.0;
        }
        if updated.is_some() && self.threads.preview == threads::Preview::Initial {
            self.threads.preview = threads::Preview::Closed;
        }
        self.latest = turn;
        self.reconcile_history_selection();
    }

    fn adopt_events(&mut self, mut page: QaEventPage) -> bool {
        if self.excluded_turn(&page.turn) {
            return false;
        }
        let Some(previous) = self.latest.as_ref().filter(|previous| {
            previous.turn_id == page.turn.turn_id
                && previous.thread == page.turn.thread
                && previous.cursor <= page.turn.cursor
        }) else {
            return false;
        };
        let previous_cursor = previous.cursor;
        // A page can deliver several stages at once. Apply only events within its
        // advancing cursor range and use the canonical snapshot for the final cursor.
        page.events.sort_unstable_by_key(|event| event.sequence);
        for event in page.events {
            if event.sequence > previous_cursor
                && event.sequence < page.turn.cursor
                && active(event.state)
            {
                self.record_execution(&page.turn.turn_id, event.sequence, event.state, event.stage);
            }
        }
        self.adopt(Some(page.turn));
        true
    }

    fn record_execution(
        &mut self,
        turn_id: &str,
        cursor: u64,
        state: QaTurnState,
        stage: Option<QaTurnStage>,
    ) {
        if !self.execution.observe(cursor, state, stage) {
            return;
        }
        if self.lifecycle.back().is_some_and(|last| {
            last.turn_id == turn_id
                && (cursor <= last.cursor || (last.state == state && last.stage == stage))
        }) {
            return;
        }
        self.lifecycle.push_back(AssistantLifecycle {
            turn_id: turn_id.to_owned(),
            cursor,
            state,
            stage,
            observed_at: Utc::now(),
        });
        if self.lifecycle.len() > inbox::MAX_ITEMS {
            self.lifecycle.pop_front();
        }
    }

    fn primary_turn(&self) -> Option<&QaTurn> {
        let latest = self
            .latest
            .as_ref()
            .filter(|turn| self.matches_thread(turn.thread.as_ref()));
        let archived = self
            .history
            .turns
            .iter()
            .find(|turn| self.matches_thread(turn.thread.as_ref()));
        let (Some(latest), Some(archived)) = (latest, archived) else {
            return latest.or(archived);
        };
        if self.selected_thread().is_none()
            || !latest.state.is_terminal()
            || latest.turn_id == archived.turn_id
        {
            return Some(latest);
        }
        let archived_is_newer = match archived.completed_at.zip(latest.completed_at) {
            Some((archived_at, latest_at)) if archived_at != latest_at => archived_at > latest_at,
            // When the public timestamps cannot order the turns, rely on their order in the
            // newest-first scoped response only if that response also includes the cached turn.
            _ => self.history.turns.iter().any(|turn| {
                turn.turn_id == latest.turn_id && self.matches_thread(turn.thread.as_ref())
            }),
        };
        Some(if archived_is_newer { archived } else { latest })
    }

    fn earlier_turns(&self) -> impl Iterator<Item = &QaTurn> {
        let primary = if self.displayed_pending().is_none() {
            self.primary_turn()
        } else {
            None
        };
        self.history.turns.iter().filter(move |turn| {
            self.matches_thread(turn.thread.as_ref())
                && primary.is_none_or(|current| turn.turn_id != current.turn_id)
        })
    }

    fn history_position(&self) -> usize {
        self.history.selected.as_ref().map_or(0, |id| {
            self.earlier_turns()
                .position(|turn| &turn.turn_id == id)
                .map_or(0, |index| index + 1)
        })
    }

    fn browsed_turn(&self) -> Option<&QaTurn> {
        let id = self.history.selected.as_ref()?;
        self.earlier_turns().find(|turn| &turn.turn_id == id)
    }

    fn reconcile_history_selection(&mut self) {
        if self.history.selected.is_some() && self.browsed_turn().is_none() {
            self.history.select(None);
        }
        if self.guide.as_ref().is_some_and(|position| {
            self.browsed_turn()
                .or_else(|| self.primary_turn())
                .is_none_or(|turn| !position.matches(turn))
        }) {
            self.guide = None;
        }
        if self.sources_turn_id.as_ref().is_some_and(|turn_id| {
            self.browsed_turn()
                .or_else(|| self.primary_turn())
                .is_none_or(|turn| &turn.turn_id != turn_id || turn.findings.is_empty())
        }) {
            self.reset_sources_view();
        }
        if self.trace_view.as_ref().is_some_and(|view| {
            self.browsed_turn()
                .or_else(|| self.primary_turn())
                .is_none_or(|turn| turn.turn_id != view.turn_id || turn.thinking_trace.is_none())
        }) {
            self.trace_view = None;
        }
    }

    fn replace_history(&mut self, turns: Vec<QaTurn>, now: f64) {
        let mut seen = HashSet::new();
        self.history.turns = turns
            .into_iter()
            .filter(|turn| !self.excluded_turn(turn))
            .take(QA_MAX_RETAINED_TURNS)
            .filter(|turn| {
                turn.state.is_terminal()
                    && turn.provisional_reply.is_none()
                    && seen.insert(turn.turn_id.clone())
            })
            .collect();
        self.history.next_refresh_at = now + HISTORY_REFRESH;
        self.reconcile_history_selection();
    }

    fn can_browse(&self, direction: HistoryDirection) -> bool {
        let position = self.history_position();
        match direction {
            HistoryDirection::Previous => self.earlier_turns().nth(position).is_some(),
            HistoryDirection::Next => position != 0,
        }
    }

    fn browse(&mut self, direction: HistoryDirection) -> bool {
        let position = self.history_position();
        let next = match direction {
            HistoryDirection::Previous => {
                let Some(turn) = self.earlier_turns().nth(position) else {
                    return false;
                };
                Some(turn.turn_id.clone())
            }
            HistoryDirection::Next if position != 0 => position
                .checked_sub(2)
                .and_then(|index| self.earlier_turns().nth(index))
                .map(|turn| turn.turn_id.clone()),
            HistoryDirection::Next => return false,
        };
        self.history.select(next);
        self.reset_transcript_view();
        true
    }

    fn apply_settings(&mut self, settings: QaSettings, now: f64) {
        let generation_changed = self
            .settings
            .as_ref()
            .is_some_and(|old| settings.generation != old.generation);
        let threads_removed = !settings.supports_threads && self.selected_thread().is_some();
        if !settings.enabled || threads_removed {
            self.retire();
            self.resume = true;
        } else if generation_changed {
            // Settings describe worker readiness. Only a turn observation can
            // settle the outstanding admission or change the accepted lifecycle.
            self.request_resume();
        }
        if self.settings.and_then(|old| old.availability_reason) != settings.availability_reason {
            self.details_open = false;
        }
        self.settings = Some(settings);
        self.settings_loaded = true;
        self.settings_read_error = None;
        self.pending_inference = None;
        self.settings_refresh_required = false;
        let transitioning = |phase| matches!(phase, QaPhase::Starting | QaPhase::Stopping);
        let tracking_startup = settings.startup_stage.is_some()
            || transitioning(settings.phase)
            || settings
                .generator
                .is_some_and(|generator| transitioning(generator.phase));
        self.next_settings_at = now
            + if tracking_startup {
                STARTUP_REFRESH
            } else {
                SETTINGS_REFRESH
            };
    }

    fn accept_pending(&mut self, turn: &QaTurn) -> Option<SubmissionOrigin> {
        let same_thread = self.matches_thread(turn.thread.as_ref());
        if !self.pending.as_ref().is_some_and(|pending| {
            pending.request.request_id == turn.request_id && pending.request.thread == turn.thread
        }) {
            return None;
        }
        let pending = self.pending.take()?;
        let origin = pending.origin;
        self.admitted_question = Some(AdmittedQuestion {
            turn_id: turn.turn_id.clone(),
            request: pending.request,
        });
        if same_thread {
            self.history.select(None);
            if origin == SubmissionOrigin::Composer {
                self.draft = TextEdit::new("");
            }
            self.status = None;
        }
        self.resume = false;
        Some(origin)
    }

    fn record_recovery(&mut self, request_id: String, outcome: RecoveryOutcome) {
        self.recovery_outcomes.push_front((request_id, outcome));
        self.recovery_outcomes
            .truncate(QA_MAX_THREADS * QA_MAX_RETAINED_TURNS);
    }

    fn recovery_outcome(&self, request_id: &str) -> Option<RecoveryOutcome> {
        self.recovery_outcomes
            .iter()
            .find_map(|(id, outcome)| (id == request_id).then_some(*outcome))
    }

    fn reject_submission(&mut self, error: ClientError, now: f64) -> Option<SubmissionOrigin> {
        let pending = self.pending.take();
        let same_thread = pending
            .as_ref()
            .is_none_or(|pending| self.matches_thread(pending.request.thread.as_ref()));
        let origin = pending
            .as_ref()
            .filter(|_| same_thread)
            .map(|pending| pending.origin);
        if same_thread && !denied(error) {
            let can_restore = |attachment: &SubmittedAttachment| {
                attachment.draft_text == self.draft.text
                    && self.source.as_ref().is_none_or(|current| {
                        self.selected_thread().is_some()
                            && current.reference == attachment.source.reference
                            && current.origin == attachment.source.origin
                    })
            };
            if let Some(attachment) = pending
                .and_then(|pending| pending.attachment)
                .filter(can_restore)
            {
                self.source = Some(attachment.source);
                if self.selected_thread().is_some() {
                    self.threads.preview = threads::Preview::Retry;
                }
            }
        }
        let unavailable = matches!(error, ClientError::Status(503));
        if same_thread {
            self.status = (!unavailable).then(|| QaStatus::Composer(status_message(error)));
        }
        self.settings_refresh_required |= unavailable;
        self.next_settings_at = now;
        origin
    }

    fn retry_after(&mut self, now: f64) -> f64 {
        self.retry_count = (self.retry_count + 1).min(5);
        let delay = (0.25 * f64::from(1 << self.retry_count)).min(SETTINGS_REFRESH);
        let jitter = f64::from((self.request_revision % 10) as u32) * 0.022;
        now + delay + jitter
    }
}

fn active(state: QaTurnState) -> bool {
    matches!(state, QaTurnState::Queued | QaTurnState::Running)
}

fn recoverable_question(turn: &QaTurn) -> bool {
    turn.state == QaTurnState::InsufficientContext
        && !matches!(
            turn.limitation,
            Some(QaTurnLimitation::CapabilityUnavailable | QaTurnLimitation::QuestionTooLong)
        )
}

fn denied(error: ClientError) -> bool {
    matches!(error, ClientError::Status(401 | 403))
}

fn admission_rejected(error: ClientError) -> bool {
    matches!(
        error,
        ClientError::Status(400..=407 | 409..=499 | 503)
            | ClientError::InvalidRequest
            | ClientError::RequestTooLarge
    )
}

fn status_message(error: ClientError) -> &'static str {
    match error {
        ClientError::Status(401 | 403) => "This registration is no longer authorized.",
        ClientError::Status(409) => "The backend state changed. Check the current state and retry.",
        ClientError::Status(429) => "Backend inference is busy. Try again shortly.",
        ClientError::Status(503) => "Backend inference is unavailable.",
        ClientError::Transport | ClientError::Timeout => "The selected backend did not respond.",
        _ => "Backend inference could not complete the request.",
    }
}

impl State {
    /// Install synthetic QA data for an effects-disabled native fixture.
    #[doc(hidden)]
    pub fn seed_inbox_qa_fixture(&mut self, settings: QaSettings, turn: Option<QaTurn>) {
        if !self.fixture {
            return;
        }
        if let Some(capabilities) = &mut self.connection.capabilities {
            if !capabilities
                .features
                .iter()
                .any(|feature| feature == INBOX_QA_V2_FEATURE)
            {
                capabilities.features.push(INBOX_QA_V2_FEATURE.into());
            }
        }
        self.inbox_qa.apply_settings(settings, self.clock);
        self.inbox_qa.adopt(turn);
        self.inbox_qa.resume = false;
    }

    /// Exercise the guided Inbox contract in an effects-disabled native fixture.
    #[doc(hidden)]
    pub fn fixture_enable_guided_inbox(&mut self) {
        if self.fixture {
            if let Some(settings) = &mut self.inbox_qa.settings {
                settings.supports_guided_inbox = true;
                self.inbox.tab = inbox::DrawerTab::Assistant;
                self.inbox.transcript_collapsed = false;
            }
        }
    }

    /// Install synthetic retained transcript exchanges for a native fixture.
    #[doc(hidden)]
    pub fn seed_inbox_qa_history_fixture(&mut self, turns: Vec<QaTurn>) {
        if self.fixture {
            if let Some(capabilities) = &mut self.connection.capabilities {
                if !capabilities
                    .features
                    .iter()
                    .any(|feature| feature == QA_HISTORY_FEATURE)
                {
                    capabilities.features.push(QA_HISTORY_FEATURE.into());
                }
            }
            self.inbox_qa.replace_history(turns, self.clock);
        }
    }

    /// Open the synthetic Computer settings with QA availability details expanded.
    #[doc(hidden)]
    pub fn fixture_show_gateway_qa_details(&mut self) {
        if self.fixture {
            self.inbox.close();
            self.open_computer_settings();
            self.inbox_qa.details_open = true;
        }
    }

    /// Show a synthetic notification question after its admission was rejected.
    #[doc(hidden)]
    pub fn fixture_show_inbox_qa_busy(&mut self, notice_id: u64, question: &str) {
        if !self.fixture {
            return;
        }
        self.fixture_submit_inbox_notification(notice_id, "fixture-busy-request", question);
        let _ = self
            .inbox_qa
            .reject_submission(ClientError::Status(429), self.clock);
    }

    /// Show a synthetic accepted notification question after its observation expired.
    #[doc(hidden)]
    pub fn fixture_show_inbox_qa_expired(&mut self, notice_id: u64, turn: QaTurn) {
        if !self.fixture {
            return;
        }
        self.fixture_submit_inbox_notification(notice_id, &turn.request_id, &turn.question);
        let _ = self.inbox_qa.accept_pending(&turn);
        self.inbox_qa.adopt(Some(turn));
    }

    fn fixture_submit_inbox_notification(
        &mut self,
        notice_id: u64,
        request_id: &str,
        question: &str,
    ) {
        let (reference, title) = self
            .notification_source(notice_id)
            .expect("fixture notification source");
        self.inbox_qa.source = Some(SelectedSource {
            reference,
            title: title.to_owned(),
            origin: SourceOrigin::Explain(ExplainOrigin::Notification),
        });
        self.inbox_qa.draft = TextEdit::new(question);
        let context = self
            .registration
            .context
            .as_ref()
            .expect("fixture registration");
        let request = self
            .inbox_question_request(request_id.to_owned(), context, question)
            .expect("fixture attached question");
        self.inbox_qa
            .begin_submission(request, SubmissionOrigin::Composer);
    }

    /// Display the synthetic turn's accepted trace in the production Inbox.
    #[doc(hidden)]
    pub fn fixture_show_inbox_qa_trace(&mut self) {
        if self.fixture {
            if let Some(turn) = self
                .displayed_inbox_qa_turn()
                .filter(|turn| turn.thinking_trace.is_some())
            {
                self.inbox_qa.trace_view = Some(TraceView {
                    turn_id: turn.turn_id.clone(),
                    reply_offset: 0.0,
                });
            }
        }
    }

    pub(crate) fn supports_inbox_qa(&self) -> bool {
        self.is_local_backend()
            && self.connected()
            && self.registration.context.is_some()
            && self.permission(Permission::ReadBackend)
            && self
                .connection
                .capabilities
                .as_ref()
                .is_some_and(|capabilities| {
                    capabilities
                        .features
                        .iter()
                        .any(|feature| feature == INBOX_QA_V2_FEATURE)
                })
    }

    fn supports_inbox_qa_history(&self) -> bool {
        self.supports_inbox_qa()
            && self.permission(Permission::ReadWorkstationActivity)
            && (self.supports_inbox_threads()
                || self
                    .connection
                    .capabilities
                    .as_ref()
                    .is_some_and(|capabilities| {
                        capabilities
                            .features
                            .iter()
                            .any(|feature| feature == QA_HISTORY_FEATURE)
                    }))
    }

    fn browsed_inbox_qa_turn(&self) -> Option<&QaTurn> {
        if self.supports_inbox_qa_history() {
            self.inbox_qa.browsed_turn()
        } else {
            None
        }
    }

    fn displayed_inbox_qa_turn(&self) -> Option<&QaTurn> {
        let qa = &self.inbox_qa;
        if self.supports_inbox_threads() && qa.threads.awaiting_source_admission() {
            None
        } else if let Some(turn) = self.browsed_inbox_qa_turn() {
            Some(turn)
        } else if qa.displayed_pending().is_some() {
            None
        } else if self.supports_inbox_qa_history() {
            qa.primary_turn()
        } else {
            qa.latest
                .as_ref()
                .filter(|turn| qa.matches_thread(turn.thread.as_ref()))
        }
    }

    pub(crate) fn workstation_assistant_events(&self) -> impl Iterator<Item = &AssistantLifecycle> {
        let authorized =
            self.inbox_qa_visible() && self.permission(Permission::ReadWorkstationActivity);
        self.inbox_qa.lifecycle.iter().filter(move |_| authorized)
    }

    pub(crate) fn has_inbox_qa_exchange(&self) -> bool {
        self.inbox_qa_visible()
            && !self.inbox_threads_open()
            && (execution::has_contextual_issue(self)
                || (self.inbox_qa.explanation().is_none()
                    && (self.displayed_inbox_qa_turn().is_some()
                        || self.inbox_qa.displayed_pending().is_some())))
    }

    fn toggle_inbox_transcript(&mut self, tx: &mut Tx) {
        if !self.inbox.open || !self.inbox_qa_visible() {
            return;
        }
        self.inbox.transcript_collapsed = !self.inbox.transcript_collapsed;
        if self.inbox.transcript_collapsed {
            self.inbox_qa.cancel_queued_explanation();
            self.inbox_qa.threads.returning = false;
            self.refresh_inbox_thread_list(tx);
        } else {
            self.restore_inbox_transcript_scroll(tx);
        }
        tx.focus(TRANSCRIPT_TOGGLE, tx.focus_visible());
    }

    pub(crate) fn restore_inbox_transcript_scroll(&self, tx: &mut Tx) {
        let qa = &self.inbox_qa;
        if self.inbox_threads_open() {
            tx.scroll_to_y(threads::THREADS_SCROLL, qa.disclosure_scroll_offset.get());
        } else if self.displayed_trace_open()
            || self.displayed_sources_open()
            || qa.explanation().is_some()
        {
            tx.scroll_to_y(inbox::SCROLL, qa.disclosure_scroll_offset.get());
        } else if self.inbox.transcript_at_bottom && follows_transcript_reply(self) {
            tx.scroll_to_bottom_instant(inbox::SCROLL);
        } else {
            tx.scroll_to_y(inbox::SCROLL, qa.reply_scroll_offset.get());
        }
    }

    fn displayed_sources_open(&self) -> bool {
        self.inbox_qa
            .sources_turn_id
            .as_ref()
            .is_some_and(|turn_id| {
                self.displayed_inbox_qa_turn()
                    .is_some_and(|turn| &turn.turn_id == turn_id && !turn.findings.is_empty())
            })
    }

    fn displayed_thinking_trace(&self) -> Option<&QaThinkingTrace> {
        if self.inbox_qa.resume {
            return None;
        }
        self.displayed_inbox_qa_turn()?.thinking_trace.as_ref()
    }

    fn displayed_trace_open(&self) -> bool {
        self.displayed_thinking_trace().is_some()
            && self.inbox_qa.trace_view.as_ref().is_some_and(|view| {
                self.displayed_inbox_qa_turn()
                    .is_some_and(|turn| turn.turn_id == view.turn_id)
            })
    }

    fn show_inbox_qa_trace(&mut self, turn_id: &str, tx: &mut Tx) {
        if !self.inbox.open
            || !self.inbox_qa_visible()
            || self.displayed_sources_open()
            || self.displayed_thinking_trace().is_none()
            || self
                .displayed_inbox_qa_turn()
                .is_none_or(|turn| turn.turn_id != turn_id)
        {
            return;
        }
        self.inbox_qa.threads.returning = false;
        self.inbox_qa.trace_returning = false;
        self.inbox_qa.trace_view = Some(TraceView {
            turn_id: turn_id.to_owned(),
            reply_offset: self.inbox_qa.reply_scroll_offset.get(),
        });
        tx.scroll_to_y(crate::inbox::SCROLL, 0.0);
        tx.focus(TRACE_BACK, tx.focus_visible());
    }

    pub(crate) fn dismiss_inbox_qa_trace(&mut self, tx: &mut Tx) -> bool {
        if !self.inbox.open || !self.inbox_qa_visible() || !self.displayed_trace_open() {
            return false;
        }
        let Some(view) = self.inbox_qa.trace_view.take() else {
            return false;
        };
        self.inbox_qa.threads.returning = false;
        self.inbox_qa.trace_returning = true;
        tx.scroll_to_y(crate::inbox::SCROLL, view.reply_offset);
        tx.focus(TRACE_TOGGLE, tx.focus_visible());
        true
    }

    fn show_inbox_qa_sources(&mut self, turn_id: &str, tx: &mut Tx) {
        if !self.inbox.open
            || !self.inbox_qa_visible()
            || self.displayed_trace_open()
            || self
                .displayed_inbox_qa_turn()
                .is_none_or(|turn| turn.turn_id != turn_id || turn.findings.is_empty())
        {
            return;
        }
        self.inbox_qa.sources_turn_id = Some(turn_id.to_owned());
        self.inbox_qa.threads.returning = false;
        self.inbox_qa.trace_returning = false;
        tx.scroll_to_y(inbox::SCROLL, 0.0);
        tx.focus(SOURCES_BACK, tx.focus_visible());
        tx.scroll_into_view(SOURCES_BACK);
    }

    pub(crate) fn dismiss_inbox_qa_sources(&mut self, tx: &mut Tx) -> bool {
        if !self.inbox.open
            || !self.inbox_qa_visible()
            || !self.displayed_sources_open()
            || self
                .displayed_inbox_qa_turn()
                .is_none_or(|turn| turn.findings.is_empty())
        {
            return false;
        }
        self.inbox_qa.reset_sources_view();
        self.inbox_qa.threads.returning = false;
        self.restore_inbox_transcript_scroll(tx);
        tx.focus(SOURCES_TOGGLE, tx.focus_visible());
        tx.scroll_into_view(SOURCES_TOGGLE);
        true
    }

    pub(crate) fn supports_workstation_triage(&self) -> bool {
        self.supports_inbox_qa()
            && self
                .connection
                .capabilities
                .as_ref()
                .is_some_and(|capabilities| {
                    capabilities
                        .features
                        .iter()
                        .any(|feature| feature == QA_TRIAGE_FEATURE)
                })
    }

    fn supports_model_settings(&self) -> bool {
        self.supports_inbox_qa()
            && self
                .connection
                .capabilities
                .as_ref()
                .is_some_and(|capabilities| {
                    capabilities
                        .features
                        .iter()
                        .any(|feature| feature == QA_MODEL_SETTINGS_FEATURE)
                })
    }

    pub(crate) fn inbox_qa_settings(&self) -> Option<&QaSettings> {
        (self.supports_inbox_qa()
            && self.inbox_qa.settings_loaded
            && (self.fixture
                || self
                    .inbox_qa
                    .binding
                    .as_ref()
                    .is_some_and(|binding| binding.matches(self))))
        .then_some(self.inbox_qa.settings.as_ref())
        .flatten()
    }

    pub(crate) fn assistant_settings_unconfirmed(&self) -> bool {
        let denied_for_current_scope = self.inbox_qa.settings_read_error.is_some_and(denied)
            && (self.fixture
                || self
                    .inbox_qa
                    .binding
                    .as_ref()
                    .is_some_and(|binding| binding.matches(self)));
        self.supports_inbox_qa() && self.inbox_qa_settings().is_none() && !denied_for_current_scope
    }

    pub(crate) fn assistant_health(&self) -> Option<AssistantHealth> {
        let qa = &self.inbox_qa;
        // Only describe the last enablement confirmed by this registration and backend.
        if !self.supports_inbox_qa()
            || (!self.fixture
                && !qa
                    .binding
                    .as_ref()
                    .is_some_and(|binding| binding.matches(self)))
        {
            return None;
        }
        if !qa
            .pending_inference
            .or(qa.settings.map(|settings| settings.enabled))?
        {
            return None;
        }
        if let Some(error) = qa.settings_read_error {
            return match error {
                ClientError::Status(401 | 403) => None,
                ClientError::Transport | ClientError::Timeout => Some(AssistantHealth::Unreachable),
                ClientError::Status(429) => Some(AssistantHealth::Busy),
                _ => Some(AssistantHealth::Unavailable),
            };
        }
        if qa.settings_refresh_required || !qa.settings_loaded {
            return Some(AssistantHealth::Checking);
        }
        if qa.pending_inference == Some(true) {
            return Some(AssistantHealth::Starting);
        }
        let settings = qa.settings?;
        if let Some(stage) = current_startup_stage(settings) {
            return Some(AssistantHealth::Startup(stage));
        }
        let generator = settings.generator;
        let health = match settings.phase {
            QaPhase::Ready if self.inbox_generator_ready() => {
                match qa.active().map(|turn| turn.state) {
                    Some(QaTurnState::Queued) => AssistantHealth::Waiting,
                    Some(QaTurnState::Running) => AssistantHealth::Busy,
                    _ if qa.pending.is_some() => AssistantHealth::Waiting,
                    _ => AssistantHealth::Ready,
                }
            }
            QaPhase::Starting => AssistantHealth::Starting,
            QaPhase::Stopping => AssistantHealth::Stopping,
            QaPhase::Off => AssistantHealth::Off,
            _ => {
                let reason = settings
                    .availability_reason
                    .or(generator.and_then(|value| value.reason));
                if let Some(reason) = reason.filter(|&reason| problem_for_reason(reason).is_some())
                {
                    AssistantHealth::Failed(reason)
                } else {
                    match generator.map(|value| value.phase) {
                        Some(QaPhase::Starting) => AssistantHealth::Starting,
                        Some(QaPhase::Stopping) => AssistantHealth::Stopping,
                        Some(QaPhase::Off) => AssistantHealth::Off,
                        _ => AssistantHealth::Unavailable,
                    }
                }
            }
        };
        Some(health)
    }

    pub(crate) fn can_manage_inbox_qa(&self) -> bool {
        self.permission(Permission::ManageConfiguration)
            && self
                .inbox_qa_settings()
                .is_some_and(|settings| settings.can_manage)
    }

    pub(crate) fn assistant_settings_visible(&self) -> bool {
        self.inbox_qa.pending_inference != Some(false)
            && self
                .inbox_qa_settings()
                .is_some_and(|settings| settings.enabled && settings.phase != QaPhase::Stopping)
    }

    pub(crate) fn inbox_qa_visible(&self) -> bool {
        (self.assistant_settings_visible()
            || (self
                .inbox_qa_settings()
                .is_some_and(|settings| settings.enabled)
                && (self.inbox_qa.active().is_some() || self.inbox_qa.pending.is_some())))
            && (self.supports_workstation_triage()
                || self.permission(Permission::ReadWorkstationActivity))
    }

    fn inbox_generator_ready(&self) -> bool {
        let qa = &self.inbox_qa;
        qa.pending_inference.is_none()
            && !qa.settings_refresh_required
            && self.inbox_qa_settings().is_some_and(|settings| {
                settings.enabled
                    && settings.phase == QaPhase::Ready
                    && settings.generator.map_or_else(
                        || !self.supports_model_settings(),
                        |generator| {
                            generator.phase == QaPhase::Ready
                                && generator.effective.is_some_and(|effective| {
                                    if settings.supports_next_routes {
                                        effective.is_gpt2()
                                    } else {
                                        generator
                                            .preference
                                            .explicit_target()
                                            .is_none_or(|preferred| preferred == effective)
                                    }
                                })
                        },
                    )
            })
    }

    pub(crate) fn can_start_inbox_explanation(&self) -> bool {
        self.inbox_available()
            && self.supports_workstation_triage()
            && self.inbox_qa_visible()
            && self.permission(Permission::SubmitInteractive)
            && (self.supports_inbox_threads()
                || (self.inbox_qa.selected_thread().is_none()
                    && self.inbox_generator_ready()
                    && self.inbox_qa.pending.is_none()
                    && self.inbox_qa.active().is_none()))
    }

    pub(crate) fn guided_inbox(&self) -> bool {
        self.inbox_qa_settings()
            .is_some_and(|settings| settings.supports_guided_inbox)
    }

    pub(crate) fn inbox_uses_inline_assistant(&self) -> bool {
        self.venture_assistant_visible()
            || self.guided_inbox()
            || self.inbox_qa.source.as_ref().is_some_and(|source| {
                matches!(
                    source.origin,
                    SourceOrigin::Explain(ExplainOrigin::Analysis)
                )
            })
    }

    pub(crate) fn inbox_contextual_surface(&self) -> bool {
        self.inbox_uses_inline_assistant()
            && self.inbox.tab == inbox::DrawerTab::Assistant
            && self.inbox_qa.source.is_some()
    }

    fn can_type_inbox_question(&self) -> bool {
        if !self.supports_inbox_threads() {
            return self
                .inbox_qa
                .source
                .as_ref()
                .is_some_and(|source| self.can_ask_about_inbox_source(&source.reference));
        }
        self.inbox_qa.threads.can_submit()
            && self
                .inbox_qa
                .selected_thread()
                .and_then(QaThreadScope::source)
                .is_some_and(|source| self.can_ask_about_inbox_source(source))
    }

    pub(crate) fn can_ask_about_inbox_source(&self, source: &ChatSourceReference) -> bool {
        if self.inbox_qa.excluded_source(source) {
            return false;
        }
        matches!(source.kind, ChatSourceKind::Job | ChatSourceKind::Readiness)
            && self.permits_chat_source(source)
            && (source.kind != ChatSourceKind::Job || !self.triage_job_is_shared(&source.id))
    }

    #[cfg(test)]
    pub(crate) fn explain_inbox_source(
        &mut self,
        source: &ChatSourceReference,
        name: &str,
        origin: ExplainOrigin,
        tx: &mut Tx,
    ) {
        self.explain_selected_source(source, name, origin, None, tx);
    }

    pub(crate) fn open_activity_assistant_route(
        &mut self,
        source: &ChatSourceReference,
        name: &str,
        origin: ExplainOrigin,
        tx: &mut Tx,
    ) -> bool {
        if !self.explain_selected_source(source, name, origin, None, tx) {
            return false;
        }
        if origin == ExplainOrigin::Notification {
            self.enter_workstation_notice(tx);
        }
        self.show_admitted_assistant_route(tx);
        true
    }

    pub(crate) fn open_analysis_assistant_route(
        &mut self,
        source: &ChatSourceReference,
        scope: &AnalysisScope,
        title: &str,
        finding: Option<(&str, &str)>,
        tx: &mut Tx,
    ) -> bool {
        let modal_product =
            self.analysis_product_visible() && !self.analysis_pinned_product_visible();
        self.preserve_suspended_inbox(|state| {
            if !state.explain_analysis_selection(source, title, finding, tx) {
                return false;
            }
            if matches!(
                scope.dataset,
                fleetworks_contracts::analysis::DatasetKey::Actors
                    | fleetworks_contracts::analysis::DatasetKey::Bbk { session_id: None }
            ) {
                state
                    .inbox_qa
                    .analysis_sources
                    .insert(source.id.clone(), scope.clone());
            }
            if modal_product {
                // The older product dialog is modal, so its conversation has its own page.
                state.show_admitted_assistant_route(tx);
            } else {
                // Studio's inline product and its dock remain visible together.
                if state.can_type_inbox_question() {
                    tx.focus(COMPOSER, tx.focus_visible());
                } else {
                    tx.focus(inbox::CLOSE_TOGGLE, tx.focus_visible());
                }
            }
            true
        })
    }

    pub(crate) fn retire_changed_analysis_assistant_sources(&mut self) {
        let retired: HashSet<_> = self
            .inbox_qa
            .analysis_sources
            .iter()
            .filter(|(_, scope)| self.analysis_scope_revision_changed(scope))
            .map(|(job_id, _)| job_id.clone())
            .collect();
        if retired.is_empty() {
            return;
        }

        let qa = &mut self.inbox_qa;
        let retired_source = |source: &ChatSourceReference| {
            source.kind == ChatSourceKind::Job && retired.contains(&source.id)
        };
        let retired_thread = |scope: &QaThreadScope| scope.source().is_some_and(retired_source);
        qa.analysis_sources.retain(|job, _| !retired.contains(job));
        qa.retired_analysis_sources.extend(retired.iter().cloned());
        qa.scoped_drafts.retain(|scope, _| !retired_thread(scope));
        qa.threads.retire_sources(retired_thread);
        qa.history
            .turns
            .retain(|turn| !turn.thread.as_ref().is_some_and(retired_thread));

        let active_thread = qa.selected_thread().is_some_and(retired_thread);
        let stale_turn = qa
            .latest
            .as_ref()
            .and_then(|turn| turn.thread.as_ref())
            .is_some_and(retired_thread);
        let stale_pending = qa
            .pending
            .as_ref()
            .and_then(|pending| pending.request.thread.as_ref())
            .is_some_and(retired_thread);
        if stale_turn {
            qa.adopt(None);
            qa.admitted_question = None;
            qa.recovery = None;
        }
        if stale_pending {
            qa.pending = None;
        }
        if active_thread || stale_turn || stale_pending {
            // Fence in-flight responses before a fresh request can resume the Assistant.
            qa.request = None;
            qa.request_revision = qa.request_revision.wrapping_add(1);
            qa.request_resume();
        }
        if active_thread {
            // Selecting General would normally save the previous composer for later.
            qa.draft = TextEdit::new("");
            self.set_inbox_thread(QaThreadScope::General, None, None, self.clock);
            self.inbox.clear_chat_popout();
        }
    }

    fn show_admitted_assistant_route(&mut self, tx: &mut Tx) {
        self.workspace_return = None;
        self.navigate_destination(WorkspaceRoute::Assistant.page(), tx);
        self.workspace_destination = Some(WorkspaceRoute::Assistant);
        self.remember_inbox_opener("general-assistant-starter");
        self.inbox.clear_chat_popout();
        self.select_inbox_tab(inbox::DrawerTab::Assistant, tx);
        self.focus_assistant_handoff(tx);
    }

    pub(crate) fn focus_assistant_handoff(&self, tx: &mut Tx) {
        tx.focus(
            if self.can_type_inbox_question() {
                COMPOSER
            } else {
                "assistant-start"
            },
            tx.focus_visible(),
        );
    }

    pub(crate) fn explain_analysis_selection(
        &mut self,
        source: &ChatSourceReference,
        title: &str,
        finding: Option<(&str, &str)>,
        tx: &mut Tx,
    ) -> bool {
        if let Some((id, selection)) = finding {
            if !self.supports_finding_assistant() {
                return false;
            }
            return self.explain_selected_source(
                source,
                &format!("{title} · {selection}"),
                ExplainOrigin::Analysis,
                Some(id),
                tx,
            );
        }
        self.explain_selected_source(source, title, ExplainOrigin::Analysis, None, tx)
    }

    pub(crate) fn supports_finding_assistant(&self) -> bool {
        self.supports_inbox_threads()
            && self.inbox_qa_supports(fleetworks_contracts::chat::QA_ANALYSIS_FINDINGS_FEATURE)
    }

    #[cfg(test)]
    fn studio_assistant_open(&self) -> bool {
        self.inbox.open
            && self.inbox_qa.source.as_ref().is_some_and(|source| {
                source.origin == SourceOrigin::Explain(ExplainOrigin::Analysis)
            })
    }

    #[cfg(test)]
    fn studio_assistant_matches(&self, job_id: &str, finding_id: &str) -> bool {
        self.studio_assistant_open()
            && self.inbox_qa.selected_thread().is_some_and(|scope| {
                scope.source().is_some_and(|source| source.id == job_id)
                    && scope.analysis_finding_id() == Some(finding_id)
            })
    }

    fn explain_selected_source(
        &mut self,
        source: &ChatSourceReference,
        name: &str,
        origin: ExplainOrigin,
        finding_id: Option<&str>,
        tx: &mut Tx,
    ) -> bool {
        if !self.can_start_inbox_explanation()
            || !self.can_ask_about_inbox_source(source)
            || self.inbox_qa.queued_explanation.as_ref() == Some(source)
        {
            return false;
        }
        let qa = &self.inbox_qa;
        if !self.guided_inbox()
            && self.inbox.open
            && !self.inbox_threads_open()
            && qa.selected_thread().and_then(QaThreadScope::source) == Some(source)
            && (qa.displayed_pending().is_some() || qa.displayed_active().is_some())
        {
            return false;
        }
        let opened_here = !self.inbox.open
            && (matches!(origin, ExplainOrigin::Job | ExplainOrigin::Analysis)
                && source.kind == ChatSourceKind::Job
                || origin == ExplainOrigin::Notification && self.venture_notices_visible())
            && !self.has_active_confirmation();
        if opened_here {
            let opener = match origin {
                ExplainOrigin::Analysis => crate::analysis::ASK_PRODUCT,
                ExplainOrigin::Job => crate::activity_triage::JOB_EXPLAIN,
                ExplainOrigin::Notification => "inbox-toggle",
            };
            self.open_inbox_from(opener);
            if self.fixture {
                self.inbox_qa.resume = false;
            }
        }
        if !self.inbox.open {
            return false;
        }
        let selection = SelectedSource {
            reference: source.clone(),
            title: name.trim().to_owned(),
            origin: SourceOrigin::Explain(origin),
        };
        if self.supports_inbox_threads() {
            if !self.open_inbox_source_thread(selection, finding_id, tx) {
                if opened_here {
                    self.inbox.open = false;
                }
                return false;
            }
        } else {
            self.inbox.transcript_collapsed = false;
            self.inbox_qa.draft = TextEdit::new("");
            self.inbox_qa.source = Some(selection);
            self.inbox_qa.status = None;
            self.inbox_qa.reset_transcript_view();
            tx.scroll_to_y(crate::inbox::SCROLL, 0.0);
            tx.focus(COMPOSER, true);
        }
        if self.inbox_uses_inline_assistant() {
            if origin == ExplainOrigin::Analysis {
                self.remember_inbox_opener(crate::analysis::ASK_PRODUCT);
            }
            self.inbox.clear_chat_popout();
            self.select_inbox_tab(inbox::DrawerTab::Assistant, tx);
            if !self.can_type_inbox_question() {
                tx.focus(inbox::CLOSE_TOGGLE, tx.focus_visible());
            }
        }
        if !self.guided_inbox() && !matches!(origin, ExplainOrigin::Analysis) {
            self.inbox_qa.queued_explanation = Some(source.clone());
            self.submit_queued_inbox_explanation(tx);
        }
        true
    }

    fn clear_inbox_qa_source(&mut self, tx: &mut Tx) {
        self.inbox_qa.cancel_queued_explanation();
        if self.supports_inbox_threads() && self.inbox_qa.source.is_some() {
            let draft = std::mem::replace(&mut self.inbox_qa.draft, TextEdit::new(""));
            self.select_general_inbox_thread(tx);
            self.inbox_qa.draft = draft;
            tx.focus(threads::THREAD_TOGGLE, tx.focus_visible());
            return;
        }
        if self.inbox_qa.explanation().is_some() {
            tx.scroll_to_y(
                crate::inbox::SCROLL,
                self.inbox_qa.reply_scroll_offset.get(),
            );
        }
        self.inbox_qa.source = None;
        tx.focus("inbox-qa-pin-source", tx.focus_visible());
    }

    pub(crate) fn open_general_assistant_route(&mut self, tx: &mut Tx) {
        if !self.inbox_available() {
            return;
        }
        self.open_inbox_from("general-assistant-starter");
        self.inbox.transcript_collapsed = false;
        self.inbox.clear_chat_popout();
        self.select_inbox_tab(inbox::DrawerTab::Assistant, tx);
        if self.supports_inbox_threads() {
            self.select_general_inbox_thread(tx);
        } else {
            self.inbox_qa.source = None;
            self.inbox_qa.draft = TextEdit::new("");
        }
        if self.fixture {
            self.inbox_qa.resume = false;
        }
    }

    pub(crate) fn can_send_inbox_qa(&self) -> bool {
        self.inbox_qa_visible()
            && self
                .inbox_qa
                .selected_thread()
                .and_then(QaThreadScope::source)
                .is_none_or(|source| !self.inbox_qa.excluded_source(source))
            && !self.inbox.transcript_collapsed
            && self.permission(Permission::SubmitInteractive)
            && self.inbox_generator_ready()
            && !self.inbox_qa.resume
            && self.inbox_qa.pending.is_none()
            && self.inbox_qa.active().is_none()
            && !self.inbox_qa.mutation_in_flight()
            && !self.inbox_qa.settings_change_pending()
            && (!self.supports_inbox_threads()
                || (!self.inbox_threads_open() && self.inbox_qa.threads.can_submit()))
    }

    fn can_retry_inbox_question(&self, turn: &QaTurn) -> bool {
        let qa = &self.inbox_qa;
        self.inbox.open
            && self.can_send_inbox_qa()
            && qa.recovery.is_none()
            && recoverable_question(turn)
            && qa.recovery_outcome(&turn.request_id).is_none()
            && (turn.thread.is_some()
                || qa
                    .admitted_question
                    .as_ref()
                    .is_some_and(|admitted| admitted.turn_id == turn.turn_id))
    }

    fn retry_inbox_question(&mut self, turn_id: &str, tx: &mut Tx) {
        let Some(turn) = self
            .displayed_inbox_qa_turn()
            .filter(|turn| turn.turn_id == turn_id && self.can_retry_inbox_question(turn))
        else {
            return;
        };
        let Some(request) = self.inbox_question_to_retry(turn) else {
            return;
        };
        self.inbox_qa.recovery = Some(QuestionRecovery {
            request,
            attempts: 0,
            retry_at: Some(tx.clock() + QUESTION_RETRY_DELAY),
        });
        tx.wake_after(Duration::from_secs_f64(QUESTION_RETRY_DELAY));
    }

    fn inbox_question_to_retry(&self, turn: &QaTurn) -> Option<QaTurnRequest> {
        if let Some(admitted) = self
            .inbox_qa
            .admitted_question
            .as_ref()
            .filter(|admitted| admitted.turn_id == turn.turn_id)
        {
            return Some(admitted.request.clone());
        }
        let scope = turn.thread.clone()?;
        let context = self.registration.context.as_ref()?;
        QaTurnRequest::new(
            turn.request_id.clone(),
            MutationContext::new(context),
            turn.question.clone(),
            scope.source().cloned(),
        )
        .and_then(|request| request.with_thread(scope))
        .ok()
    }

    fn retry_target_visible(&self, request_id: &str) -> bool {
        self.inbox.open
            && self.can_send_inbox_qa()
            && self.inbox_qa.explanation().is_none()
            && self
                .displayed_inbox_qa_turn()
                .is_some_and(|turn| turn.request_id == request_id && recoverable_question(turn))
    }

    fn poll_inbox_question_recovery(&mut self, now: f64, tx: &mut Tx) -> bool {
        let qa = &self.inbox_qa;
        let Some(recovery) = &qa.recovery else {
            return false;
        };
        let request_id = &recovery.request.request_id;
        if let Some(retry_at) = recovery.retry_at {
            if !self.retry_target_visible(request_id) {
                self.inbox_qa.recovery = None;
                return true;
            }
            if now < retry_at {
                tx.wake_after(Duration::from_secs_f64(retry_at - now));
                return false;
            }
            return self.dispatch_inbox_question_retry(tx);
        }
        let response = qa
            .latest
            .as_ref()
            .filter(|turn| turn.request_id == *request_id);
        if qa
            .pending
            .as_ref()
            .is_some_and(|pending| pending.request.request_id == *request_id)
            || response.is_some_and(|turn| !turn.state.is_terminal())
        {
            return false;
        }
        if response.is_some_and(recoverable_question) {
            if recovery.attempts == QUESTION_RETRY_LIMIT {
                let request_id = request_id.clone();
                self.inbox_qa
                    .record_recovery(request_id, RecoveryOutcome::Exhausted);
            } else if self.retry_target_visible(request_id) {
                let delay = QUESTION_RETRY_DELAY * f64::from(1 << recovery.attempts);
                if let Some(recovery) = &mut self.inbox_qa.recovery {
                    recovery.retry_at = Some(now + delay);
                }
                tx.wake_after(Duration::from_secs_f64(delay));
                return true;
            }
        }
        self.inbox_qa.recovery = None;
        true
    }

    fn dispatch_inbox_question_retry(&mut self, tx: &mut Tx) -> bool {
        let Some(mut recovery) = self.inbox_qa.recovery.take() else {
            return false;
        };
        let Some(context) = self.registration.context.as_ref() else {
            return true;
        };
        let from_shortcut = recovery
            .request
            .request_id
            .starts_with(SHORTCUT_REQUEST_ID_PREFIX);
        let Ok(request_id) = question_request_id(from_shortcut) else {
            self.inbox_qa.status = Some(QaStatus::Composer("Could not prepare the retry."));
            return true;
        };
        let original = std::mem::replace(&mut recovery.request.request_id, request_id);
        recovery.request.context = MutationContext::new(context);
        recovery.request.inbox_notifications = self.inbox_notification_context(&recovery.request);
        if self.submit_inbox_request(recovery.request.clone(), SubmissionOrigin::Recovery, tx) {
            self.inbox_qa
                .record_recovery(original, RecoveryOutcome::Retried);
            recovery.attempts += 1;
            recovery.retry_at = None;
            self.inbox_qa.recovery = Some(recovery);
        }
        true
    }

    fn next_route_turn(&self) -> Option<&QaTurn> {
        if self.browsed_inbox_qa_turn().is_some()
            || self.inbox_qa.pending.is_some()
            || self.inbox_qa.resume
            || !self.inbox_qa_settings()?.supports_next_routes
        {
            return None;
        }
        self.inbox_qa.latest.as_ref().filter(|turn| {
            self.inbox_qa.matches_thread(turn.thread.as_ref())
                && self
                    .displayed_inbox_qa_turn()
                    .is_some_and(|displayed| displayed.turn_id == turn.turn_id)
                && turn.state == QaTurnState::Answered
                && turn
                    .reply
                    .as_ref()
                    .is_some_and(|reply| !reply.trim().is_empty())
                && turn.next_routes.is_some()
        })
    }

    pub(crate) fn reset_inbox_qa_authority(&mut self) {
        self.inbox_qa = InboxQa {
            request_revision: self.inbox_qa.request_revision.wrapping_add(1),
            ..InboxQa::default()
        };
        self.inbox.clear_chat_popout();
    }

    fn sync_inbox_qa_binding(&mut self) -> bool {
        if self.fixture {
            return false;
        }
        let mut changed = false;
        if self.inbox_qa.binding.as_ref().is_some_and(|binding| {
            !binding.matches_target(self)
                || (self.connected()
                    && self.registration.context.is_some()
                    && (!binding.matches(self) || !self.supports_inbox_qa()))
        }) {
            self.reset_inbox_qa_authority();
            changed = true;
        }
        if self.inbox_qa.binding.is_none() && self.supports_inbox_qa() {
            if let Some(context) = self.registration.context.clone() {
                self.inbox_qa.binding = Some(Binding {
                    kind: self.backend_kind,
                    origin: self.connection.origin.text.clone(),
                    context,
                });
                return true;
            }
        }
        changed
    }

    pub(crate) fn poll_inbox_qa(&mut self, now: f64, tx: &mut Tx) -> bool {
        let mut changed = self.sync_inbox_qa_binding();
        let supports_history = self.supports_inbox_qa_history();
        if !supports_history && !self.inbox_qa.history.turns.is_empty() {
            self.inbox_qa.history = TranscriptHistory::default();
            changed = true;
        }
        changed |= self.poll_inbox_threads(now, tx);
        changed |= self.submit_queued_inbox_explanation(tx);
        changed |= self.poll_inbox_question_recovery(now, tx);
        if self.fixture || !self.supports_inbox_qa() || self.inbox_qa.request.is_some() {
            return changed;
        }
        let generator_ready = self.inbox_generator_ready();
        let qa = &self.inbox_qa;
        let health_visible = self.scoped_logs.window_focused
            && (self.showing_embedded_health_checks()
                || (!self.startup.active()
                    && (self.page == Page::Workstation || self.setup_gateway)));
        let watch_settings = !qa.settings_loaded
            || qa.settings_change_pending()
            || self.inbox.open
            || self.settings_open
            || health_visible
            || qa.pending.is_some()
            || qa.active().is_some();
        if watch_settings && now >= qa.next_settings_at {
            return self.dispatch_inbox_qa(Request::Settings) || changed;
        }
        if watch_settings {
            tx.wake_after(Duration::from_secs_f64(qa.next_settings_at - now));
        }
        if !self.inbox_qa_visible()
            || (!self.inbox.open && qa.active().is_none() && qa.pending.is_none())
        {
            return changed;
        }
        if now < qa.next_turn_at {
            tx.wake_after(Duration::from_secs_f64(qa.next_turn_at - now));
            return changed;
        }
        let request = if qa.resume {
            Some(Request::Latest)
        } else if let Some(pending) = &qa.pending {
            generator_ready.then(|| Request::Submit(Box::new(pending.request.clone())))
        } else if self.inbox.open
            && supports_history
            && !self.supports_inbox_threads()
            && now >= qa.history.next_refresh_at
        {
            Some(Request::History)
        } else {
            if self.inbox.open && supports_history && !self.supports_inbox_threads() {
                tx.wake_after(Duration::from_secs_f64(qa.history.next_refresh_at - now));
            }
            qa.active().map(|turn| {
                Request::Events(QaEventQuery::new(
                    turn.turn_id.clone(),
                    turn.cursor,
                    MAX_EVENT_WAIT_SECS,
                ))
            })
        };
        request.is_some_and(|request| self.dispatch_inbox_qa(request)) || changed
    }

    fn dispatch_inbox_qa(&mut self, request: Request) -> bool {
        let (Some(services), Some(client), Some(context)) =
            (&self.services, &self.client, &self.registration.context)
        else {
            return false;
        };
        if !client.is_local_ipc() {
            return false;
        }
        let Ok(client) = client.with_registered_context(context) else {
            return false;
        };
        self.inbox_qa.request_revision = self.inbox_qa.request_revision.wrapping_add(1);
        let ticket = Ticket {
            epoch: self.connection.epoch,
            origin_revision: self.origin_revision,
            request_revision: self.inbox_qa.request_revision,
        };
        let kind = request.kind();
        let Some(task) = services.inbox_qa(client, request, ticket) else {
            return false;
        };
        self.inbox_qa.request = Some(InFlight { kind, _task: task });
        true
    }

    fn retire_inbox_access(&mut self, tx: Option<&mut Tx>) {
        let qa = &mut self.inbox_qa;
        // Fence any concurrent answer, thread, or settings reply from the rejected registration.
        qa.detach();
        qa.retire();
        qa.settings_refresh_required = true;
        qa.settings_read_error = Some(ClientError::Status(403));
        self.inbox.clear_chat_popout();
        if !self.inbox.open {
            return;
        }
        if let Some(tx) = tx {
            tx.focus(inbox::CLOSE_TOGGLE, tx.focus_visible());
        }
    }

    fn receive_inbox_qa(&mut self, ticket: Ticket, reply: Reply, tx: &mut Tx) {
        if self.connection.epoch != ticket.epoch
            || self.origin_revision != ticket.origin_revision
            || self.inbox_qa.request_revision != ticket.request_revision
            || !self
                .inbox_qa
                .binding
                .as_ref()
                .is_some_and(|binding| binding.matches(self))
        {
            return;
        }
        let now = tx.clock();
        let allow_threads = self.permission(Permission::ReadWorkstationActivity);
        let may_read_history = self.supports_inbox_qa_history() && !self.supports_inbox_threads();
        let global_reload = matches!(&reply, Reply::Latest(_));
        let transcript_visible = self.inbox.open && !self.inbox.transcript_collapsed;
        self.inbox_qa.request = None;
        if self.is_local_backend() && matches!(&reply, Reply::Settings(_) | Reply::Update(_)) {
            self.local_backend.refresh_assistant_settings_diagnostic();
        }
        match reply {
            Reply::Settings(Ok(mut settings)) => {
                let qa = &mut self.inbox_qa;
                settings.supports_threads &= allow_threads;
                if !qa.settings_loaded
                    || qa.settings_read_error.is_some_and(|error| {
                        matches!(qa.status, Some(QaStatus::Settings(message)) if message == status_message(error))
                    })
                {
                    qa.status = None;
                }
                qa.apply_settings(settings, now);
            }
            Reply::Update(Ok(mut settings)) => {
                let qa = &mut self.inbox_qa;
                settings.supports_threads &= allow_threads;
                qa.apply_settings(settings, now);
                qa.status = None;
            }
            Reply::Settings(Err(error)) => {
                let retry_count = self.inbox_qa.retry_count;
                self.inbox_qa.status = Some(QaStatus::Settings(status_message(error)));
                if denied(error) {
                    self.retire_inbox_access(Some(tx));
                    self.inbox_qa.retry_count = retry_count;
                }
                self.inbox_qa.settings_read_error = Some(error);
                self.inbox_qa.next_settings_at = self.inbox_qa.retry_after(now);
            }
            Reply::Update(Err(error)) => {
                let conflict = matches!(error, ClientError::Status(409));
                let refresh_required = conflict || !admission_rejected(error);
                let message = if conflict {
                    "Settings changed. Review the current inference status and try again."
                } else {
                    status_message(error)
                };
                let retry_count = self.inbox_qa.retry_count;
                self.inbox_qa.status = Some(QaStatus::Settings(message));
                if admission_rejected(error) {
                    self.inbox_qa.pending_inference = None;
                }
                self.inbox_qa.settings_refresh_required = refresh_required;
                if denied(error) {
                    self.retire_inbox_access(Some(tx));
                    self.inbox_qa.retry_count = retry_count;
                }
                self.inbox_qa.next_settings_at = if refresh_required {
                    now
                } else {
                    self.inbox_qa.retry_after(now)
                };
            }
            Reply::Submit(Ok(turn)) => {
                let qa = &mut self.inbox_qa;
                let same_thread = qa.matches_thread(turn.thread.as_ref());
                if let Some(origin) = qa.accept_pending(&turn) {
                    qa.adopt(Some(turn));
                    qa.retry_count = 0;
                    if origin == SubmissionOrigin::Composer
                        && same_thread
                        && !qa.threads.list_open
                        && transcript_visible
                        && self.inbox.transcript_at_bottom
                    {
                        tx.focus(COMPOSER, tx.focus_visible());
                    }
                } else {
                    qa.resume = true;
                    qa.next_turn_at = qa.retry_after(now);
                }
            }
            Reply::Submit(Err(error)) if admission_rejected(error) => {
                let origin = self.inbox_qa.reject_submission(error, now);
                if denied(error) {
                    self.retire_inbox_access(Some(tx));
                    self.inbox_qa.status = Some(QaStatus::Composer(status_message(error)));
                    self.inbox_qa.next_settings_at = now;
                } else if origin == Some(SubmissionOrigin::Composer)
                    && !matches!(error, ClientError::Status(503))
                    && !self.inbox_qa.threads.list_open
                    && transcript_visible
                    && self.inbox.transcript_at_bottom
                {
                    tx.focus(COMPOSER, tx.focus_visible());
                }
            }
            Reply::Submit(Err(_)) => {
                let qa = &mut self.inbox_qa;
                if let Some(pending) = qa.pending.as_mut() {
                    pending.confirming = true;
                }
                qa.resume = true;
                qa.next_turn_at = qa.retry_after(now);
            }
            Reply::Latest(Ok(turn)) => {
                let generator_ready = self.inbox_generator_ready();
                let qa = &mut self.inbox_qa;
                if turn.is_none() && qa.active().is_some() && !generator_ready {
                    // A worker restart can briefly leave Latest empty. Reconcile
                    // the accepted turn again without inferring that it ended.
                    qa.resume = true;
                    qa.next_turn_at = qa.retry_after(now);
                    return;
                }
                qa.resume = false;
                qa.retry_count = 0;
                let had_exchange = qa.primary_turn().is_some() || qa.displayed_pending().is_some();
                let same_thread = turn
                    .as_ref()
                    .is_some_and(|turn| qa.matches_thread(turn.thread.as_ref()));
                let accepted_pending = turn.as_ref().and_then(|turn| qa.accept_pending(turn));
                if qa.pending.is_none() {
                    qa.adopt(turn);
                }
                if matches!(qa.status, Some(QaStatus::TurnRead(_))) {
                    qa.status = None;
                }
                if transcript_visible
                    && self.inbox.transcript_at_bottom
                    && same_thread
                    && !qa.threads.list_open
                {
                    if !had_exchange && follows_transcript_reply(self) {
                        tx.scroll_to_bottom_instant(crate::inbox::SCROLL);
                    }
                    if accepted_pending == Some(SubmissionOrigin::Composer) {
                        tx.focus(COMPOSER, tx.focus_visible());
                    }
                }
            }
            Reply::History(Ok(turns)) if may_read_history => {
                self.inbox_qa.replace_history(turns, now);
            }
            Reply::History(Ok(_)) => self.inbox_qa.history = TranscriptHistory::default(),
            Reply::History(Err(error)) if denied(error) => {
                self.retire_inbox_access(Some(tx));
                self.inbox_qa.next_settings_at = now;
            }
            Reply::History(Err(_)) => {
                self.inbox_qa.history = TranscriptHistory {
                    next_refresh_at: now + HISTORY_REFRESH,
                    ..TranscriptHistory::default()
                };
            }
            Reply::Events(Ok(page)) => {
                let qa = &mut self.inbox_qa;
                let same_thread = qa.matches_thread(page.turn.thread.as_ref());
                if qa.adopt_events(page) {
                    // Each page carries the cumulative draft. Apply it once per page so visual
                    // updates are bounded and a lost event or reconnect can recover the turn.
                    if same_thread {
                        qa.status = None;
                    }
                } else {
                    qa.resume = true;
                }
                qa.retry_count = 0;
                qa.next_turn_at = now + MIN_EVENT_INTERVAL;
            }
            Reply::Cancel(Ok(turn)) => {
                let qa = &mut self.inbox_qa;
                let same_thread = qa.matches_thread(turn.thread.as_ref());
                qa.adopt(Some(turn));
                if same_thread {
                    qa.status = None;
                }
                if transcript_visible && same_thread && !qa.threads.list_open {
                    if qa.trace_view.is_some() {
                        tx.focus(TRACE_BACK, true);
                    } else if self.inbox.transcript_at_bottom {
                        tx.focus(COMPOSER, true);
                    }
                }
            }
            Reply::Latest(Err(error)) | Reply::Events(Err(error)) | Reply::Cancel(Err(error)) => {
                if global_reload || self.inbox_qa.displayed_active().is_some() {
                    self.inbox_qa.status = Some(QaStatus::TurnRead(status_message(error)));
                }
                if denied(error) {
                    let retry_count = self.inbox_qa.retry_count;
                    self.retire_inbox_access(Some(tx));
                    self.inbox_qa.retry_count = retry_count;
                    self.inbox_qa.next_turn_at = self.inbox_qa.retry_after(now);
                } else {
                    self.inbox_qa.resume = true;
                    self.inbox_qa.next_turn_at = self.inbox_qa.retry_after(now);
                }
            }
        }
    }

    pub(crate) fn set_inbox_inference(&mut self, enabled: bool) {
        if !self.can_manage_inbox_qa()
            || self.inbox_qa.settings_change_pending()
            || self.inbox_qa.mutation_in_flight()
        {
            return;
        }
        let (Some(context), Some(settings)) =
            (&self.registration.context, self.inbox_qa_settings())
        else {
            return;
        };
        if settings.phase == QaPhase::Stopping || enabled == settings.enabled {
            return;
        }
        let update =
            QaSettingsUpdate::new(MutationContext::new(context), settings.revision, enabled);
        if self.dispatch_inbox_qa(Request::Update(update)) {
            self.inbox_qa.pending_inference = Some(enabled);
            self.inbox_qa.status = None;
        }
    }

    fn send_scoped_starter(&mut self, question: &'static str, tx: &mut Tx) {
        if !self.inbox_contextual_surface()
            || self.inbox_qa.explanation().is_none()
            || !self.can_type_inbox_question()
            || !self.can_send_inbox_qa()
        {
            return;
        }
        let request = self.registration.context.as_ref().and_then(|context| {
            let id = crate::platform::request_id().ok()?;
            self.inbox_question_request(id, context, question).ok()
        });
        if request.is_some_and(|request| {
            self.submit_inbox_request(request, SubmissionOrigin::NextRoute, tx)
        }) {
            tx.focus(COMPOSER, tx.focus_visible());
        }
    }

    fn send_inbox_question(&mut self, tx: &mut Tx) {
        if !self.can_send_inbox_qa()
            || !self.can_type_inbox_question()
            || self.inbox_qa.draft.is_composing()
        {
            return;
        }
        let question = self.inbox_qa.draft.text.trim();
        if question.is_empty() {
            return;
        }
        if question.len() > MAX_INPUT_BYTES {
            self.inbox_qa.status = Some(QaStatus::Composer(
                "Shorten the question to 4 KiB or fewer.",
            ));
            return;
        }
        let Some(context) = self.registration.context.as_ref() else {
            return;
        };
        let Ok(request_id) = crate::platform::request_id() else {
            self.inbox_qa.status = Some(QaStatus::Composer(
                "Could not prepare the question. Try again.",
            ));
            return;
        };
        let Ok(request) = self.inbox_question_request(request_id, context, question) else {
            self.inbox_qa.status = Some(QaStatus::Composer(
                "Check the question and selected source, then try again.",
            ));
            return;
        };
        self.submit_inbox_request(request, SubmissionOrigin::Composer, tx);
    }

    fn next_route_matches_thread(&self, route: &QaNextRoute) -> bool {
        self.inbox_qa
            .selected_thread()
            .and_then(QaThreadScope::source)
            .is_none_or(|source| route.source.as_ref() == Some(source))
    }

    fn empty_general_thread(&self) -> bool {
        self.supports_inbox_threads()
            && !self.inbox_threads_open()
            && self.inbox_qa.selected_thread() == Some(&QaThreadScope::General)
            && self.inbox_qa.source.is_none()
            && !self.inbox_qa.resume
            && self.inbox_qa.active().is_none()
            && self.inbox_qa.pending.is_none()
            && self.displayed_inbox_qa_turn().is_none()
    }

    pub(crate) fn guided_starter_questions(
        &self,
    ) -> impl Iterator<Item = (&'static str, &'static str)> {
        let backend = self.permission(Permission::ReadBackend);
        let activity = self.permission(Permission::ReadWorkstationActivity);
        let readiness = crate::startup_checks::scoped_readiness(self);
        let fresh_checks = readiness
            .into_iter()
            .flat_map(|value| &value.checks)
            .filter(|check| {
                backend && self.readiness_check_applies(check) && self.readiness_check_fresh(check)
            });
        let blocker = fresh_checks.clone().any(|check| {
            matches!(
                check.state,
                ReadinessState::NotReady | ReadinessState::Degraded
            )
        });
        let unresolved = fresh_checks.clone().any(|check| {
            matches!(
                check.state,
                ReadinessState::NotReady | ReadinessState::Degraded | ReadinessState::Running
            )
        });
        let catalog = !unresolved
            && fresh_checks.clone().any(|check| {
                check.id == ReadinessCheckId::ActorCatalog && check.state == ReadinessState::Ready
            });

        let observed_recently = self.host_metrics_observed_at.is_some_and(|observed| {
            // Workstation telemetry is fetched every five seconds while it is open.
            (0.0..=15.0).contains(&(self.clock - observed))
        });
        let readings = self.host_resource_readings();
        let current_metrics = backend
            && observed_recently
            && readings
                .iter()
                .any(|reading| reading.pressure().0 != StatusTone::Neutral);
        let pressure_key = current_metrics
            .then(|| {
                ["cpu", "memory", "disk"]
                    .into_iter()
                    .zip(readings)
                    .filter(|(_, reading)| {
                        matches!(reading.pressure().0, StatusTone::Warn | StatusTone::Err)
                    })
                    .max_by(|(_, left), (_, right)| {
                        left.value
                            .unwrap_or_default()
                            .total_cmp(&right.value.unwrap_or_default())
                    })
                    .map(|(key, _)| key)
            })
            .flatten();
        let scoped_active_work = activity
            && self.registration.context.as_ref().is_some_and(|context| {
                self.scoped_jobs
                    .bound_to(context, self.connection.epoch, self.origin_revision)
            })
            && self.scoped_jobs.status == crate::jobs_query::JobsLoad::Ready
            && self.scoped_jobs.page.as_ref().is_some_and(|page| {
                let max_age_ms = (2_000.0 * crate::app::JOBS_BACKGROUND_DISCOVERY_SECS) as i64;
                DateTime::parse_from_rfc3339(&page.observed_at).is_ok_and(|observed| {
                    (0..=max_age_ms)
                        .contains(&(Utc::now().timestamp_millis() - observed.timestamp_millis()))
                })
            })
            && self
                .scoped_jobs
                .iter_rows()
                .any(|job| crate::backend::job_is_active(&job.state));
        let unread = self
            .inbox_notification_groups()
            .is_some_and(|groups| groups.iter().any(|group| group.unread > 0));

        // Rank evidence about concrete blockers and work ahead of broad summaries.
        [
            blocker.then_some("unresolved-checks"),
            pressure_key,
            scoped_active_work.then_some("jobs"),
            (unresolved && !blocker).then_some("unresolved-checks"),
            unread.then_some("notifications"),
            (current_metrics && pressure_key.is_none()).then_some("resources"),
            catalog.then_some("catalog"),
            (backend && !unresolved).then_some("status"),
            (activity && !scoped_active_work && !backend).then_some("running-jobs"),
        ]
        .into_iter()
        .flatten()
        .filter_map(|key| QaTurnRequest::starter_prompt(key).map(|prompt| (key, prompt)))
        .take(2)
    }

    fn inbox_starter_questions(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        let can_read_backend = self.permission(Permission::ReadBackend);
        let can_read_jobs = self.permission(Permission::ReadWorkstationActivity);
        let unresolved_checks = can_read_backend
            && crate::startup_checks::scoped_readiness(self).is_some_and(|readiness| {
                readiness.checks.iter().any(|check| {
                    check.state != ReadinessState::Ready
                        && self.readiness_check_applies(check)
                        && self.readiness_check_fresh(check)
                })
            });
        let unread_notifications = self
            .inbox_notification_groups()
            .is_some_and(|groups| groups.iter().any(|group| group.unread > 0));
        let active_jobs = can_read_jobs
            && self
                .scoped_jobs
                .iter_rows()
                .any(|job| crate::backend::job_is_active(&job.state));
        let readings = self.host_resource_readings();
        let resource_usage = can_read_backend
            && readings
                .iter()
                .any(|reading| reading.pressure().0 != StatusTone::Neutral);
        let pressure_question = [
            ("cpu", "How much CPU are we using?"),
            ("memory", "How much memory is in use?"),
            ("disk", "How much disk space is being used at the moment?"),
        ]
        .into_iter()
        .zip(readings)
        .filter_map(|(question, reading)| {
            reading
                .value
                .filter(|_| {
                    resource_usage
                        && matches!(reading.pressure().0, StatusTone::Warn | StatusTone::Err)
                })
                .map(|value| (question, value))
        })
        .max_by(|(_, left), (_, right)| left.total_cmp(right))
        .map(|(question, _)| question);
        let (resource_key, resource_prompt) =
            pressure_question.unwrap_or(("resources", "What is our resource usage?"));
        let jobs_only = can_read_jobs && !can_read_backend;
        [
            (
                "notifications",
                NOTIFICATIONS_QUESTION,
                unread_notifications,
            ),
            (
                "unresolved-checks",
                "Which status checks are unresolved?",
                unresolved_checks,
            ),
            ("jobs", "What is the current job activity?", active_jobs),
            (resource_key, resource_prompt, pressure_question.is_some()),
            (
                "status",
                "What is the current workstation status?",
                can_read_backend,
            ),
            (
                "catalog",
                "Does the catalog need seeding?",
                can_read_backend,
            ),
            (
                resource_key,
                resource_prompt,
                resource_usage && pressure_question.is_none(),
            ),
            (
                "status-checks",
                "Show me the workstation status checks.",
                can_read_backend && !unresolved_checks && !resource_usage,
            ),
            (
                "jobs",
                "What is the current job activity?",
                jobs_only && !active_jobs,
            ),
            ("running-jobs", "What jobs are running?", jobs_only),
            (
                "queued-jobs",
                "How many jobs are queued on this workstation?",
                jobs_only,
            ),
        ]
        .into_iter()
        .filter_map(|(key, prompt, relevant)| relevant.then_some((key, prompt)))
        .take(5)
    }

    fn can_activate_next_route(&self, route: &QaNextRoute) -> bool {
        self.can_send_inbox_qa()
            && self.next_route_matches_thread(route)
            && (self.inbox_qa.selected_thread() != Some(&QaThreadScope::General)
                || route.source.is_none())
            && route
                .source
                .as_ref()
                .is_none_or(|source| self.can_ask_about_inbox_source(source))
    }

    fn activate_next_route(&mut self, turn_id: &str, route_id: &str, tx: &mut Tx) {
        if !self.inbox.open {
            return;
        }
        let Some(route) = self
            .next_route_turn()
            .filter(|turn| turn.turn_id == turn_id)
            .and_then(|turn| turn.next_routes.as_ref())
            .and_then(|routes| routes.iter().find(|route| route.id == route_id))
            .filter(|route| self.can_activate_next_route(route))
        else {
            return;
        };
        let Some(context) = self.registration.context.as_ref() else {
            return;
        };
        let Ok(request_id) = crate::platform::request_id() else {
            self.inbox_qa.status = Some(QaStatus::Composer(
                "Could not prepare the question. Try again.",
            ));
            return;
        };
        let request = QaTurnRequest::new(
            request_id,
            MutationContext::new(context),
            route.prompt.clone(),
            route.source.clone(),
        )
        .and_then(|request| request.with_next_route(turn_id.to_owned(), route_id.to_owned()))
        .and_then(|request| self.with_inbox_thread(request));
        let Ok(request) = request else {
            self.inbox_qa.status = Some(QaStatus::Composer(
                "Could not prepare the question. Try again.",
            ));
            return;
        };
        if self.submit_inbox_request(request, SubmissionOrigin::NextRoute, tx)
            && self.can_type_inbox_question()
        {
            tx.focus(COMPOSER, tx.focus_visible());
        }
    }

    // Companions without threads have no General thread to host the starter list.
    // Keep supported questions available between turns without a free-form editor.
    fn legacy_questions(&self) -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
        let general = !self.guided_inbox()
            && !self.supports_inbox_threads()
            && self.inbox_qa.selected_thread().is_none()
            && self.inbox_qa.source.is_none()
            && self.permission(Permission::ReadBackend);
        [
            (
                "memory",
                "Memory usage",
                "What is the current memory usage?",
                general,
            ),
            (
                "notifications",
                "Top notifications",
                "What are my most important notifications?",
                general && self.inbox_qa_supports(QA_INBOX_NOTIFICATIONS_FEATURE),
            ),
        ]
        .into_iter()
        .filter_map(|(id, label, prompt, allowed)| allowed.then_some((id, label, prompt)))
    }

    pub(crate) fn activate_starter_question(&mut self, key: &str, _: &str, tx: &mut Tx) {
        if !self.inbox.open || !self.can_send_inbox_qa() {
            return;
        }
        let guided = self.guided_inbox();
        let approved = if !self.supports_inbox_threads() {
            self.legacy_questions()
                .find(|(candidate, _, _)| *candidate == key)
                .map(|(id, _, prompt)| (id, prompt))
        } else if !self.empty_general_thread() {
            return;
        } else if guided {
            self.guided_starter_questions()
                .find(|(candidate, _)| *candidate == key)
        } else {
            self.inbox_starter_questions()
                .find(|(candidate, _)| *candidate == key)
        };
        let Some((_, prompt)) = approved else {
            self.inbox_qa.status = Some(QaStatus::Composer(
                "This observation changed. Choose a current question.",
            ));
            return;
        };
        let Some(context) = self.registration.context.as_ref() else {
            return;
        };
        let request = crate::platform::request_id().ok().and_then(|id| {
            self.inbox_question_request(id, context, prompt)
                .and_then(|request| {
                    if guided {
                        request.with_starter(key.to_owned())
                    } else {
                        Ok(request)
                    }
                })
                .ok()
        });
        if !request.is_some_and(|request| {
            self.submit_inbox_request(request, SubmissionOrigin::NextRoute, tx)
        }) {
            self.inbox_qa.status = Some(QaStatus::Composer(
                "Could not send the question. Try again.",
            ));
        }
    }

    fn submit_queued_inbox_explanation(&mut self, tx: &mut Tx) -> bool {
        let qa = &self.inbox_qa;
        let Some(reference) = &qa.queued_explanation else {
            return false;
        };
        if qa.displayed_pending().is_some() || qa.displayed_active().is_some() {
            self.inbox_qa.threads.preview = threads::Preview::Closed;
            return self.inbox_qa.cancel_queued_explanation();
        }
        let question = qa
            .source
            .as_ref()
            .filter(|source| &source.reference == reference)
            .and_then(SelectedSource::shortcut_question);
        let Some(question) = question.filter(|_| {
            self.inbox.open
                && !self.inbox.transcript_collapsed
                && !self.inbox_threads_open()
                && self.can_start_inbox_explanation()
                && self.can_ask_about_inbox_source(reference)
                && qa
                    .selected_thread()
                    .is_none_or(|scope| scope.source() == Some(reference))
        }) else {
            return self.inbox_qa.cancel_queued_explanation();
        };
        if !self.can_send_inbox_qa() {
            return false;
        }
        self.inbox_qa.cancel_queued_explanation();
        let request = self.registration.context.as_ref().and_then(|context| {
            let request_id = question_request_id(true).ok()?;
            self.inbox_question_request(request_id, context, question)
                .ok()
        });
        if !request.is_some_and(|request| {
            self.submit_inbox_request(request, SubmissionOrigin::Shortcut, tx)
        }) {
            self.inbox_qa.status = Some(QaStatus::Composer(
                "Could not send the question. Try again.",
            ));
        }
        true
    }

    fn submit_inbox_request(
        &mut self,
        request: QaTurnRequest,
        origin: SubmissionOrigin,
        tx: &mut Tx,
    ) -> bool {
        if request
            .source
            .as_ref()
            .is_some_and(|source| self.inbox_qa.excluded_source(source))
        {
            return false;
        }
        let dispatched = self.dispatch_inbox_qa(Request::Submit(Box::new(request.clone())));
        // Synthetic shortcut replays show the queued question without a companion request.
        let simulated = self.fixture
            && (origin == SubmissionOrigin::Shortcut
                || cfg!(test)
                    && (origin != SubmissionOrigin::Composer
                        || self.inbox_qa.explanation().is_some()
                        || self.supports_inbox_threads()));
        if !dispatched && !simulated {
            return false;
        }
        self.inbox_qa.begin_submission(request, origin);
        tx.scroll_to_y(crate::inbox::SCROLL, 0.0);
        true
    }

    fn inbox_question_request(
        &self,
        request_id: String,
        context: &RegisteredContext,
        question: &str,
    ) -> Result<QaTurnRequest, ChatInputError> {
        let source = self.inbox_qa.source.as_ref();
        let request = QaTurnRequest::new(
            request_id,
            MutationContext::new(context),
            question.to_owned(),
            source.map(|source| source.reference.clone()),
        )?;
        let request = if source.is_some_and(|source| {
            source.reference.kind == ChatSourceKind::Job
                && matches!(
                    source.origin,
                    SourceOrigin::Explain(ExplainOrigin::Notification)
                )
        }) && self.inbox_qa_supports(QA_JOB_NOTIFICATION_LOGS_FEATURE)
        {
            request.with_job_notification()
        } else {
            Ok(request)
        }?;
        let request = self.with_inbox_thread(request)?;
        match self.inbox_notification_context(&request) {
            Some(groups) => request.with_inbox_notifications(groups),
            None => Ok(request),
        }
    }

    fn inbox_qa_supports(&self, name: &str) -> bool {
        self.connection
            .capabilities
            .as_ref()
            .is_some_and(|caps| caps.features.iter().any(|feature| feature == name))
    }

    fn inbox_notification_context(
        &self,
        request: &QaTurnRequest,
    ) -> Option<Vec<QaInboxNotificationGroup>> {
        if request.source.is_some()
            || request.next_route.is_some()
            || !is_inbox_notification_question(&request.question)
        {
            return None;
        }
        self.inbox_notification_groups()
    }

    fn inbox_notification_groups(&self) -> Option<Vec<QaInboxNotificationGroup>> {
        if !self.permission(Permission::ReadBackend)
            || !self.inbox_qa_supports(QA_INBOX_NOTIFICATIONS_FEATURE)
        {
            return None;
        }
        let groups = self
            .inbox
            .assistant_notifications(self.permission(Permission::ReadWorkstationActivity));
        let projected_unread: usize = groups.iter().map(|group| usize::from(group.unread)).sum();
        // A question about the whole Inbox needs evidence for the whole unread count.
        (!self.guided_inbox() || projected_unread == self.inbox.unread()).then_some(groups)
    }

    fn with_inbox_thread(&self, request: QaTurnRequest) -> Result<QaTurnRequest, ChatInputError> {
        match self.inbox_qa.selected_thread() {
            Some(scope) => request.with_thread(scope.clone()),
            None => Ok(request),
        }
    }

    fn stop_inbox_question(&mut self, turn_id: &str) {
        if !self.inbox.open
            || self.inbox_threads_open()
            || !self.inbox_qa_visible()
            || !self.permission(Permission::SubmitInteractive)
            || self.inbox_qa.mutation_in_flight()
        {
            return;
        }
        let displayed = self
            .inbox_qa
            .displayed_active()
            .filter(|turn| turn.turn_id == turn_id);
        let (Some(context), Some(turn)) = (&self.registration.context, displayed) else {
            return;
        };
        let request = QaCancelRequest::new(MutationContext::new(context), turn.turn_id.clone());
        if self.dispatch_inbox_qa(Request::Cancel(request)) {
            self.inbox_qa.status = None;
        }
    }

    fn browse_inbox_qa_history(&mut self, direction: HistoryDirection, tx: &mut Tx) {
        if !self.inbox.open
            || !self.inbox_qa_visible()
            || !self.supports_inbox_qa_history()
            || !self.inbox_qa.browse(direction)
        {
            return;
        }
        if !self.inbox_qa.can_browse(direction) {
            let opposite = match direction {
                HistoryDirection::Previous => HISTORY_NEXT,
                HistoryDirection::Next => HISTORY_PREVIOUS,
            };
            tx.focus(opposite, tx.focus_visible());
        }
        tx.scroll_to_bottom_instant(crate::inbox::SCROLL);
    }
}

impl GatewayEffects {
    fn inbox_qa(&self, client: Client, request: Request, ticket: Ticket) -> Option<RequestTask> {
        let ui = self.ui.get()?.clone();
        let task = self.runtime.spawn(async move {
            let reply = match request {
                Request::Settings => Reply::Settings(client.qa_settings().await),
                Request::Update(request) => {
                    Reply::Update(client.update_qa_settings(&request).await)
                }
                Request::Submit(request) => Reply::Submit(client.submit_qa_turn(&request).await),
                Request::Latest => Reply::Latest(client.latest_qa_turn().await),
                Request::History => Reply::History(client.qa_history().await),
                Request::Events(request) => Reply::Events(client.qa_events(&request).await),
                Request::Cancel(request) => Reply::Cancel(client.cancel_qa_turn(&request).await),
            };
            ui.update(move |state, tx| state.receive_inbox_qa(ticket, reply, tx));
        });
        Some(RequestTask(task.abort_handle()))
    }
}

fn phase_label(state: &State) -> Option<(&'static str, StatusTone)> {
    match state.inbox_qa.pending_inference {
        Some(false) => return Some(("Stopping", StatusTone::Warn)),
        Some(true) => return Some(("Starting", StatusTone::Info)),
        None => {}
    }
    if let Some(label) = startup_label(state) {
        return Some((label, StatusTone::Info));
    }
    if let Some(health) = state.assistant_health() {
        return Some((health.caption(), health.tone()));
    }
    match state.inbox_qa_settings() {
        Some(settings) => Some(model_phase(settings.phase)),
        None if state.supports_inbox_qa() => None,
        None => Some(("Unavailable", StatusTone::Neutral)),
    }
}

fn inference_loading(key: &'static str, label: &'static str, preferences: ViewPreferences) -> El {
    rune::row()
        .key(key)
        .w_full()
        .min_h(22.0)
        .center_y()
        .role("status")
        .label(label)
        .live_region(LiveRegion::Polite)
        .child(material::skeleton_block(
            Some(0.46),
            None,
            12.0,
            4.0,
            StatusTone::Info,
            preferences,
        ))
}

fn startup_label(state: &State) -> Option<&'static str> {
    if let AssistantHealth::Startup(stage) = state.assistant_health()? {
        return Some(startup_captions(stage).1);
    }
    None
}

fn current_startup_stage(settings: QaSettings) -> Option<QaStartupStage> {
    if settings.enabled && !matches!(settings.phase, QaPhase::Ready | QaPhase::Stopping) {
        settings.startup_stage
    } else {
        None
    }
}

fn startup_captions(stage: QaStartupStage) -> (&'static str, &'static str) {
    match stage {
        QaStartupStage::DownloadingPack => ("Downloading files", "Downloading Assistant files"),
        QaStartupStage::VerifyingPack => ("Verifying files", "Verifying Assistant files"),
        QaStartupStage::LoadingModel => ("Loading model", "Loading Assistant model"),
        QaStartupStage::Activating => ("Activating model", "Activating Assistant model"),
        _ => ("Starting", "Starting Assistant"),
    }
}

fn hint(text: &str, kit: &Kit) -> El {
    rune::text(text)
        .font(kit.ty.small)
        .color(theme::hex(theme::TEXT_MUTED))
        .w_full()
        .wrap_anywhere()
}

struct EmbeddedProblem {
    status: &'static str,
    details: &'static str,
}

fn embedded_problem(state: &State) -> Option<EmbeddedProblem> {
    if let AssistantHealth::Failed(reason) = state.assistant_health()? {
        return problem_for_reason(reason);
    }
    None
}

fn problem_for_reason(reason: QaAvailabilityReason) -> Option<EmbeddedProblem> {
    let problem = match reason {
        QaAvailabilityReason::PackMissing => EmbeddedProblem {
            status: "Assistant files are missing",
            details: "Install the Fleetworks package with Assistant support for this device.",
        },
        QaAvailabilityReason::PackInvalid => EmbeddedProblem {
            status: "Assistant files could not be verified",
            details: "Update Fleetworks with the package for this device to restore Assistant.",
        },
        QaAvailabilityReason::SandboxUnsupported => EmbeddedProblem {
            status: "Linux sandbox unavailable for Assistant",
            details: "Assistant requires Landlock ABI 3 or newer. Use a Linux host that exposes it or connect to a workstation with Assistant enabled.",
        },
        QaAvailabilityReason::InsufficientResources => EmbeddedProblem {
            status: "Not enough resources for Assistant",
            details: "Free memory or disk space on this workstation, then turn inference off and back on.",
        },
        QaAvailabilityReason::ModelProvisionFailed => EmbeddedProblem {
            status: "Assistant model provisioning failed",
            details: "Check network access and free disk space, then turn inference off and back on.",
        },
        QaAvailabilityReason::WorkerStartFailed => EmbeddedProblem {
            status: "Embedded inference worker could not start",
            details: "Check the Embedded companion logs for the worker startup error.",
        },
        _ => return None,
    };
    Some(problem)
}

fn problem_toggle(state: &State, kit: &Kit) -> El {
    let expanded = state.inbox_qa.details_open;
    rune_kit::Button::new("Details")
        .variant(rune_kit::ButtonVariant::Ghost)
        .on_press_tx(|state: &mut State, tx| {
            state.inbox_qa.details_open = !state.inbox_qa.details_open;
            tx.keep_on_screen(DETAILS_TOGGLE);
        })
        .build(kit)
        .key(DETAILS_TOGGLE)
        .label("Inference availability details")
        .expanded(expanded)
}

fn problem_status(problem: &EmbeddedProblem, kit: &Kit) -> El {
    hint(problem.status, kit)
        .color(StatusTone::Warn.fg())
        .font(kit.ty.small_medium)
        .role("status")
        .live_region(LiveRegion::Polite)
}

pub(crate) fn assistant_health_row(
    state: &State,
    key: &'static str,
    kit: &Kit,
    preferences: ViewPreferences,
) -> Option<El> {
    let health = state.assistant_health()?;
    let mut row = rune::row()
        .key(key)
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .role("status")
        .label(format!("Assistant: {}", health.caption()))
        .live_region(LiveRegion::Polite)
        .child(ui_components::status_dot(health.tone(), preferences).a11y_hidden())
        .child(
            rune::col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .a11y_hidden()
                .child(
                    rune::text("Assistant")
                        .font(kit.ty.small_medium)
                        .color(kit.c.text_base),
                )
                .children(health.detail().map(|detail| hint(detail, kit))),
        )
        .child(
            ui_components::status_pill(health.caption(), None, health.tone(), kit).a11y_hidden(),
        );
    if let Some(detail) = health.detail() {
        row = row.description(detail);
    }
    Some(row)
}

pub(crate) fn settings_assistant_card(
    state: &State,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let phase = phase_label(state);
    let problem = embedded_problem(state);
    let settings_message = match state.inbox_qa.status {
        Some(QaStatus::Settings(message)) => Some(message),
        _ => None,
    };
    let badge = match (problem.is_some(), phase) {
        (false, Some((label, tone))) => Some(
            crate::ui_components::status_pill(label, None, tone, kit)
                .key(SETTINGS_STATUS)
                .live_region(LiveRegion::Polite),
        ),
        (false, None) if settings_message.is_none() => Some(
            crate::ui_components::skeleton_text_value(
                "Checking Assistant",
                52.0,
                StatusTone::Info,
                preferences,
            )
            .key(SETTINGS_STATUS)
            .live_region(LiveRegion::Polite)
            .w(52.0),
        ),
        _ => None,
    };
    let mut content = rune::col()
        .key(SETTINGS_CARD)
        .w_full()
        .min_w(0.0)
        .gap(12.0)
        // Apply the status and control layout in the same frame.
        .instant_changes()
        .transition(rune::Transition::none())
        .child(crate::ui_components::section_header(
            &icons::BRAIN,
            "Assistant",
            None,
            badge,
            None,
            kit,
        ));
    let can_manage = state.can_manage_inbox_qa();
    let mut actions = rune::row()
        .key("inbox-qa-settings-actions")
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(8.0)
        .children(problem.as_ref().map(|_| problem_toggle(state, kit)));
    if let Some(settings) = state.inbox_qa_settings() {
        if can_manage {
            let checked = state.inbox_qa.pending_inference.unwrap_or(settings.enabled);
            actions = actions.child(
                Switch::new(checked)
                    .label("Assistant")
                    .hide_label()
                    .standard()
                    .disabled(
                        state.inbox_qa.settings_change_pending()
                            || state.inbox_qa.mutation_in_flight()
                            || settings.phase == QaPhase::Stopping,
                    )
                    .on_toggle(move |state: &mut State| state.set_inbox_inference(!checked))
                    .build(kit)
                    .key(SETTINGS_CONTROL)
                    .min_w(44.0)
                    .min_h(32.0)
                    .center(),
            );
        } else if !settings.enabled && problem.is_none() {
            content = content.child(hint(
                "Ask an authorized workstation manager to turn on Assistant.",
                kit,
            ));
        }
    } else if !state.supports_inbox_qa() {
        content = content.child(hint(
            "Backend inference is unavailable for this selection.",
            kit,
        ));
    }
    if let Some(problem) = &problem {
        content = content.child(problem_status(problem, kit).key(SETTINGS_ERROR));
    }
    if let Some(status) = settings_message {
        content = content.child(
            hint(status, kit)
                .key("inbox-qa-settings-feedback")
                .role("status")
                .live_region(LiveRegion::Polite),
        );
        if state.is_local_backend() && can_manage {
            if let Some(diagnostic) = state.local_backend.assistant_settings_diagnostic() {
                content = content.child(
                    hint(
                        &format!("Latest companion settings warning · {diagnostic}"),
                        kit,
                    )
                    .key("inbox-qa-settings-diagnostic"),
                );
            }
        }
    } else if problem.is_none()
        && phase.is_some_and(|(label, _)| label == "Unavailable")
        && state.supports_inbox_qa()
    {
        content = content.child(hint(UNAVAILABLE_NUDGE, kit));
    }
    content = content
        .children((can_manage || problem.is_some()).then_some(actions))
        .children(problem.and_then(|problem| {
            state
                .inbox_qa
                .details_open
                .then(|| hint(problem.details, kit).key(DETAILS))
        }));
    material::responsive_card(content, true, preferences)
}

const OPERATOR_NUDGE: &str = "Ask an authorized workstation manager to enable backend inference.";
const UNAVAILABLE_NUDGE: &str =
    "Embedded inference is unavailable. Check Settings → Workstation → Assistant & Runtime.";

fn model_phase(phase: QaPhase) -> (&'static str, StatusTone) {
    match phase {
        QaPhase::Off => ("Off", StatusTone::Neutral),
        QaPhase::Starting => ("Starting", StatusTone::Info),
        QaPhase::Ready => ("Ready", StatusTone::Ok),
        QaPhase::Stopping => ("Stopping", StatusTone::Warn),
        _ => ("Unavailable", StatusTone::Warn),
    }
}

fn citation_kind(kind: ChatSourceKind) -> &'static str {
    match kind {
        ChatSourceKind::VigilObservation => "Vigil observation",
        ChatSourceKind::Actor => "Actor",
        ChatSourceKind::Job => "Job",
        ChatSourceKind::Cycle => "Cycle",
        ChatSourceKind::Readiness => "Readiness",
        ChatSourceKind::HostMetric => "Host metric",
        ChatSourceKind::JobCount => "Job count",
        _ => "Evidence",
    }
}

fn answer_observations(findings: &[QaFinding], reply: &str, kit: &Kit) -> Option<El> {
    let show_observations = !reply.is_empty()
        && findings
            .iter()
            .any(|finding| !reply.contains(finding.text.as_str()));
    show_observations.then(|| {
        rune::col()
            .w_full()
            .min_w(0.0)
            .pt(6.0)
            .gap(4.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::divider())
            .label("Workstation observations")
            .child(
                rune::text("Workstation observations")
                    .font(kit.ty.text_xsmall_medium)
                    .color(kit.c.text_muted),
            )
            .children(
                findings
                    .iter()
                    .filter(|finding| !reply.contains(finding.text.as_str()))
                    .map(|finding| {
                        rune::text(finding.text.as_str())
                            .font(kit.ty.small.lh(16.0))
                            .color(kit.c.std_text)
                            .wrap_anywhere()
                    }),
            )
    })
}

fn question_recovery_view(
    state: &State,
    turn: Option<&QaTurn>,
    request_id: &str,
    kit: &Kit,
) -> Option<El> {
    let qa = &state.inbox_qa;
    let status = if let Some(recovery) = qa
        .recovery
        .as_ref()
        .filter(|recovery| recovery.request.request_id == request_id)
    {
        let attempt = recovery.attempts + u8::from(recovery.retry_at.is_some());
        Some(format!("Retrying {attempt} of {QUESTION_RETRY_LIMIT}"))
    } else if qa.recovery_outcome(request_id) == Some(RecoveryOutcome::Exhausted) {
        Some("Retry limit reached".to_owned())
    } else {
        None
    };
    let content = if let Some(status) = status {
        rune::text(status)
            .key(QUESTION_RECOVERY_STATUS)
            .font(kit.ty.text_xsmall)
            .color(kit.c.text_muted)
    } else {
        let turn_id = turn
            .filter(|turn| state.can_retry_inbox_question(turn))?
            .turn_id
            .clone();
        rune_kit::Button::new("Retry")
            .variant(rune_kit::ButtonVariant::Ghost)
            .on_press_tx(move |state: &mut State, tx| state.retry_inbox_question(&turn_id, tx))
            .build(kit)
            .key(RETRY_QUESTION)
    };
    Some(content)
}

fn transcript_icon(glyph: &'static Icon) -> IconButton {
    IconButton::new(glyph)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Large)
}

fn sources_button(turn: &QaTurn, kit: &Kit) -> El {
    let turn_id = turn.turn_id.clone();
    rune_kit::Button::new(format!("Sources ({})", turn.findings.len()))
        .variant(rune_kit::ButtonVariant::Ghost)
        .control_size(ControlSize::Large)
        .icon(&icons::SOURCES)
        .label_with(|font, ink| {
            rune::text("Sources")
                .key(SOURCES_CAPTION)
                .font(font)
                .color(ink)
        })
        .help("View sources for this reply")
        .on_press_tx(move |state: &mut State, tx| {
            state.show_inbox_qa_sources(&turn_id, tx);
        })
        .build(kit)
        .key(SOURCES_TOGGLE)
}

fn sources_view(turn: &QaTurn, kit: &Kit, preferences: ViewPreferences) -> El {
    let back = rune_kit::Button::new("Back to reply")
        .variant(rune_kit::ButtonVariant::Ghost)
        .icon(&icons::CHEVRON_LEFT)
        .on_press_tx(|state: &mut State, tx| {
            state.dismiss_inbox_qa_sources(tx);
        })
        .build(kit)
        .key(SOURCES_BACK);
    let header = material::glass(
        rune::row()
            .w_full()
            .min_w(0.0)
            .gap(6.0)
            .center_y()
            .px(6.0)
            .py(4.0)
            .radius(10.0)
            .sticky_top(0.0)
            .child(back)
            .child(rune::spacer())
            .child(
                rune::text("Sources")
                    .role("heading")
                    .font(kit.ty.small_medium)
                    .color(kit.c.std_text)
                    .pr(6.0),
            ),
        GlassSurface::Chrome,
        preferences,
    )
    .backdrop_blur(0.0);
    let mut kinds = Vec::new();
    for finding in &turn.findings {
        if !kinds.contains(&finding.source.kind) {
            kinds.push(finding.source.kind);
        }
    }
    let turn_id = &turn.turn_id;
    let view = rune::col()
        .key(SOURCES_CONTENT)
        .role("region")
        .label("Source citations")
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .child(header)
        .children(kinds.into_iter().map(|kind| {
            let label = citation_kind(kind);
            let findings = rune::col()
                .w_full()
                .min_w(0.0)
                .role("list")
                .label(format!("{label} sources"))
                .gap(6.0)
                .children(
                    turn.findings
                        .iter()
                        .enumerate()
                        .filter(|(_, finding)| finding.source.kind == kind)
                        .enumerate()
                        .map(|(group_index, (index, finding))| {
                            let item = rune::col()
                                .key(format!("chat-citation-{turn_id}-{index}"))
                                .role("listitem")
                                .w_full()
                                .min_w(0.0)
                                .gap(2.0)
                                .child(
                                    rune::row()
                                        .w_full()
                                        .min_w(0.0)
                                        .gap(6.0)
                                        .flex_wrap()
                                        .center_y()
                                        .child(
                                            rune::text(finding.label.as_str())
                                                .font(kit.ty.small_medium)
                                                .color(kit.c.std_text)
                                                .shrink()
                                                .wrap_anywhere(),
                                        )
                                        .child(
                                            rune::text(finding.source.id.as_str())
                                                .font(kit.ty.mono)
                                                .color(kit.c.text_muted)
                                                .shrink()
                                                .wrap_anywhere(),
                                        ),
                                )
                                .child(
                                    rune::text(finding.text.as_str())
                                        .key(format!("inbox-qa-source-finding-{turn_id}-{index}"))
                                        .font(kit.ty.small)
                                        .color(kit.c.std_text)
                                        .wrap_anywhere(),
                                )
                                .child(
                                    rune::text(format!("Observed {}", finding.observed_at))
                                        .font(kit.ty.text_xsmall)
                                        .color(kit.c.text_muted)
                                        .wrap_anywhere(),
                                );
                            if group_index > 0 {
                                item.pt(6.0)
                                    .border_sides([1.0, 0.0, 0.0, 0.0], theme::divider())
                            } else {
                                item
                            }
                        }),
                );
            material::glass_panel(
                rune::col()
                    .key(format!("inbox-qa-sources-group-{label}"))
                    .w_full()
                    .min_w(0.0)
                    .gap(6.0)
                    .padding(8.0)
                    .radius(10.0)
                    .child(
                        rune::text(label)
                            .role("heading")
                            .font(kit.ty.text_xsmall_medium)
                            .color(kit.c.text_muted),
                    )
                    .child(findings),
                preferences,
            )
        }));
    transcript_slide(view, 24.0, preferences)
}

fn transcript_slide(view: El, offset: f32, preferences: ViewPreferences) -> El {
    transcript_entrance(view, rune::Transition::offset(offset, 0.0), preferences)
}

fn transcript_entrance(view: El, transition: rune::Transition, preferences: ViewPreferences) -> El {
    if preferences.reduced_motion {
        return view;
    }
    let mut transition = crate::app::surface_transition(false, transition);
    transition.springs.exit = rune::Spring::NONE;
    view.animated_changes()
        .motion(rune::Spring::NONE)
        .transition(transition)
}

fn thinking_trace_button(turn_id: &str, trace: &QaThinkingTrace, kit: &Kit) -> El {
    let turn_id = turn_id.to_owned();
    let ms = trace.thinking_duration_ms;
    let seconds = Duration::from_millis(ms).as_secs_f64();
    let seconds = if ms < 1_000 {
        format!("{seconds:.3}")
    } else {
        format!("{seconds:.1}")
    };
    let duration = format!("{seconds} s");
    rune_kit::Button::new(format!("View thinking trace, {seconds} seconds"))
        .variant(rune_kit::ButtonVariant::Ghost)
        .icon(&icons::THINKING)
        .label_with(move |font, ink| rune::text(duration).font(font).color(ink))
        .on_press_tx(move |state: &mut State, tx| state.show_inbox_qa_trace(&turn_id, tx))
        .build(kit)
        .key(TRACE_TOGGLE)
}

fn thinking_trace_view(
    trace: &QaThinkingTrace,
    kit: &Kit,
    preferences: ViewPreferences,
    min_height: f32,
) -> El {
    const HEADER_HEIGHT: f32 = 36.0;
    const GAP: f32 = 8.0;
    let back = transcript_icon(&icons::ARROW_LEFT)
        .label("Back to transcript")
        .on_press_tx(|state: &mut State, tx| {
            state.dismiss_inbox_qa_trace(tx);
        })
        .build(kit)
        .key(TRACE_BACK);
    let header = material::glass(
        rune::row()
            .w_full()
            .h(HEADER_HEIGHT)
            .min_h(HEADER_HEIGHT)
            .center_y()
            .gap(8.0)
            .px(6.0)
            .py(4.0)
            .radius(10.0)
            .sticky_top(0.0)
            .child(back)
            .child(
                rune::text("Thinking trace")
                    .role("heading")
                    .font(kit.ty.small_medium)
                    .color(kit.c.std_text)
                    .wrap(),
            ),
        GlassSurface::Chrome,
        preferences,
    )
    .backdrop_blur(0.0);
    let body = rune::col()
        .w_full()
        .min_w(0.0)
        .min_h((min_height - HEADER_HEIGHT - GAP).max(0.0))
        .justify_center()
        .child(material::glass_panel(
            rune::col()
                .w_full()
                .min_w(0.0)
                .padding(12.0)
                .radius(10.0)
                .child(
                    rune::text(trace.text.as_str())
                        .key("inbox-qa-trace-text")
                        .font(kit.ty.body)
                        .color(kit.c.std_text)
                        .wrap_anywhere(),
                ),
            preferences,
        ));
    transcript_slide(
        rune::col()
            .key(TRACE_CONTENT)
            .role("region")
            .label("Thinking trace")
            .w_full()
            .min_w(0.0)
            .min_h(min_height)
            .gap(GAP)
            .child(header)
            .child(body),
        24.0,
        preferences,
    )
}

fn next_route_link(
    turn_id: &str,
    route: &QaNextRoute,
    index: usize,
    enabled: bool,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let turn_id = turn_id.to_owned();
    let route_id = route.id.clone();
    let activate = move |state: &mut State, tx: &mut Tx| {
        state.activate_next_route(&turn_id, &route_id, tx);
    };
    question_link(
        format!("inbox-qa-next-{index}"),
        &route.prompt,
        enabled,
        activate,
        kit,
        preferences,
    )
}

fn question_link(
    key: String,
    prompt: &str,
    enabled: bool,
    activate: impl Fn(&mut State, &mut Tx) + Clone + 'static,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let link = rune::row()
        .key(key)
        .role("link")
        .label(prompt)
        .focusable(true)
        .disabled(!enabled)
        .focus_ring(2.0, 2.0, theme::hex(theme::ACCENT_HIGHLIGHT))
        .hover(theme::hex(theme::SURFACE_ELEVATED))
        .radius(8.0)
        .min_w(0.0)
        .w_full()
        .px(8.0)
        .py(5.0)
        .on_press_tx(activate.clone())
        .on_key(move |state: &mut State, event, tx| {
            if event.key != Key::Enter || event.mods != Default::default() {
                return false;
            }
            if !tx.key_repeat() {
                activate(state, tx);
            }
            true
        })
        .child(
            rune::text(prompt)
                .font(kit.ty.small_medium)
                .color(if enabled {
                    kit.c.text_accent
                } else {
                    kit.c.text_muted
                })
                .grow(1.0)
                .min_w(0.0)
                .wrap_anywhere()
                .a11y_hidden(),
        );
    material::glass_panel(link, preferences)
}

fn starter_questions(
    state: &State,
    kit: &Kit,
    preferences: ViewPreferences,
    min_height: f32,
) -> Option<El> {
    if !state.empty_general_thread() {
        return None;
    }
    let guided = state.guided_inbox();
    let enabled = state.can_send_inbox_qa();
    let briefing = guided.then(|| {
        let unresolved = crate::startup_checks::scoped_readiness(state).map_or(0, |readiness| {
            readiness
                .checks
                .iter()
                .filter(|check| {
                    check.state != ReadinessState::Ready
                        && state.readiness_check_applies(check)
                        && state.readiness_check_fresh(check)
                })
                .count()
        });
        let detail = if unresolved > 0 {
            format!("Unresolved workstation checks: {unresolved}.")
        } else {
            "Review available workstation status and activity.".into()
        };
        material::glass_panel(
            rune::col()
                .key("inbox-qa-general-briefing")
                .padding(10.0)
                .gap(4.0)
                .child(rune::text("Workstation briefing").font(kit.ty.small_medium))
                .child(rune::text(detail).font(kit.ty.small).wrap_anywhere()),
            preferences,
        )
    });
    let suggestions = if guided {
        state.guided_starter_questions().collect::<Vec<_>>()
    } else {
        state.inbox_starter_questions().collect()
    };
    let layout = rune::col().min_h(min_height);
    let layout = if state.inbox_uses_inline_assistant() {
        layout.justify_start()
    } else {
        layout.justify_center()
    };
    Some(
        layout
            .key(STARTER_QUESTIONS)
            .role("group")
            .label("Suggested questions")
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .children(briefing)
            .children(suggestions.into_iter().map(|(key, prompt)| {
                question_link(
                    format!("inbox-qa-starter-{key}"),
                    prompt,
                    enabled,
                    move |state: &mut State, tx| {
                        state.activate_starter_question(key, prompt, tx);
                    },
                    kit,
                    preferences,
                )
            })),
    )
}

fn next_routes(state: &State, kit: &Kit, preferences: ViewPreferences) -> Option<El> {
    let turn = state.next_route_turn()?;
    let routes = turn.next_routes.as_ref()?;
    let routes = routes
        .iter()
        .enumerate()
        .filter(|(_, route)| state.next_route_matches_thread(route));
    routes.clone().next()?;
    Some(
        rune::row()
            .key("inbox-qa-next-routes")
            .role("group")
            .label("Next questions")
            .w_full()
            .min_w(0.0)
            .items_start()
            .gap(6.0)
            .child(
                rune::text("Next")
                    .font(kit.ty.text_xsmall_medium)
                    .color(kit.c.text_muted)
                    .pt(5.0)
                    .a11y_hidden(),
            )
            .child(
                rune::col()
                    .min_w(0.0)
                    .grow(1.0)
                    .gap(4.0)
                    .children(routes.map(|(index, route)| {
                        next_route_link(
                            &turn.turn_id,
                            route,
                            index,
                            state.can_activate_next_route(route),
                            kit,
                            preferences,
                        )
                    })),
            ),
    )
}

fn context_dial(
    label: &'static str,
    usage: Option<QaContextUsage>,
    compact: bool,
    kit: &Kit,
) -> El {
    let row = rune::row().key(CONTEXT_DIAL).gap(5.0).center_y();
    let usage = usage.filter(|usage| {
        usage.window_tokens > 0
            && usage.peak_input_tokens <= usage.window_tokens
            && (usage.model_windows == 0) == (usage.peak_input_tokens == 0)
    });
    let (row, fraction, tone, count, percentage) = if let Some(usage) = usage {
        let used = usage.peak_input_tokens;
        let capacity = usage.window_tokens;
        let fraction = f32::from(used) / f32::from(capacity);
        let percentage = format!("{:.0}%", fraction * 100.0);
        let tone = match fraction {
            _ if usage.model_windows == 0 => StatusTone::Neutral,
            value if value >= 0.95 => StatusTone::Err,
            value if value >= 0.85 => StatusTone::Warn,
            _ => StatusTone::Info,
        };
        let value = if usage.model_windows == 0 {
            format!("{used} of {capacity} tokens, {percentage}, model bypassed")
        } else {
            format!("{used} of {capacity} tokens, {percentage} peak usage")
        };
        // The Linux accessibility bridge announces a meter's name and
        // description even on builds that omit its numeric Value interface.
        #[cfg(target_os = "linux")]
        let row = row.description(format!("{used} of {capacity} tokens"));
        (
            row.role("meter")
                .label(label)
                .range_value(f64::from(used), 0.0, f64::from(capacity))
                .a11y_value(value),
            fraction,
            tone,
            format!("{used}/{capacity}"),
            Some(percentage),
        )
    } else {
        (
            row.role("group")
                .label(format!("{label}, usage unavailable")),
            0.0,
            StatusTone::Neutral,
            "—".into(),
            None,
        )
    };
    let ink = tone.fg();
    let mut dial_kit = kit.clone();
    dial_kit.c.icon_muted = ink;
    row.children(percentage.map(|text| {
        rune::text(text)
            .font(kit.ty.text_xsmall_medium)
            .color(ink)
            .a11y_hidden()
    }))
    .child(
        ProgressCircle::new(fraction)
            .size(14.0)
            .build(&dial_kit)
            .a11y_hidden(),
    )
    .children((!compact).then(|| rune::icon(&icons::MODELS, 12.0).color(ink).a11y_hidden()))
    .child(
        rune::text(count)
            .font(kit.ty.text_xsmall)
            .color(kit.c.text_muted)
            .a11y_hidden(),
    )
}

// Keep the message's content and status changes immediate inside its entrance.
fn message_row(message: El, key: &str) -> El {
    rune::col().key(key).w_full().child(
        message
            .instant_changes()
            .transition(rune::Transition::none()),
    )
}

fn qa_message_bubble(
    message: &chat_ui::ChatMessage,
    centered: bool,
    trailing_header: Option<El>,
    sources: Option<El>,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let operator = message.role == chat_ui::Role::Operator;
    let key = chat_ui::message_key(&message.id);
    let draft = (message.state == chat_ui::TurnState::Streaming).then(|| {
        rune::text("Draft · unverified")
            .key(format!("chat-state-{}", message.id))
            .font(kit.ty.text_xsmall)
            .color(StatusTone::Info.fg())
    });
    let header =
        (operator || message.timestamp.is_some() || trailing_header.is_some()).then(|| {
            let header = rune::row()
                .key(format!("{key}-header"))
                .min_w(0.0)
                .gap(6.0)
                .flex_wrap()
                .center_y()
                .children(operator.then(|| {
                    rune::text("You")
                        .font(kit.ty.small_medium)
                        .color(theme::hex(theme::TEXT_MUTED))
                        .a11y_hidden()
                }))
                .children(message.timestamp.as_deref().map(|time| {
                    rune::text(time)
                        .key(format!("{key}-time"))
                        .font(kit.ty.text_xsmall)
                        .color(theme::hex(theme::TEXT_MUTED))
                }));
            if let Some(trailing) = trailing_header {
                header.w_full().child(rune::spacer()).child(trailing)
            } else {
                header
            }
        });
    let mut body = rune::col().w_full().gap(6.0).children(header);
    if !message.text.is_empty() {
        body = body.child(
            rune::text(message.text.as_str())
                .font(kit.ty.small.lh(16.0))
                .color(theme::hex(theme::TEXT_PRIMARY))
                .wrap_anywhere(),
        );
    }
    let label = if operator {
        "You message"
    } else {
        "Assistant message"
    };
    let base = rune::col()
        .key(key)
        .label(label)
        .shrink()
        .max_w(assistant::DOCK_WIDTH * 0.86)
        .px(10.0)
        .py(6.0)
        .radius(12.0)
        .child(body.children(draft).children(sources));
    let surface = if operator {
        let (fill, border) = if preferences.matte() {
            (
                theme::hex(theme::SELECTION_SURFACE),
                theme::hex(theme::ACCENT_DEEP),
            )
        } else {
            (
                theme::hex(theme::SELECTION_SURFACE).alpha(0.86),
                theme::hex(theme::ACCENT).alpha(0.38),
            )
        };
        base.fill(fill).border(1.0, border)
    } else {
        material::glass_panel(base, preferences)
    };
    let row = rune::row().w_full();
    if centered {
        row.justify_center().child(surface)
    } else if operator {
        row.child(rune::spacer()).child(surface)
    } else {
        row.child(surface).child(rune::spacer())
    }
}

fn history_arrow_slot(
    qa: &InboxQa,
    direction: HistoryDirection,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    if !qa.can_browse(direction) {
        return rune::row()
            .size(HISTORY_ARROW_SIZE, HISTORY_ARROW_SIZE)
            .a11y_hidden();
    }
    let (icon, label) = match direction {
        HistoryDirection::Previous => (&icons::CHEVRON_LEFT, "Previous exchange"),
        HistoryDirection::Next => (&icons::CHEVRON_RIGHT, "Next exchange"),
    };
    let control = IconButton::new(icon)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Large)
        .label(label)
        .on_press_tx(move |state: &mut State, tx| state.browse_inbox_qa_history(direction, tx))
        .build(kit)
        .size(HISTORY_ARROW_SIZE, HISTORY_ARROW_SIZE)
        .key(direction.key());
    material::glass_control(control, preferences)
}

fn local_message_time(seconds: Option<i64>) -> Option<String> {
    let timestamp = DateTime::from_timestamp(seconds?, 0)?;
    Some(
        timestamp
            .with_timezone(&Local)
            .format("%-I:%M %p")
            .to_string(),
    )
}

fn elapsed_label(milliseconds: u64) -> String {
    let duration = Duration::from_millis(milliseconds);
    let seconds = duration.as_secs();
    if seconds >= 60 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else if seconds >= 1 {
        format!("{:.1} s", duration.as_secs_f64())
    } else {
        format!("{milliseconds} ms")
    }
}

fn response_time(milliseconds: u64, kit: &Kit) -> El {
    let value = elapsed_label(milliseconds);
    rune::row()
        .key(RESPONSE_TIME)
        .role("group")
        .label(format!("Response time {value}"))
        .center_y()
        .gap(4.0)
        .child(
            rune::icon(&icons::STOPWATCH, 12.0)
                .color(kit.c.text_muted)
                .a11y_hidden(),
        )
        .child(
            rune::text(value)
                .font(kit.ty.text_xsmall)
                .color(kit.c.text_muted)
                .a11y_hidden(),
        )
}

fn explanation_preview(
    source: &SelectedSource,
    origin: ExplainOrigin,
    can_remove: bool,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let (glyph, glyph_key) = match origin {
        ExplainOrigin::Job => (&icons::JOBS, "inbox-qa-explain-job-icon"),
        ExplainOrigin::Analysis => (&icons::JOBS, "inbox-qa-explain-analysis-icon"),
        ExplainOrigin::Notification => (&icons::INBOX, "inbox-qa-explain-inbox-icon"),
    };
    let kind = if origin == ExplainOrigin::Analysis {
        "Product"
    } else {
        citation_kind(source.reference.kind)
    };
    let (title, label) = if source.title.is_empty() {
        (kind, kind.to_owned())
    } else {
        (source.title.as_str(), format!("{kind} · {}", source.title))
    };
    let avatar = material::glass_control(
        rune::row()
            .key("inbox-qa-explain-avatar")
            .size(46.0, 46.0)
            .center()
            .radius(23.0)
            .a11y_hidden()
            .child(
                rune::icon(glyph, 20.0)
                    .key(glyph_key)
                    .color(StatusTone::Accent.fg()),
            ),
        preferences,
    );
    let name = rune::row()
        .role("group")
        .label(format!("Attached evidence: {label}"))
        .shrink()
        .min_w(0.0)
        .gap(6.0)
        .center_y()
        .child(
            rune::icon(&icons::PAPERCLIP, 14.0)
                .color(kit.c.icon_muted)
                .a11y_hidden(),
        )
        .child(
            rune::text(title)
                .font(kit.ty.ui_medium)
                .color(kit.c.std_text)
                .shrink()
                .min_w(0.0)
                .truncate()
                .a11y_hidden(),
        );
    rune::col()
        .key(EXPLAIN_PREVIEW)
        .w_full()
        .center()
        .gap(6.0)
        .transition(rune::Transition::none())
        .child(avatar)
        .child(
            rune::row()
                .key(EXPLAIN_SOURCE_ROW)
                .max_w(264.0)
                .min_w(0.0)
                .gap(6.0)
                .center_y()
                .child(name)
                .children(
                    can_remove
                        .then(|| remove_source_button(source.reference.kind, &label, false, kit)),
                ),
        )
}

pub(crate) fn exchange(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    preferences: ViewPreferences,
    padding: f32,
) -> Option<El> {
    if !state.inbox_qa_visible() {
        return None;
    }
    if state.inbox_threads_open() {
        return Some(threads::library(state, kit, preferences));
    }
    let min_height = cx
        .layout_with(inbox::SCROLL, move |rect| {
            (rect[3] - 2.0 * padding).max(0.0)
        })
        .unwrap_or(0.0);
    if state.inbox_qa.threads.returning {
        let content_preferences = ViewPreferences {
            reduced_motion: true,
            ..preferences
        };
        return conversation(state, cx, kit, content_preferences, min_height)
            .map(|view| transcript_entrance(view, rune::Transition::opacity(), preferences));
    }
    conversation(state, cx, kit, preferences, min_height)
}

fn conversation(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    preferences: ViewPreferences,
    min_height: f32,
) -> Option<El> {
    let qa = &state.inbox_qa;
    if let Some((source, origin)) = qa.explanation() {
        let status = execution::view(state, None, None, "", kit, preferences);
        if state.inbox_uses_inline_assistant() {
            return Some(match status {
                Some(issue) => issue,
                None => presentation::first_question(state, source, kit, preferences),
            });
        }
        let preview = explanation_preview(source, origin, !state.guided_inbox(), kit, preferences);
        return Some(
            rune::col()
                .w_full()
                .min_h(min_height)
                .center()
                .gap(10.0)
                .child(preview)
                .children(status),
        );
    }
    let browsing = state.browsed_inbox_qa_turn().is_some();
    let pending = qa.displayed_pending().filter(|_| !browsing);
    let displayed_turn = state.displayed_inbox_qa_turn();
    if let Some(trace) = state
        .displayed_thinking_trace()
        .filter(|_| state.displayed_trace_open())
    {
        return Some(
            rune::col()
                .key("inbox-qa-exchange")
                .w_full()
                .min_w(0.0)
                .child(thinking_trace_view(trace, kit, preferences, min_height)),
        );
    }
    if let Some(turn) =
        displayed_turn.filter(|turn| state.displayed_sources_open() && !turn.findings.is_empty())
    {
        return Some(
            rune::col()
                .key("inbox-qa-exchange")
                .w_full()
                .min_w(0.0)
                .child(sources_view(turn, kit, preferences)),
        );
    }
    let reply = displayed_turn.and_then(|turn| transcript_reply(turn).map(|reply| (turn, reply)));
    let final_reply = reply.is_some_and(|(turn, _)| turn.state == QaTurnState::Answered);
    let (question, request_id, accepted_at) = if let Some(pending) = pending {
        (
            pending.request.question.as_str(),
            pending.request.request_id.as_str(),
            Some(pending.sent_at),
        )
    } else if let Some(turn) = displayed_turn {
        (
            turn.question.as_str(),
            turn.request_id.as_str(),
            turn.accepted_at,
        )
    } else {
        let status = execution::view(state, None, None, "", kit, preferences);
        return status.map_or_else(
            || starter_questions(state, kit, preferences, min_height),
            |status| {
                let layout = rune::col().w_full().min_h(min_height);
                let layout = if state.inbox_uses_inline_assistant() {
                    layout.items_center()
                } else {
                    layout.center()
                };
                Some(
                    layout.gap(12.0).child(status).children(
                        (state.guided_inbox() && matches!(qa.status, Some(QaStatus::Composer(_))))
                            .then(|| starter_questions(state, kit, preferences, 0.0))
                            .flatten(),
                    ),
                )
            },
        );
    };
    let status = execution::view(
        state,
        pending,
        displayed_turn.filter(|_| !final_reply),
        request_id,
        kit,
        preferences,
    );
    let show_question = !question.trim().is_empty()
        && (!final_reply || !request_id.starts_with(SHORTCUT_REQUEST_ID_PREFIX));
    let question_row = show_question.then(|| {
        let question = chat_ui::ChatMessage {
            id: "inbox-qa-question".into(),
            role: chat_ui::Role::Operator,
            timestamp: local_message_time(accepted_at),
            state: chat_ui::TurnState::Final,
            text: question.to_owned(),
            citations: Vec::new(),
        };
        crate::inbox::enter_from_below(
            message_row(
                qa_message_bubble(&question, false, None, None, kit, preferences),
                QUESTION_ROW,
            ),
            preferences,
        )
    });
    let guide = reply.and_then(|(turn, _)| guide::view(qa, turn, kit));
    let answer = reply.map(|(turn, text)| {
        let answer = chat_ui::ChatMessage {
            id: "inbox-qa-answer".into(),
            role: chat_ui::Role::Assistant,
            timestamp: local_message_time(turn.completed_at),
            state: if final_reply {
                chat_ui::TurnState::Final
            } else {
                chat_ui::TurnState::Streaming
            },
            text: text.to_owned(),
            citations: Vec::new(),
        };
        let timing = turn
            .response_time_ms
            .filter(|_| final_reply)
            .map(|milliseconds| response_time(milliseconds, kit));
        let observations = final_reply
            .then(|| answer_observations(&turn.findings, text, kit))
            .flatten();
        qa_message_bubble(
            &answer,
            !show_question,
            timing,
            observations,
            kit,
            preferences,
        )
        .live_region(if final_reply {
            LiveRegion::Polite
        } else {
            LiveRegion::Off
        })
    });
    let has_status = status.is_some();
    let status = status.map(|status| {
        let height = cx
            .layout_with(execution::EXECUTION, |rect| rect[3])
            .unwrap_or(0.0);
        let (question_height, minimum_gap) = if show_question {
            (
                cx.layout_with(QUESTION_ROW, |rect| rect[3]).unwrap_or(0.0),
                1.0,
            )
        } else {
            (0.0, 0.0)
        };
        // Use the available space after the question to center execution inside
        // the whole viewport. A fixed inter-message gap can push the timeline
        // off center even when the question and centered timeline would fit.
        let top = ((min_height - height) * 0.5 - question_height).max(minimum_gap);
        rune::row()
            .w_full()
            .min_w(0.0)
            .pt(top)
            .justify_center()
            .child(status.shrink())
    });
    let bubbles = rune::col()
        .w_full()
        .gap(if has_status { 0.0 } else { 8.0 })
        .instant_changes()
        .transition(rune::Transition::none())
        .children(question_row)
        .child(
            rune::col()
                .key(ANSWER_ROW)
                .w_full()
                .min_w(0.0)
                .gap(8.0)
                .children(status)
                .children(answer)
                .children(guide),
        )
        .children(next_routes(state, kit, preferences));
    // Admission and streaming keep the same request key as the queued draft.
    let turn = rune::col()
        .key(format!("inbox-qa-turn-{request_id}"))
        .w_full()
        .min_w(0.0)
        .transition(rune::Transition::none())
        .child(bubbles);
    let turn = if qa.trace_returning {
        transcript_slide(turn, -24.0, preferences)
    } else {
        turn
    };
    let exchange = rune::col()
        .key("inbox-qa-exchange")
        .w_full()
        .min_w(0.0)
        .min_h(min_height);
    Some(if has_status || state.inbox_uses_inline_assistant() {
        exchange.child(turn)
    } else {
        exchange.justify_center().child(turn)
    })
}

pub(crate) fn transcript_scroll(state: &State, chat: Option<El>, padding: f32) -> El {
    let disclosure_offset = Rc::clone(&state.inbox_qa.disclosure_scroll_offset);
    if state.inbox_threads_open() {
        return rune::col()
            .key(threads::THREADS_SCROLL)
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(rune::ScrollSpec {
                stick_bottom: false,
            })
            .on_scroll_offset(move |position| disclosure_offset.set(position.offset[1]))
            .children(chat.map(|content| content.padding(padding)));
    }
    let separate_view = state.displayed_trace_open()
        || state.displayed_sources_open()
        || state.inbox_qa.explanation().is_some();
    let scroll = rune::col()
        .key(crate::inbox::SCROLL)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: !separate_view && follows_transcript_reply(state),
        })
        .scroll_anchor()
        .child(rune::col().w_full().padding(padding).children(chat));
    if separate_view {
        return scroll.on_scroll_offset(move |position| disclosure_offset.set(position.offset[1]));
    }
    let scroll = scroll.on_at_bottom(|state: &mut State, at_bottom| {
        state.inbox.transcript_at_bottom = at_bottom;
    });
    let offset = Rc::clone(&state.inbox_qa.reply_scroll_offset);
    scroll.on_scroll_offset(move |position| offset.set(position.offset[1]))
}

fn transcript_reply(turn: &QaTurn) -> Option<&str> {
    let text = match turn.state {
        QaTurnState::Answered => turn.reply.as_deref(),
        QaTurnState::Running => turn.provisional_reply.as_deref(),
        _ => None,
    }?;
    (!text.trim().is_empty()).then_some(text)
}

fn follows_transcript_reply(state: &State) -> bool {
    state
        .displayed_inbox_qa_turn()
        .and_then(transcript_reply)
        .is_some()
}

pub(crate) fn transcript_header(state: &State, kit: &Kit) -> El {
    let collapsed = state.inbox.transcript_collapsed;
    let threaded = state.supports_inbox_threads();
    let list_open = !collapsed && state.inbox_threads_open();
    let thread = &state.inbox_qa.threads;
    let current_title = if list_open {
        "Chat threads".to_owned()
    } else if !threaded {
        "Assistant".to_owned()
    } else if let Some(source) = thread.scope.source() {
        format!("{}: {}", thread.title, source.id)
    } else {
        thread.title.clone()
    };
    let used_previous = state
        .displayed_inbox_qa_turn()
        .filter(|turn| {
            !collapsed
                && !list_open
                && state.inbox_qa.explanation().is_none()
                && turn.state.is_terminal()
                && turn.used_previous_exchange
        })
        .map(|_| {
            rune::text("Used previous exchange")
                .key(PREVIOUS_EXCHANGE_USED)
                .font(kit.ty.text_xsmall)
                .color(kit.c.text_muted)
                .shrink()
                .truncate()
        });
    let (key, glyph, label) = if collapsed {
        (
            TRANSCRIPT_COLLAPSED,
            kit.glyph.chevron_up,
            "Expand transcript",
        )
    } else {
        (
            TRANSCRIPT_HEADER,
            kit.glyph.chevron_down,
            "Collapse transcript",
        )
    };
    let header = rune::row()
        .key(key)
        .w_full()
        .min_h(36.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .children((threaded && !collapsed).then(|| threads::toggle_button(state, kit)))
        .children((threaded && collapsed).then(|| threads::collapsed_button(state, kit)))
        .children((!threaded || !collapsed).then(|| {
            rune::col()
                .grow(1.0)
                .min_w(0.0)
                .items_start()
                .child(
                    rune::text(current_title.clone())
                        .key(threads::THREAD_TITLE)
                        .role("heading")
                        .label(current_title)
                        .font(kit.ty.small_medium)
                        .color(kit.c.std_text)
                        .w_full()
                        .min_w(0.0)
                        .truncate(),
                )
                .children(used_previous)
        }))
        .children((threaded && collapsed).then(rune::spacer))
        .child(
            IconButton::new(glyph)
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .expanded(!collapsed)
                .label(label)
                .on_press_tx(State::toggle_inbox_transcript)
                .build(kit)
                .key(TRANSCRIPT_TOGGLE),
        );
    if collapsed {
        header
            .role("region")
            .label("Collapsed Assistant transcript")
    } else {
        header.border_sides([0.0, 0.0, 1.0, 0.0], theme::divider())
    }
}

pub(crate) fn transcript_footer(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    preferences: ViewPreferences,
) -> Option<El> {
    if state.inbox_threads_open() || state.inbox_qa.explanation().is_some() {
        return None;
    }
    let displayed_turn = state.displayed_inbox_qa_turn();
    let has_exchange = displayed_turn.is_some() || state.inbox_qa.displayed_pending().is_some();
    let attachment = source_control(state, kit, preferences);
    if !has_exchange && attachment.is_none() {
        return None;
    }
    let transcript_actions = !state.displayed_sources_open() && !state.displayed_trace_open();
    let qa = &state.inbox_qa;
    let history = (transcript_actions
        && has_exchange
        && state.supports_inbox_qa_history()
        && qa.earlier_turns().next().is_some())
    .then(|| {
        rune::row()
            .key(HISTORY_NAVIGATION)
            .role("group")
            .label("Browse transcript exchanges")
            .w_full()
            .px(12.0)
            .py(2.0)
            .center_y()
            .justify_between()
            .child(history_arrow_slot(
                qa,
                HistoryDirection::Previous,
                kit,
                preferences,
            ))
            .child(history_arrow_slot(
                qa,
                HistoryDirection::Next,
                kit,
                preferences,
            ))
    });
    let sources = displayed_turn
        .filter(|turn| transcript_actions && !turn.findings.is_empty())
        .map(|turn| sources_button(turn, kit));
    let trace = displayed_turn
        .filter(|_| transcript_actions)
        .zip(state.displayed_thinking_trace())
        .map(|(turn, trace)| thinking_trace_button(&turn.turn_id, trace, kit));
    let width = cx
        .layout_with(inbox::SCROLL, |rect| rect[2])
        .unwrap_or_else(|| state.inbox_dock_width().unwrap_or(inbox::DRAWER_WIDTH));
    let compact_meter = width <= inbox::DRAWER_WIDTH;
    let stacked = trace.is_some() && width < MIN_INLINE_TRACE_WIDTH;
    let (inline_trace, stacked_trace) = if stacked {
        (None, trace)
    } else {
        (trace, None)
    };
    let metrics = has_exchange.then(|| {
        let (label, usage) = if state.displayed_trace_open() {
            let usage = state.displayed_thinking_trace().and_then(|trace| {
                let window = trace.input_window_tokens?;
                Some(QaContextUsage::new(window, trace.input_tokens, 1))
            });
            ("Thinking context window", usage)
        } else {
            (
                "Model context window",
                displayed_turn.and_then(|turn| turn.context),
            )
        };
        let slot = rune::row()
            .key(TRANSCRIPT_METRICS)
            .center_y()
            .justify_end()
            .child(context_dial(label, usage, compact_meter, kit));
        if inline_trace.is_some() {
            slot.grow(1.0).min_w(0.0)
        } else {
            slot
        }
    });
    let actions = rune::row()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .center_y()
        .children(sources)
        .children(attachment);
    let actions = if inline_trace.is_some() {
        actions.flex_wrap()
    } else {
        actions
    };
    Some(
        rune::col().w_full().children(history).child(
            rune::col()
                .key(TRANSCRIPT_FOOTER)
                .w_full()
                .px(12.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], theme::divider())
                .child(
                    rune::row()
                        .w_full()
                        .min_h(36.0)
                        .gap(6.0)
                        .center_y()
                        // Equal side slots center Thinking when it fits beside Sources.
                        .child(actions)
                        .children(inline_trace)
                        .children(metrics),
                )
                .children(
                    stacked_trace.map(|trace| rune::row().w_full().justify_center().child(trace)),
                ),
        ),
    )
}

pub(crate) fn footer(state: &State, kit: &Kit, preferences: ViewPreferences) -> Option<El> {
    (state.is_local_backend() && !state.inbox_threads_open()).then(|| {
        let footer = footer_content(state, kit, preferences);
        if state.inbox_qa.threads.returning {
            transcript_entrance(footer, rune::Transition::opacity(), preferences)
        } else {
            footer
        }
    })
}

fn footer_content(state: &State, kit: &Kit, preferences: ViewPreferences) -> El {
    let qa = &state.inbox_qa;
    let progress = (qa.pending_inference == Some(true))
        .then_some("Starting backend inference")
        .or_else(|| startup_label(state));
    if !state.inbox_qa_visible() {
        if let Some(label) = progress {
            return footer_layer(composer_startup_status(label, kit), preferences);
        }
        return nudge(state, kit, preferences);
    }
    let ready = state.inbox_generator_ready();
    let mut content = rune::col().w_full().gap(7.0);
    if !state.permission(Permission::SubmitInteractive) {
        return footer_layer(
            content
                .child(hint(
                    "This registration can view answers. Sending a question requires interactive access.",
                    kit,
                )),
            preferences,
        );
    }
    let editing_disabled = !ready || qa.composer_submission_pending();
    let inline = state.inbox_uses_inline_assistant();
    let product = qa
        .source
        .as_ref()
        .is_some_and(|source| presentation::is_product(state, source));
    let input = state.can_type_inbox_question().then(|| {
        rune_kit::TextArea::new(&qa.draft)
            .label("Question for the Inbox assistant")
            .placeholder(if ready && product {
                "Ask about this product"
            } else if ready && inline && state.inbox_contextual_surface() {
                "Ask a follow-up…"
            } else if ready || qa.displayed_active().is_some() {
                "Ask a question"
            } else {
                "Assistant unavailable"
            })
            .auto_grow(if inline { 1 } else { 2 }, if inline { 4 } else { 6 })
            .wrap_anywhere()
            .disabled(editing_disabled)
            .on_edit(|state: &mut State| &mut state.inbox_qa.draft)
            .on_key(|state: &mut State, event: &KeyEvent, tx| {
                if state.dismiss_docked_inbox_on_escape(event, tx) {
                    return true;
                }
                if event.key != Key::Enter {
                    return false;
                }
                if assistant::enter_action(event.mods.shift, state.inbox_qa.draft.is_composing())
                    != assistant::EnterAction::Send
                {
                    return false;
                }
                if !tx.key_repeat() {
                    state.send_inbox_question(tx);
                }
                true
            })
            .build(kit)
            .key(COMPOSER)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
    });
    let command = if let Some(turn) = qa.displayed_active() {
        let turn_id = turn.turn_id.clone();
        Some(
            ActionButton::new("Stop reply")
                .key("inbox-qa-stop")
                .finish(MetalFinish::Gunmetal)
                .disabled(qa.mutation_in_flight())
                .on_press(move |state: &mut State| state.stop_inbox_question(&turn_id))
                .build(kit, preferences, None),
        )
    } else {
        (ready && state.can_type_inbox_question()).then(|| {
            let send = if inline {
                ActionButton::icon_only("Send", &icons::CHEVRON_RIGHT)
            } else {
                ActionButton::new("Send")
            };
            send.key("inbox-qa-send")
                .finish(MetalFinish::Fractured)
                .disabled(!state.can_send_inbox_qa() || qa.draft.text.trim().is_empty())
                .on_press_tx(State::send_inbox_question)
                .build(kit, preferences, None)
        })
    };
    let attached_job = !product
        && inline
        && input.is_some()
        && qa
            .source
            .as_ref()
            .is_some_and(|source| source.reference.kind == ChatSourceKind::Job);
    let message_row = rune::row()
        .w_full()
        .gap(7.0)
        .center_y()
        .children(input)
        .children(command);
    if qa.active().is_some() && qa.displayed_active().is_none() {
        content =
            content.child(hint("An answer is running in another thread.", kit).role("status"));
    } else if qa.displayed_active().is_some() && state.browsed_inbox_qa_turn().is_some() {
        content = content.child(hint("A newer exchange is running.", kit).role("status"));
    }
    if !state.can_type_inbox_question() && qa.displayed_active().is_none() {
        if ready && state.legacy_questions().next().is_some() {
            let choices = state.legacy_questions().map(|(id, label, prompt)| {
                ActionButton::new(label)
                    .key(format!("inbox-qa-quick-{id}"))
                    .disabled(!state.can_send_inbox_qa())
                    .on_press_tx(move |state: &mut State, tx| {
                        state.activate_starter_question(id, prompt, tx)
                    })
                    .build(kit, preferences, None)
                    .description(prompt)
            });
            return footer_layer(
                content.child(rune::row().flex_wrap().gap(6.0).children(choices)),
                preferences,
            );
        }
        let guidance = match qa.selected_thread().and_then(QaThreadScope::source) {
            Some(source) if !state.can_ask_about_inbox_source(source) => {
                Some("This source is unavailable.")
            }
            Some(_) => None,
            None if ready => {
                Some("Choose a suggested question. Open a job or product to ask in your own words.")
            }
            None => Some("Assistant unavailable."),
        };
        content = content.children(guidance.map(|text| hint(text, kit)));
    }
    footer_layer(
        content
            .children(attached_job.then(|| hint("Ask about this job", kit)))
            .child(message_row),
        preferences,
    )
}

fn remove_source_button(kind: ChatSourceKind, label: &str, disabled: bool, kit: &Kit) -> El {
    let kind = citation_kind(kind).to_lowercase();
    transcript_icon(kit.glyph.close)
        .label(format!("Remove {kind} source: {label}"))
        .help(format!("Remove attached evidence: {label}"))
        .disabled(disabled)
        .on_press_tx(State::clear_inbox_qa_source)
        .build(kit)
        .key("inbox-qa-clear-source")
}

fn source_control(state: &State, kit: &Kit, preferences: ViewPreferences) -> Option<El> {
    if state.guided_inbox() {
        return None;
    }
    let ready = state.inbox_generator_ready();
    let qa = &state.inbox_qa;
    if !state.permission(Permission::SubmitInteractive)
        || (!ready && qa.displayed_active().is_none())
    {
        return None;
    }
    let disabled = !ready || qa.composer_submission_pending();
    if let Some(source) = &qa.source {
        if state.supports_inbox_threads() {
            return None;
        }
        let label = &source.title;
        return Some(material::glass_control(
            rune::row()
                .key("inbox-qa-attached-source")
                .role("group")
                .label(format!("Attached evidence: {label}"))
                .center_y()
                .max_w(152.0)
                .shrink()
                .min_w(0.0)
                .pl(8.0)
                .pr(2.0)
                .gap(6.0)
                .radius(8.0)
                .child(
                    rune::icon(&icons::PAPERCLIP, 14.0)
                        .color(kit.c.icon_muted)
                        .a11y_hidden(),
                )
                .child(
                    rune::text(label.as_str())
                        .font(kit.ty.small)
                        .color(kit.c.std_text)
                        .shrink()
                        .min_w(0.0)
                        .truncate()
                        .a11y_hidden(),
                )
                .child(remove_source_button(
                    source.reference.kind,
                    label,
                    disabled,
                    kit,
                )),
            preferences,
        ));
    }
    let current = assistant::current_context(state);
    let source = assistant::source_for(&current)?;
    let help = if state.supports_inbox_threads() {
        crate::activity_triage::THREAD_TOOLTIP.to_owned()
    } else {
        format!("Attach evidence: {}", current.label)
    };
    Some(
        transcript_icon(&icons::PAPERCLIP)
            .label(format!("Include {}", current.kind.to_lowercase()))
            .help(help)
            .disabled(disabled)
            .on_press_tx(move |state: &mut State, tx| {
                let selected = SelectedSource {
                    reference: source.clone(),
                    title: current.label.clone(),
                    origin: SourceOrigin::Selection,
                };
                if state.supports_inbox_threads() {
                    state.open_inbox_source_thread(selected, None, tx);
                    return;
                }
                state.inbox_qa.source = Some(selected);
                tx.focus(COMPOSER, tx.focus_visible());
            })
            .build(kit)
            .key("inbox-qa-pin-source"),
    )
}

fn composer_startup_status(label: &str, kit: &Kit) -> El {
    hint(label, kit)
        .align(rune::Align::Center)
        .key("inbox-qa-startup-status")
        .role("status")
        .live_region(LiveRegion::Polite)
}

fn nudge(state: &State, kit: &Kit, preferences: ViewPreferences) -> El {
    let text = if !state.connected() {
        Some("Reconnect the selected backend to check inference.")
    } else if !state.supports_inbox_qa() {
        Some("Backend inference is unavailable for this selection.")
    } else if state.inbox_qa.pending_inference == Some(false)
        || state
            .inbox_qa_settings()
            .is_some_and(|settings| settings.phase == QaPhase::Stopping)
    {
        Some("Stopping")
    } else if state.inbox_qa_settings().is_none() {
        state.inbox_qa.status.map(QaStatus::message)
    } else if state
        .inbox_qa_settings()
        .is_some_and(|settings| settings.enabled)
    {
        Some("This registration does not have access to Inbox answers.")
    } else if state.can_manage_inbox_qa() {
        Some("Turn on Assistant in Settings → Workstation to ask questions.")
    } else {
        Some(OPERATOR_NUDGE)
    };
    let status = text.map_or_else(
        || {
            inference_loading(
                "inbox-qa-inference-loading",
                "Checking backend inference",
                preferences,
            )
        },
        |text| hint(text, kit).role("status"),
    );
    let content = rune::col()
        .w_full()
        .gap(7.0)
        .child(status)
        .children(settings_action(state, kit, preferences));
    footer_layer(content, preferences)
}

fn settings_action(state: &State, kit: &Kit, preferences: ViewPreferences) -> Option<El> {
    (!state.connected() || state.can_manage_inbox_qa()).then(|| {
        ActionButton::new(if state.connected() {
            "Computer settings"
        } else {
            "Workstation setup"
        })
        .key("inbox-qa-settings")
        .finish(MetalFinish::Gunmetal)
        .on_press_tx(|state: &mut State, tx| {
            if state.connected() && !state.can_manage_inbox_qa() {
                return;
            }
            if state.connected() {
                state.open_assistant_settings();
                tx.focus("settings-section-title", true);
            } else {
                let return_focus = state.inbox_focus_return();
                state.close_inbox(tx);
                state.open_workstation_setup_from(Some(return_focus), tx);
            }
            state.inbox_qa.next_settings_at = 0.0;
        })
        .build(kit, preferences, None)
    })
}

fn footer_layer(content: El, preferences: ViewPreferences) -> El {
    material::glass(
        rune::col()
            .key("inbox-qa-footer")
            .w_full()
            .min_w(0.0)
            .padding(10.0)
            .child(content),
        GlassSurface::Composer,
        preferences,
    )
    .backdrop_blur(0.0)
}

pub(crate) fn assistant_tab_panel(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    preferences: ViewPreferences,
    wide: bool,
) -> El {
    let inline = state.inbox_uses_inline_assistant();
    let health = (!inline || !state.inbox_generator_ready())
        .then(|| assistant_health_row(state, "inbox-assistant-health", kit, preferences))
        .flatten();
    let tab = rune::col()
        .key("inbox-assistant-tab")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .children(health.map(|row| row.px(12.0).py(7.0)));
    if !state.inbox_qa_visible() {
        let status_card = material::glass_panel(
            rune::col()
                .w_full()
                .min_w(0.0)
                .padding(14.0)
                .gap(6.0)
                .radius(12.0)
                .child(
                    rune::text("Workstation Assistant")
                        .font(kit.ty.small_medium)
                        .color(theme::hex(theme::TEXT_PRIMARY)),
                )
                .child(
                    rune::text(
                        "Ask about workstation readiness, jobs, and local diagnostics once backend inference is active.",
                    )
                    .font(kit.ty.small)
                    .color(theme::hex(theme::TEXT_MUTED))
                    .wrap(),
                ),
            preferences,
        );
        let bottom = footer(state, kit, preferences);
        let has_bottom = bottom.is_some();
        return tab
            .child(
                rune::col()
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .padding(12.0)
                    .child(status_card),
            )
            .children(has_bottom.then(|| rune::rule(1.0, theme::divider()).w_full().a11y_hidden()))
            .children(bottom);
    }

    if state.inbox_uses_inline_assistant() {
        const PADDING: f32 = 14.0;
        let chat = exchange(state, cx, kit, preferences, PADDING);
        return tab
            .children(
                (!state.inbox_contextual_surface() && state.supports_inbox_threads()).then(|| {
                    rune::row()
                        .w_full()
                        .px(12.0)
                        .center_y()
                        .gap(6.0)
                        .child(threads::toggle_button(state, kit))
                        .child(hint(
                            if state.inbox_threads_open() {
                                "Chat threads"
                            } else {
                                "General"
                            },
                            kit,
                        ))
                }),
            )
            .children(presentation::source_card(state, kit, preferences))
            .child(transcript_scroll(state, chat, PADDING))
            .children(transcript_footer(state, cx, kit, preferences))
            .children(footer(state, kit, preferences));
    }

    if wide {
        let content = if state.supports_inbox_threads() {
            threads::tab_thread_list(state, kit, preferences, true)
        } else {
            let subtitle = if let Some(turn) = state.displayed_inbox_qa_turn() {
                turn.question.clone()
            } else if state.inbox_generator_ready() {
                "Open conversation".to_owned()
            } else {
                "Check Assistant status".to_owned()
            };
            let card = rune::row()
                .key(inbox::WORKSTATION_QA_TRIGGER)
                .role("button")
                .label("Workstation QA")
                .focusable(true)
                .focus_ring(2.0, 2.0, theme::hex(theme::ACCENT_HIGHLIGHT))
                .hover(theme::hex(theme::SURFACE_ELEVATED))
                .w_full()
                .min_w(0.0)
                .min_h(44.0)
                .px(12.0)
                .py(10.0)
                .gap(8.0)
                .center_y()
                .radius(12.0)
                .on_press_tx(|state: &mut State, tx| {
                    state.inbox.transcript_collapsed = false;
                    state.open_inbox_chat_popout(inbox::ChatPopoutOpener::WorkstationQa, tx);
                    state.restore_inbox_transcript_scroll(tx);
                })
                .child(
                    rune::icon(&icons::CHAT_THREADS, 14.0)
                        .color(theme::hex(theme::ACCENT))
                        .a11y_hidden(),
                )
                .child(
                    rune::col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .a11y_hidden()
                        .child(
                            rune::text("Workstation QA")
                                .font(kit.ty.small_medium)
                                .color(theme::hex(theme::TEXT_PRIMARY))
                                .truncate(),
                        )
                        .child(
                            rune::text(subtitle)
                                .font(kit.ty.text_xsmall)
                                .color(theme::hex(theme::TEXT_MUTED))
                                .truncate(),
                        ),
                );
            rune::col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .padding(12.0)
                .child(material::glass_panel(card, preferences))
        };
        return tab.child(content);
    }

    if state.inbox_threads_open() {
        return tab
            .child(transcript_header(state, kit))
            .child(threads::tab_thread_list(state, kit, preferences, false));
    }

    const PADDING: f32 = 12.0;
    let chat = exchange(state, cx, kit, preferences, PADDING);
    let bottom = footer(state, kit, preferences);
    let has_bottom = bottom.is_some();
    tab.child(transcript_header(state, kit))
        .child(transcript_scroll(state, chat, PADDING))
        .children(transcript_footer(state, cx, kit, preferences))
        .children(has_bottom.then(|| rune::rule(1.0, theme::divider()).w_full().a11y_hidden()))
        .children(bottom)
}

pub(crate) fn chat_popout(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let title = if state.supports_inbox_threads() && !state.inbox_qa.threads.title.trim().is_empty()
    {
        state.inbox_qa.threads.title.clone()
    } else {
        "Workstation QA".to_owned()
    };
    let header = rune::row()
        .key("inbox-chat-popout-header")
        .w_full()
        .min_h(36.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::divider())
        .child(
            rune::text(title.clone())
                .role("heading")
                .label(title)
                .font(kit.ty.small_medium)
                .color(theme::hex(theme::TEXT_PRIMARY))
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(
            IconButton::new(kit.glyph.close)
                .variant(IconButtonVariant::Ghost)
                .control_size(ControlSize::Regular)
                .label("Close Assistant chat")
                .on_press_tx(State::close_inbox_chat_popout)
                .build(kit)
                .key(inbox::CHAT_POPOUT_CLOSE),
        );
    const PADDING: f32 = 10.0;
    let chat = exchange(state, cx, kit, preferences, PADDING);
    let bottom = footer(state, kit, preferences);
    let has_bottom = bottom.is_some();
    rune::col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(header)
        .child(transcript_scroll(state, chat, PADDING))
        .children(transcript_footer(state, cx, kit, preferences))
        .children(has_bottom.then(|| rune::rule(1.0, theme::divider()).w_full().a11y_hidden()))
        .children(bottom.map(|footer| footer.corners([0.0, 0.0, 16.0, 16.0])))
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::chat::ChatSourceReference;
    use fleetworks_contracts::chat::QaConversationReply;
    use fleetworks_contracts::chat::QaGeneratorPreference;
    use fleetworks_contracts::chat::QaGeneratorSettings;
    use fleetworks_contracts::chat::QaModelTarget;
    use fleetworks_contracts::chat::QaThread;
    use fleetworks_contracts::chat::QaTurnNotice;
    use rune::Env;
    use rune::Ime;
    use rune::Mods;
    use rune::Runtime;

    use super::*;

    const FINDING: &str = "Actor search is ready.";
    const FIXTURE_CITATION: &str = "chat-citation-fixture-turn-0";

    fn turn(state: QaTurnState, cursor: u64) -> QaTurn {
        let mut turn = QaTurn::queued(
            "fixture-turn".into(),
            "fixture-request".into(),
            "Can actor search receive queries?".into(),
        );
        turn.state = state;
        turn.cursor = cursor;
        if state == QaTurnState::Answered && cursor >= 2 {
            turn.reply = Some(FINDING.into());
        }
        if cursor >= 2 {
            turn.findings.push(QaFinding::new(
                ChatSourceReference::new(ChatSourceKind::Readiness, "actor-search".into()).unwrap(),
                "Actor search".into(),
                FINDING.into(),
                0,
                FINDING.len() as u32,
                "2026-01-01T00:00:00Z".into(),
            ));
        }
        turn
    }

    fn active_drawer(size: (f32, f32)) -> Runtime<State> {
        qa_drawer(size, Some(turn(QaTurnState::Running, 1)))
    }

    fn qa_drawer_state(latest: Option<QaTurn>) -> State {
        let mut state = crate::tests::registered_fixture();
        state.page = crate::app::Page::Workstation;
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        state
            .connection
            .capabilities
            .as_mut()
            .unwrap()
            .permissions
            .push(Permission::SubmitInteractive);
        state.accessibility.fixture_override = Some(crate::accessibility::FixtureAccessibility {
            reduced_motion: true,
            ..Default::default()
        });
        if latest.is_none() {
            state.seed_inbox_qa_overflow_fixture();
        } else {
            state.seed_inbox_qa_drawer_fixture();
        }
        state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 1, 1, true), latest);
        state
    }

    fn qa_drawer(size: (f32, f32), latest: Option<QaTurn>) -> Runtime<State> {
        let mut runtime = Runtime::new(
            qa_drawer_state(latest),
            crate::app::view,
            size,
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        runtime.frame(0.5);
        runtime
    }

    fn attach_ready_fixture_source(runtime: &mut Runtime<State>) {
        runtime.update(|state, _| {
            state.inbox_qa.source = Some(SelectedSource {
                reference: ChatSourceReference::new(
                    ChatSourceKind::Readiness,
                    "actor_search".into(),
                )
                .unwrap(),
                title: "Actor search".into(),
                origin: SourceOrigin::Selection,
            });
        });
    }

    #[test]
    fn running_turn_stages_use_existing_inbox_status_chrome() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            for (stage, label, description) in [
                (
                    QaTurnStage::Working,
                    "Queued",
                    "Waiting for the backend to start.",
                ),
                (
                    QaTurnStage::Thinking,
                    "Thinking",
                    "Preparing a response from workstation evidence.",
                ),
                (
                    QaTurnStage::Writing,
                    "Writing",
                    "Drafting a reply from the provided context.",
                ),
            ] {
                let mut active = turn(QaTurnState::Running, 1);
                active.stage = Some(stage);
                let runtime = qa_drawer(size, Some(active));
                let tree = runtime.accessibility_json();
                let text = tree.to_string();
                assert!(text.contains(&format!("{label}, In progress")));
                assert!(text.contains(description));
                assert!(!text.contains("Queued, Request accepted"));
                assert!(
                    !text.contains("Thinking, Completed") && !text.contains("Writing, Completed")
                );
                assert_eq!(
                    accessibility_nodes_with_key(&tree, "inbox-qa-execution-status"),
                    1
                );
                let (_, question_y) = runtime.find(QUESTION_ROW).expect("submitted question");
                let (_, phase_y) = runtime.find("inbox-qa-phase-queued").expect("first phase");
                assert!(
                    question_y < phase_y,
                    "The question should precede the timeline"
                );
            }
        }
    }

    #[test]
    fn event_page_marks_only_observed_phases_and_retains_the_last_observation() {
        let mut runtime = qa_drawer((1280.0, 800.0), Some(turn(QaTurnState::Queued, 1)));
        runtime.update(|state, _| {
            let mut writing =
                fleetworks_contracts::chat::QaEvent::new(3, QaTurnState::Running, None);
            writing.stage = Some(QaTurnStage::Writing);
            let mut duplicate = writing.clone();
            duplicate.sequence = 2;
            let failed = turn(QaTurnState::Failed, 4);
            let page = QaEventPage::new(failed, vec![writing, duplicate], false);
            assert!(state.inbox_qa.adopt_events(page.clone()));
            assert!(state.inbox_qa.adopt_events(page));
            let phases: Vec<_> = state
                .workstation_assistant_events()
                .map(|event| (event.cursor, event.state, event.stage))
                .collect();
            assert_eq!(
                phases,
                [
                    (1, QaTurnState::Queued, None),
                    (2, QaTurnState::Running, Some(QaTurnStage::Writing)),
                    (4, QaTurnState::Failed, None),
                ]
            );
        });
        runtime.frame(1.0);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Queued, Request accepted"));
        assert!(tree.contains("Thinking, Unobserved"));
        assert!(tree.contains("Writing, Last observed"));
        assert!(tree.contains("Reply interrupted"));
        assert!(!tree.contains("Writing, Completed"));
    }

    #[test]
    fn uncertain_admission_and_worker_loss_retain_the_authoritative_turn() {
        const QUESTION: &str = "Can actor search receive queries?";
        let mut runtime = active_drawer((1280.0, 800.0));
        runtime.update(|state, _| {
            state.fixture = false;
            assert!(state.sync_inbox_qa_binding());
            state.fixture = true;
            state.inbox_qa.adopt(None);
            let context = MutationContext::new(state.registration.context.as_ref().unwrap());
            let request =
                QaTurnRequest::new("fixture-request".into(), context, QUESTION.into(), None)
                    .unwrap();
            state
                .inbox_qa
                .begin_submission(request, SubmissionOrigin::Composer);
        });
        receive_fixture_qa_reply(&mut runtime, Reply::Submit(Err(ClientError::Timeout)));
        let unavailable = QaSettings::new(true, QaPhase::Unavailable, 2, 2, true);
        receive_fixture_qa_reply(&mut runtime, Reply::Settings(Ok(unavailable)));
        receive_fixture_qa_reply(&mut runtime, Reply::Latest(Ok(None)));
        runtime.frame(1.0);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Waiting for the backend to accept this question."));
        assert!(tree.contains("Checking whether the backend accepted this question"));
        let request = &runtime.state.inbox_qa.pending.as_ref().unwrap().request;
        assert_eq!(request.request_id, "fixture-request");
        assert_eq!(request.question, QUESTION);

        let mut accepted = turn(QaTurnState::Running, 2);
        accepted.stage = Some(QaTurnStage::Writing);
        receive_fixture_qa_reply(&mut runtime, Reply::Latest(Ok(Some(accepted))));
        receive_fixture_qa_reply(&mut runtime, Reply::Events(Err(ClientError::Timeout)));
        receive_fixture_qa_reply(&mut runtime, Reply::Latest(Ok(None)));
        runtime.frame(1.25);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Writing, In progress"));
        assert!(tree.contains("Assistant unavailable"));
        assert!(!tree.contains("Reply interrupted") && !tree.contains("Reply stopped"));
        assert_eq!(runtime.state.inbox_qa.latest.as_ref().unwrap().cursor, 2);
        assert!(runtime.state.inbox_qa.pending.is_none());
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some("inbox-qa-stop")
                && element.label.as_deref() == Some("Stop reply")
                && element.focusable
        }));
    }

    fn assert_context_meter(runtime: &Runtime<State>, label: &str, input: u16, window: u16) {
        let tree = runtime.accessibility_json();
        assert_eq!(accessibility_nodes_with_key(&tree, CONTEXT_DIAL), 1);
        assert!(tree
            .to_string()
            .contains(&format!("{input} of {window} tokens")));
        #[cfg(target_os = "linux")]
        assert!(tree
            .to_string()
            .contains(&format!("\"description\":\"{input} of {window} tokens\"")));
        let count = format!("{input}/{window}");
        let elements = runtime.elements();
        assert!(elements.iter().any(|element| {
            element.key.as_deref() == Some(CONTEXT_DIAL)
                && element.role == "meter"
                && element.label.as_deref() == Some(label)
        }));
        assert!(elements.iter().any(|element| {
            !element.exiting && element.text.as_deref() == Some(count.as_str())
        }));
        let (meter, _) = runtime.presented(CONTEXT_DIAL).unwrap();
        let (footer, _) = runtime.presented(TRANSCRIPT_FOOTER).unwrap();
        assert!((meter[0] + meter[2] - footer[0] - footer[2] + 12.0).abs() < 0.5);
        assert!(meter[1] >= footer[1] && meter[1] + meter[3] <= footer[1] + footer[3]);
    }

    #[test]
    fn accepted_trace_keeps_writing_and_restores_the_transcript_position() {
        const TRACE: &str = "Check search again. Compare the same indexing job. The cause is open.";
        const ANSWER_HEADER: &str = "chat-message-inbox-qa-answer-header";
        const ANSWER_TIME: &str = "chat-message-inbox-qa-answer-time";
        for (size, thinking_input, thinking_window) in
            [((640.0, 480.0), 383, 512), ((1280.0, 800.0), 634, 800)]
        {
            let mut thinking = turn(QaTurnState::Running, 1);
            thinking.stage = Some(QaTurnStage::Thinking);
            let mut runtime = qa_drawer(size, Some(thinking));
            assert!(runtime.find(TRACE_TOGGLE).is_none());

            let mut writing = turn(QaTurnState::Running, 2);
            writing.stage = Some(QaTurnStage::Writing);
            writing.thinking_trace = Some(
                QaThinkingTrace::new(TRACE.into(), 1_400, thinking_input, 22)
                    .with_input_window_tokens(thinking_window),
            );
            writing.context = Some(QaContextUsage::new(512, 420, 1));
            let text = "Search remains unavailable. ".repeat(90);
            writing.provisional_reply = Some(text.clone());
            let mut finished = writing.clone();
            finished.state = QaTurnState::Answered;
            finished.stage = None;
            finished.cursor = 3;
            finished.provisional_reply = None;
            finished.reply = Some(text);
            finished.response_time_ms = Some(9_210);
            finished.context = Some(QaContextUsage::new(800, 680, 1));
            writing.findings.clear();
            runtime.update(move |state, tx| {
                state.inbox_qa.adopt(Some(writing));
                state.inbox_qa.draft = TextEdit::new("Unsent question");
                tx.scroll_to_y(crate::inbox::SCROLL, 22.0);
            });
            runtime.frame(0.75);
            runtime.frame(1.0);

            let (footer, _) = runtime.presented(TRANSCRIPT_FOOTER).unwrap();
            let (scroll, _) = runtime.presented(crate::inbox::SCROLL).unwrap();
            let (composer, _) = runtime.presented("inbox-qa-footer").unwrap();
            let (brain, _) = runtime.presented(TRACE_TOGGLE).unwrap();
            let (meter, _) = runtime.presented(CONTEXT_DIAL).unwrap();
            assert_context_meter(&runtime, "Model context window", 420, 512);
            if footer[2] < MIN_INLINE_TRACE_WIDTH {
                assert!(meter[1] + meter[3] <= brain[1] + 0.5);
            } else {
                assert!(brain[0] + brain[2] <= meter[0] + 0.5);
            }
            assert!((brain[0] + brain[2] * 0.5 - footer[0] - footer[2] * 0.5).abs() < 0.5);
            assert!(runtime.find(SOURCES_TOGGLE).is_none());
            for rect in [brain, meter] {
                assert!(rect[0] >= footer[0] && rect[0] + rect[2] <= footer[0] + footer[2] + 0.5);
                assert!(rect[1] >= footer[1] && rect[1] + rect[3] <= footer[1] + footer[3] + 0.5);
            }
            assert!(footer[1] >= scroll[1] + scroll[3] - 0.5);
            assert!(footer[1] + footer[3] <= composer[1] + 0.5);
            assert!(runtime.elements().iter().any(|el| {
                el.key.as_deref() == Some(TRACE_TOGGLE)
                    && el.label.as_deref() == Some("View thinking trace, 1.4 seconds")
                    && el.focusable
            }));
            assert!(runtime.find(RESPONSE_TIME).is_none());
            let saved = runtime.state.inbox_qa.reply_scroll_offset.get();
            assert!((saved - 22.0).abs() < 1.0, "reply scrolled to {saved}");

            press_disclosure(&mut runtime, TRACE_TOGGLE, 1.25);
            assert_context_meter(
                &runtime,
                "Thinking context window",
                thinking_input,
                thinking_window,
            );
            assert!(runtime.find(REPLY).is_none());
            assert!(runtime.find(TRACE_TOGGLE).is_none());
            assert!(runtime.find("inbox-qa-stop").is_some());
            assert!(runtime.find(COMPOSER).is_none());
            assert!(runtime.elements().iter().any(|el| {
                el.key.as_deref() == Some(TRACE_BACK)
                    && el.label.as_deref() == Some("Back to transcript")
                    && el.focused
                    && el.focus_visible
                    && el.visible == el.rect
            }));
            assert!(runtime.elements().iter().any(|el| {
                el.key.as_deref() == Some("inbox-qa-trace-text")
                    && el.text.as_deref() == Some(TRACE)
            }));

            runtime.update(move |state, _| state.inbox_qa.adopt(Some(finished)));
            runtime.frame(1.75);
            assert_context_meter(
                &runtime,
                "Thinking context window",
                thinking_input,
                thinking_window,
            );
            assert!(runtime.find(TRACE_CONTENT).is_some());
            assert!(runtime.find("inbox-qa-stop").is_none());
            assert!(runtime.find(RESPONSE_TIME).is_none());
            assert!(runtime.state.inbox_qa.pending.is_none());

            press_disclosure(&mut runtime, TRACE_BACK, 2.0);
            assert_context_meter(&runtime, "Model context window", 680, 800);
            assert!(runtime.find(TRACE_CONTENT).is_none());
            assert!(runtime.find(REPLY).is_some());
            assert!(runtime.elements().iter().any(|el| {
                el.key.as_deref() == Some(TRACE_TOGGLE) && el.focused && el.focus_visible
            }));
            let (brain, _) = runtime.presented(TRACE_TOGGLE).unwrap();
            let (footer, _) = runtime.presented(TRANSCRIPT_FOOTER).unwrap();
            assert!(runtime.find(SOURCES_TOGGLE).is_some());
            assert!((brain[0] + brain[2] * 0.5 - footer[0] - footer[2] * 0.5).abs() < 0.5);
            let (header, _) = runtime.presented(ANSWER_HEADER).unwrap();
            let (timer, _) = runtime.presented(RESPONSE_TIME).unwrap();
            assert!(runtime.find(ANSWER_TIME).is_none());
            assert!((timer[0] + timer[2] - header[0] - header[2]).abs() < 0.5);
            assert!(timer[1] >= header[1] && timer[1] + timer[3] <= header[1] + header[3]);
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains("Response time 9.2 s"));
            assert_eq!(runtime.state.inbox_qa.draft.text, "Unsent question");
            assert!((runtime.state.inbox_qa.reply_scroll_offset.get() - saved).abs() < 1.0);

            press_disclosure(&mut runtime, SOURCES_TOGGLE, 2.5);
            assert!(runtime.find(SOURCES_CONTENT).is_some());
            assert!(runtime.find(TRACE_TOGGLE).is_none());
            assert!(runtime.find(RESPONSE_TIME).is_none());
            press_disclosure(&mut runtime, SOURCES_BACK, 3.0);
            press_disclosure(&mut runtime, TRACE_TOGGLE, 3.5);
            runtime.update(|state, _| state.inbox_qa.adopt(None));
            runtime.frame(4.0);
            assert!(runtime.find(TRACE_TOGGLE).is_none());
            assert!(runtime.find(TRACE_CONTENT).is_none());
            assert!(runtime.state.inbox_qa.trace_view.is_none());
        }
    }

    const ROUTE_PROMPTS: [&str; 2] = [
        "Is actor search ready now?",
        "What changed in the actor indexing job since its last recorded progress and readiness check?",
    ];

    fn next_route_fixture() -> QaTurn {
        let mut answered = turn(QaTurnState::Answered, 3);
        let job = ChatSourceReference::new(ChatSourceKind::Job, "fixture-job".into()).unwrap();
        answered.next_routes = Some([
            QaNextRoute::new(
                "refresh-readiness".into(),
                ROUTE_PROMPTS[0].into(),
                Some(answered.findings[0].source.clone()),
            )
            .unwrap(),
            QaNextRoute::new("compare-job".into(), ROUTE_PROMPTS[1].into(), Some(job)).unwrap(),
        ]);
        answered
    }

    fn receive_fixture_qa_reply(runtime: &mut Runtime<State>, reply: Reply) {
        runtime.update(move |state, tx| {
            let ticket = Ticket {
                epoch: state.connection.epoch,
                origin_revision: state.origin_revision,
                request_revision: state.inbox_qa.request_revision,
            };
            state.receive_inbox_qa(ticket, reply, tx);
        });
    }

    #[test]
    fn trace_recovery_waits_for_the_authorized_latest_turn() {
        let mut retained = turn(QaTurnState::Answered, 3);
        retained.context = Some(QaContextUsage::new(512, 402, 1));
        retained.thinking_trace = Some(QaThinkingTrace::new(
            "Check the current readiness observation.".into(),
            1_400,
            210,
            10,
        ));
        let mut runtime = qa_drawer((640.0, 480.0), Some(retained.clone()));
        runtime.update(|state, _| {
            state.fixture = false;
            assert!(state.sync_inbox_qa_binding());
            state.fixture = true;
        });
        press_disclosure(&mut runtime, TRACE_TOGGLE, 0.75);
        assert!(runtime.find(TRACE_CONTENT).is_some());
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Thinking context window, usage unavailable"));
        assert!(!tree.contains("402 of 512 tokens"));
        runtime.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        runtime.frame(1.125);
        assert_context_meter(&runtime, "Model context window", 402, 512);

        runtime.update(|state, _| state.inbox_qa.detach());
        receive_fixture_qa_reply(
            &mut runtime,
            Reply::Settings(Ok(QaSettings::new(true, QaPhase::Ready, 1, 1, true))),
        );
        runtime.frame(1.25);
        assert!(runtime.find(TRACE_TOGGLE).is_none());
        assert!(runtime.find(TRACE_CONTENT).is_none());

        receive_fixture_qa_reply(&mut runtime, Reply::Latest(Ok(Some(retained))));
        runtime.frame(1.5);
        press_disclosure(&mut runtime, TRACE_TOGGLE, 1.75);
        assert!(runtime.find(TRACE_CONTENT).is_some());

        receive_fixture_qa_reply(&mut runtime, Reply::Latest(Err(ClientError::Status(403))));
        runtime.frame(2.25);
        assert!(runtime.find(TRACE_TOGGLE).is_none());
        assert!(runtime.find(TRACE_CONTENT).is_none());
        assert!(runtime.state.inbox_qa.latest.is_none());
    }

    #[test]
    fn next_links_submit_distinct_scoped_questions_and_preserve_the_unsent_editor() {
        const NEXT: [&str; 2] = ["inbox-qa-next-0", "inbox-qa-next-1"];
        const DRAFT: &str = "An unsent question about the catalog";
        const EDITED: &str = "Edited while the follow-up is being admitted";
        for (index, size) in [(640.0, 480.0), (1280.0, 800.0)].into_iter().enumerate() {
            let mut runtime = qa_drawer(size, Some(next_route_fixture()));
            runtime.update(|state, _| {
                state
                    .inbox_qa
                    .settings
                    .as_mut()
                    .unwrap()
                    .supports_next_routes = true;
                state.inbox_qa.draft = TextEdit::new(DRAFT);
                state.inbox_qa.source = Some(SelectedSource {
                    reference: ChatSourceReference::new(
                        ChatSourceKind::Readiness,
                        "actor_catalog".into(),
                    )
                    .unwrap(),
                    title: "Actor catalog".into(),
                    origin: SourceOrigin::Selection,
                });
                state.fixture = false;
                assert!(state.sync_inbox_qa_binding());
                state.fixture = true;
            });
            runtime.frame(0.75);
            let nodes = runtime.elements();
            for (key, prompt) in NEXT.into_iter().zip(ROUTE_PROMPTS) {
                let link = nodes
                    .iter()
                    .find(|el| el.key.as_deref() == Some(key))
                    .expect(key);
                assert_eq!(link.role, "link");
                assert_eq!(link.label.as_deref(), Some(prompt));
                assert!(link.focusable);
            }
            if index == 0 {
                assert!(
                    runtime.presented(NEXT[1]).unwrap().0[3]
                        > runtime.presented(NEXT[0]).unwrap().0[3]
                );
            }

            assert!(runtime.find(SOURCES_TOGGLE).is_some());
            press_disclosure(&mut runtime, SOURCES_TOGGLE, 1.0);
            assert!(runtime.find(NEXT[0]).is_none());
            press_disclosure(&mut runtime, SOURCES_BACK, 1.5);
            assert!(runtime.find(NEXT[0]).is_some());

            runtime.update(|_, tx| {
                tx.scroll_into_view(NEXT[0]);
                tx.focus(NEXT[0], true);
            });
            runtime.frame(2.0);
            runtime.key(KeyEvent {
                key: Key::Tab,
                mods: Mods::default(),
            });
            runtime.frame(2.25);
            assert!(runtime.elements().iter().any(|el| {
                el.key.as_deref() == Some(NEXT[1]) && el.focused && el.focus_visible
            }));
            runtime.update(|_, tx| tx.scroll_into_view(NEXT[index]));
            runtime.frame(2.5);

            if index == 0 {
                let (x, y) = runtime.find(NEXT[index]).unwrap();
                let (viewport, _) = runtime.presented(crate::inbox::SCROLL).unwrap();
                assert!(y >= viewport[1] && y < viewport[1] + viewport[3]);
                for _ in 0..2 {
                    runtime.pointer_down(x, y);
                    runtime.pointer_up(x, y);
                }
            } else {
                runtime.key(KeyEvent {
                    key: Key::Enter,
                    mods: Mods::default(),
                });
            }
            runtime.frame(2.75);
            let request = runtime
                .state
                .inbox_qa
                .pending
                .as_ref()
                .expect("one Next submission")
                .request
                .clone();
            assert_eq!(request.question, ROUTE_PROMPTS[index]);
            let fixture = next_route_fixture();
            let route = &fixture.next_routes.as_ref().unwrap()[index];
            assert_eq!(request.source, route.source);
            let selection = request.next_route.as_ref().unwrap();
            assert_eq!(selection.turn_id, fixture.turn_id);
            assert_eq!(selection.route_id, route.id);
            assert_eq!(runtime.state.inbox_qa.draft.text, DRAFT);
            assert!(runtime.find("inbox-qa-attached-source").is_some());
            assert!(runtime.find(NEXT[0]).is_none());
            assert!(runtime.elements().iter().any(|el| {
                el.label.as_deref() == Some("Question for the Inbox assistant") && el.focusable
            }));

            runtime.update(|state, _| state.inbox_qa.draft = TextEdit::new(EDITED));
            receive_fixture_qa_reply(&mut runtime, Reply::Submit(Err(ClientError::Status(429))));
            runtime.frame(3.0);
            assert!(runtime.state.inbox_qa.pending.is_none());
            assert_eq!(runtime.state.inbox_qa.draft.text, EDITED);
            assert!(runtime.find("inbox-qa-attached-source").is_some());
            assert!(runtime.find(NEXT[index]).is_some());

            press_disclosure(&mut runtime, NEXT[index], 3.25);
            let retry = &runtime.state.inbox_qa.pending.as_ref().unwrap().request;
            assert_eq!(request.question, retry.question);
            assert!(request.next_route == retry.next_route);
            let accepted = QaTurn::queued(
                "route-turn".into(),
                retry.request_id.clone(),
                retry.question.clone(),
            );
            receive_fixture_qa_reply(&mut runtime, Reply::Submit(Err(ClientError::Timeout)));
            runtime.frame(3.75);
            assert!(runtime.state.inbox_qa.resume);
            receive_fixture_qa_reply(&mut runtime, Reply::Latest(Ok(Some(accepted))));
            runtime.frame(4.0);
            assert_eq!(
                runtime.state.inbox_qa.latest.as_ref().unwrap().question,
                ROUTE_PROMPTS[index]
            );
            assert_eq!(runtime.state.inbox_qa.draft.text, EDITED);
            assert_eq!(
                runtime.state.inbox_qa.source.as_ref().unwrap().reference.id,
                "actor_catalog"
            );
            assert!(runtime.state.inbox_qa.pending.is_none());
        }
    }

    #[test]
    fn unthreaded_inbox_offers_fixed_questions_and_requires_an_attachment_for_typing() {
        let mut runtime = qa_drawer((1280.0, 800.0), None);
        runtime.update(|state, _| {
            state.selected_readiness = Some("gateway".into());
            state
                .connection
                .capabilities
                .as_mut()
                .unwrap()
                .features
                .push(QA_INBOX_NOTIFICATIONS_FEATURE.into());
        });
        runtime.frame(0.75);
        assert!(runtime.find(COMPOSER).is_none());
        assert!(runtime.find("inbox-qa-quick-notifications").is_some());
        press_disclosure(&mut runtime, "inbox-qa-pin-source", 1.0);
        assert!(runtime.find(COMPOSER).is_some());
        assert!(runtime.find("inbox-qa-quick-memory").is_none());
        press_disclosure(&mut runtime, "inbox-qa-clear-source", 1.25);
        assert!(runtime.find(COMPOSER).is_none());
        press_disclosure(&mut runtime, "inbox-qa-quick-memory", 1.5);
        let request = &runtime.state.inbox_qa.pending.as_ref().unwrap().request;
        assert_eq!(request.question, "What is the current memory usage?");
        assert!(request.source.is_none());
    }

    #[test]
    fn guided_general_submits_a_starter_without_an_editor() {
        let mut runtime = qa_drawer((1280.0, 800.0), None);
        runtime.update(|state, _| {
            state.seed_inbox_threads_fixture(Vec::new(), Vec::new(), QaThreadScope::General);
            state.fixture_enable_guided_inbox();
        });
        runtime.frame(1.0);
        assert!(runtime.find("inbox-qa-general-briefing").is_some());
        assert!(runtime.find(COMPOSER).is_none());
        assert!(runtime.find("inbox-qa-pin-source").is_none());
        runtime.update(|state, _| {
            state.apply_host_metrics(Ok(crate::workstation_dashboard::HostMetrics {
                cpu_percent: Some(20.0),
                memory_percent: Some(94.0),
                ..Default::default()
            }));
        });
        runtime.frame(1.1);
        let prompts = runtime.state.guided_starter_questions().collect::<Vec<_>>();
        assert_eq!(prompts.first().map(|(key, _)| *key), Some("memory"));
        assert!(runtime.find("inbox-qa-starter-memory").is_some());

        runtime.update(|state, _| {
            state.apply_host_metrics(Err("No fresh host reading".to_owned()));
        });
        runtime.frame(1.2);
        assert!(runtime.find("inbox-qa-starter-memory").is_none());
        press_question_link(&mut runtime, "inbox-qa-starter-status", 1.25);
        let request = &runtime.state.inbox_qa.pending.as_ref().unwrap().request;
        assert_eq!(request.thread, Some(QaThreadScope::General));
        assert_eq!(request.starter.as_deref(), Some("status"));
        assert_eq!(request.question, "What is the current workstation status?");
    }

    #[test]
    fn guided_general_offers_current_starters_after_an_observation_conflict() {
        let mut runtime = qa_drawer((640.0, 480.0), None);
        runtime.update(|state, _| {
            state.fixture = false;
            assert!(state.sync_inbox_qa_binding());
            state.fixture = true;
            state.seed_inbox_threads_fixture(Vec::new(), Vec::new(), QaThreadScope::General);
            state.fixture_enable_guided_inbox();
            state.apply_host_metrics(Ok(crate::workstation_dashboard::HostMetrics {
                memory_percent: Some(94.0),
                ..Default::default()
            }));
        });
        runtime.frame(1.0);
        press_question_link(&mut runtime, "inbox-qa-starter-memory", 1.25);
        let rejected = runtime
            .state
            .inbox_qa
            .pending
            .as_ref()
            .expect("memory question")
            .request
            .clone();
        runtime.update(|state, _| {
            state.apply_host_metrics(Err("No fresh host reading".to_owned()));
        });
        receive_fixture_qa_reply(&mut runtime, Reply::Submit(Err(ClientError::Status(409))));
        runtime.frame(1.75);

        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Question not sent"));
        assert!(runtime.find(COMPOSER).is_none());
        assert!(runtime.find("inbox-qa-starter-memory").is_none());
        press_question_link(&mut runtime, "inbox-qa-starter-status", 2.0);
        let replacement = &runtime.state.inbox_qa.pending.as_ref().unwrap().request;
        assert_ne!(replacement.request_id, rejected.request_id);
        assert_eq!(replacement.thread, Some(QaThreadScope::General));
        assert_eq!(replacement.starter.as_deref(), Some("status"));
    }

    #[test]
    fn guided_general_offers_a_notification_count_only_with_complete_unread_evidence() {
        const NOTIFICATIONS: &str = "inbox-qa-starter-notifications";
        let mut runtime = qa_drawer((640.0, 480.0), None);
        runtime.update(|state, _| {
            state.inbox = inbox::Inbox::default();
            state.seed_inbox_qa_drawer_fixture();
            state.seed_inbox_threads_fixture(Vec::new(), Vec::new(), QaThreadScope::General);
            state.fixture_enable_guided_inbox();
            state
                .connection
                .capabilities
                .as_mut()
                .unwrap()
                .features
                .push(QA_INBOX_NOTIFICATIONS_FEATURE.into());
        });
        runtime.frame(1.0);
        assert_eq!(runtime.state.inbox.unread(), 1);
        assert!(runtime.find(NOTIFICATIONS).is_some());

        runtime.update(|state, _| state.fixture_show_triage_job_notice());
        runtime.frame(1.25);
        assert_eq!(runtime.state.inbox.unread(), 2);
        assert!(runtime.find(NOTIFICATIONS).is_none());
        assert!(runtime.find("inbox-qa-starter-status").is_some());

        runtime.update(|state, _| {
            state.inbox = inbox::Inbox::default();
            state.seed_inbox_qa_overflow_fixture();
            state.fixture_enable_guided_inbox();
        });
        runtime.frame(1.5);
        assert!(runtime.state.inbox.unread() > 3);
        assert!(runtime.find(NOTIFICATIONS).is_none());
        assert!(runtime.find("inbox-qa-starter-status").is_some());
    }

    #[test]
    fn contextual_assistant_keeps_the_source_and_editor_in_one_pane() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = qa_drawer_state(None);
            assert!(state.seed_analysis_fixture("studio-delivery"));
            let source =
                ChatSourceReference::new(ChatSourceKind::Job, "fixture-exploration".into())
                    .unwrap();
            let scope = QaThreadScope::SourceInstance {
                source,
                instance_id: "fixture-inline-assistant".into(),
            };
            let entry = QaThread::new(scope.clone(), "Delivery change investigation".into(), 1);
            state.seed_inbox_threads_fixture(vec![entry], Vec::new(), scope.clone());
            state.fixture_enable_guided_inbox();
            let mut runtime = Runtime::new(
                state,
                crate::app::view,
                size,
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.frame(0.0);
            runtime.frame(0.5);
            runtime.frame(1.0);

            assert!(runtime.find("inbox-contextual-header").is_some());
            assert!(runtime.find("inbox-qa-source-context").is_some());
            assert!(runtime.find("inbox-qa-first-question").is_some());
            assert!(runtime.find(COMPOSER).is_some());
            assert!(runtime.find("inbox-notifications-scroll").is_none());
            assert!(runtime.find("inbox-chat-popout").is_none());
            let pane = runtime.presented("inbox-body").unwrap().0;
            if size.0 == 640.0 {
                assert!(!runtime.state.inbox_is_docked());
                assert!(runtime.find("inbox-scrim").is_some());
                assert!((pane[2] - inbox::DRAWER_WIDTH).abs() < 0.5);
                assert!((pane[0] + pane[2] - size.0).abs() < 0.5);
                assert!(pane[0] > 0.0 && pane[1] >= 0.0 && pane[1] + pane[3] <= size.1 + 0.5);
            } else {
                assert!(runtime.state.inbox_is_docked());
                assert!(runtime.find("inbox-scrim").is_none());
                assert!((pane[2] - inbox::CONTEXT_DOCK_WIDTH).abs() < 0.5);
                assert!((pane[0] + pane[2] + crate::app::CONTEXT_RAIL_WIDTH - size.0).abs() < 0.5);
                assert!(runtime.find("analysis-studio-workspace").is_some());

                runtime.set_viewport((640.0, 480.0), 1.0);
                runtime.frame(1.2);
                runtime.frame(1.4);
                assert!(!runtime.state.inbox_is_docked());
                assert_eq!(runtime.state.inbox_qa.selected_thread(), Some(&scope));
                assert!(runtime.find(inbox::CLOSE_TOGGLE).is_some());
                assert!(runtime.find(COMPOSER).is_some());
                assert!(runtime.find("inbox-scrim").is_some());
                let pane = runtime.presented("inbox-body").unwrap().0;
                assert!((pane[2] - inbox::DRAWER_WIDTH).abs() < 0.5);
            }
            let pane = runtime.presented("inbox-body").unwrap().0;
            let source = runtime.presented("inbox-qa-source-context").unwrap().0;
            let composer = runtime.presented(COMPOSER).unwrap().0;
            for rect in [source, composer] {
                assert!(rect[0] >= pane[0] && rect[0] + rect[2] <= pane[0] + pane[2] + 0.5);
                assert!(rect[1] >= pane[1] && rect[1] + rect[3] <= pane[1] + pane[3] + 0.5);
            }

            press_question_link(&mut runtime, "inbox-qa-source-starter-0", 1.5);
            let pending = runtime
                .state
                .inbox_qa
                .pending
                .as_ref()
                .expect("scoped question");
            assert_eq!(pending.request.thread.as_ref(), Some(&scope));
            assert_eq!(pending.request.question, "What did this analysis find?");
        }
    }

    const FIRST_FINDING: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SECOND_FINDING: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    #[test]
    fn asking_about_a_published_studio_finding_keeps_the_result_open() {
        use crate::analysis::exploration::{Phase, StudioLesson};

        let mut runtime = qa_drawer((1280.0, 800.0), None);
        runtime.update(|state, _| {
            assert!(state.seed_analysis_fixture("studio-delivery"));
            let exploration = state.analysis.exploration.as_mut().unwrap();
            exploration.review_phase = Some(Phase::Publish);
            exploration.studio.lesson = StudioLesson::Result;
            let snapshot = exploration.snapshot.as_mut().unwrap();
            for (index, finding) in snapshot.run.findings.iter_mut().enumerate() {
                finding.id = Some(format!("{:064x}", index + 1));
            }
            state.inbox.close();
            state.seed_inbox_threads_fixture(Vec::new(), Vec::new(), QaThreadScope::General);
            state.fixture_enable_guided_inbox();
            state
                .connection
                .capabilities
                .as_mut()
                .unwrap()
                .features
                .extend([
                    QA_TRIAGE_FEATURE.to_owned(),
                    fleetworks_contracts::chat::QA_ANALYSIS_FINDINGS_FEATURE.to_owned(),
                ]);
        });
        runtime.frame(0.75);
        let route = runtime.state.workspace_route();
        assert!(runtime.find("analysis-studio-workspace").is_some());
        // Patterns opens first. Follow the same route to the published finding as the user.
        assert!(runtime.find("guided-discovery").is_some());
        press_disclosure(&mut runtime, "analysis-studio-discovery", 1.0);
        assert!(runtime.find("guided-discovery").is_none());
        assert!(runtime.find(crate::analysis::ASK_PRODUCT).is_some());
        press_disclosure(&mut runtime, crate::analysis::ASK_PRODUCT, 1.5);
        assert_eq!(runtime.state.workspace_route(), route);
        assert!(runtime.find("analysis-studio-workspace").is_some());
        assert!(runtime.find("inbox-qa-source-context").is_some());
        assert!(runtime.find(COMPOSER).is_some());
        assert!(runtime
            .state
            .inbox_qa
            .selected_thread()
            .and_then(QaThreadScope::analysis_finding_id)
            .is_some());
        press_disclosure(&mut runtime, inbox::CLOSE_TOGGLE, 2.0);
        assert_eq!(runtime.state.workspace_route(), route);
        assert!(runtime.find(crate::analysis::ASK_PRODUCT).is_some());
        assert!(runtime.find(COMPOSER).is_none());
    }

    fn leave_running_publication(
        size: (f32, f32),
        writing: bool,
    ) -> (Runtime<State>, QaThreadScope) {
        leave_running_publication_for(size, writing, None)
    }

    fn leave_running_publication_for(
        size: (f32, f32),
        writing: bool,
        dataset: Option<fleetworks_contracts::analysis::DatasetKey>,
    ) -> (Runtime<State>, QaThreadScope) {
        let mut runtime = qa_drawer(size, None);
        runtime.update(|state, _| {
            assert!(state.seed_analysis_fixture("product-change"));
            state.analysis.fixture_use_modal_product();
            if let Some(key) = &dataset {
                let crate::app::Load::Ready(datasets) = &state.analysis.datasets else {
                    panic!("expected the fixture catalog");
                };
                let dataset = datasets.iter().find(|dataset| &dataset.key == key).unwrap();
                let scope = fleetworks_contracts::analysis::AnalysisScope::new(
                    dataset.key.clone(),
                    dataset.revision.clone(),
                );
                state
                    .analysis
                    .product_modal
                    .as_mut()
                    .unwrap()
                    .set_fixture_scope(scope);
            }
            state.inbox.close();
            state.seed_inbox_threads_fixture(Vec::new(), Vec::new(), QaThreadScope::General);
            state.fixture_enable_guided_inbox();
            state
                .connection
                .capabilities
                .as_mut()
                .unwrap()
                .features
                .extend([
                    QA_TRIAGE_FEATURE.to_owned(),
                    fleetworks_contracts::chat::QA_ANALYSIS_FINDINGS_FEATURE.to_owned(),
                ]);
            let modal = state.analysis.product_modal.as_mut().unwrap();
            let crate::app::Load::Ready(run) = &mut modal.run else {
                panic!("expected a published product fixture");
            };
            run.findings[0].id = None;
        });
        runtime.frame(0.5);
        assert!(runtime.find(crate::analysis::ASK_PRODUCT).is_none());
        runtime.update(|state, _| {
            let modal = state.analysis.product_modal.as_mut().unwrap();
            let crate::app::Load::Ready(run) = &mut modal.run else {
                panic!("expected a published product fixture");
            };
            run.findings[0].id = Some(FIRST_FINDING.to_owned());
            let mut next = run.findings[0].clone();
            next.id = Some(SECOND_FINDING.to_owned());
            next.title = "Distribution by carrier".to_owned();
            run.findings.push(next);
        });
        runtime.frame(0.75);
        press_disclosure(&mut runtime, crate::analysis::ASK_PRODUCT, 1.0);
        let first_scope = runtime.state.inbox_qa.selected_thread().unwrap().clone();
        assert_eq!(first_scope.analysis_finding_id(), Some(FIRST_FINDING));
        assert!(runtime.find(COMPOSER).is_some());
        assert_eq!(
            runtime.state.workspace_route(),
            crate::workspace_navigation::WorkspaceRoute::Assistant
        );
        assert!(runtime.find("analysis-product-visual").is_none());
        assert!(runtime.state.inbox_qa.pending.is_none());
        runtime.update(|state, _| {
            let mut running = turn(QaTurnState::Running, 1);
            running.thread = Some(first_scope.clone());
            running.provisional_reply = writing.then(|| "First revision draft".to_owned());
            state.inbox_qa.adopt(Some(running));
        });
        runtime.frame(1.5);
        let shown = runtime.state.displayed_inbox_qa_turn().unwrap();
        assert_eq!(shown.thread.as_ref(), Some(&first_scope));
        assert_eq!(shown.provisional_reply.is_some(), writing);
        press_disclosure(&mut runtime, "workspace-route-return", 1.75);
        assert!(runtime.find("analysis-product-visual").is_some());
        assert!(runtime.find(COMPOSER).is_none());
        (runtime, first_scope)
    }

    #[test]
    fn publication_assistant_keeps_late_replies_with_their_selected_finding() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let (mut runtime, first_scope) = leave_running_publication(size, false);
            press_disclosure(&mut runtime, "analysis-brief-next", 2.25);
            press_disclosure(&mut runtime, crate::analysis::ASK_PRODUCT, 2.5);
            let second_scope = runtime.state.inbox_qa.selected_thread().unwrap();
            assert_eq!(second_scope.analysis_finding_id(), Some(SECOND_FINDING));
            assert_eq!(first_scope.source(), second_scope.source());

            runtime.update(|state, _| {
                let mut late = turn(QaTurnState::Answered, 3);
                late.thread = Some(first_scope.clone());
                state.inbox_qa.adopt(Some(late));
            });
            runtime.frame(3.0);
            assert!(runtime.state.displayed_inbox_qa_turn().is_none());
            assert!(runtime.find(REPLY).is_none());
            assert!(runtime.find(COMPOSER).is_some());
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains("Distribution by carrier"));
            press_disclosure(&mut runtime, "workspace-route-return", 3.25);
            press_disclosure(&mut runtime, "analysis-product-citations", 3.5);
            assert!(runtime.find(COMPOSER).is_none());
            assert!(runtime.find("analysis-finding-1-details").is_some());
        }
    }

    #[test]
    fn publication_assistant_isolates_the_same_finding_across_dataset_revisions() {
        const NEXT: &str = "next-publication";
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            for writing in [false, true] {
                let (mut runtime, first_scope) = leave_running_publication(size, writing);
                runtime.update(|state, _| state.analysis.fixture_next_publication(NEXT));
                runtime.frame(2.25);
                press_disclosure(&mut runtime, crate::analysis::ASK_PRODUCT, 2.5);
                assert!(runtime.state.studio_assistant_matches(NEXT, FIRST_FINDING));
                assert!(runtime.state.displayed_inbox_qa_turn().is_none());
                assert!(!runtime
                    .accessibility_json()
                    .to_string()
                    .contains("First revision"));
                let selected = runtime.state.inbox_qa.selected_thread().unwrap().clone();
                assert_ne!(first_scope.source(), selected.source());
                runtime.update(|state, _| {
                    let mut late = turn(QaTurnState::Answered, 3);
                    late.reply = Some("First revision answer".to_owned());
                    late.thread = Some(first_scope.clone());
                    state.inbox_qa.adopt(Some(late));
                });
                runtime.frame(3.0);
                assert_eq!(runtime.state.inbox_qa.selected_thread(), Some(&selected));
                assert!(runtime.state.displayed_inbox_qa_turn().is_none());
                assert!(runtime.find(COMPOSER).is_some());
                assert!(!runtime
                    .accessibility_json()
                    .to_string()
                    .contains("First revision"));
            }
        }
    }

    #[test]
    fn contextual_assistant_wraps_long_source_and_citation_text_inside_the_pane() {
        const TURN_ID: &str = "fixture-long-evidence-turn";
        let title = "WorkstationWWW".repeat(8);
        let label = "EvidenceIDWW".repeat(10);
        let evidence = "Unavailable".repeat(24);
        let source = ChatSourceReference::new(ChatSourceKind::Job, "job".repeat(42)).unwrap();
        let scope = QaThreadScope::SourceInstance {
            source: source.clone(),
            instance_id: "fixture-long-evidence".into(),
        };
        let entry = QaThread::new(scope.clone(), title.clone(), 1);
        let mut answer = QaTurn::queued(
            TURN_ID.into(),
            "fixture-long-evidence-request".into(),
            "What did this job find?".into(),
        );
        answer.thread = Some(scope.clone());
        answer.state = QaTurnState::Answered;
        answer.cursor = 4;
        answer.reply = Some(evidence.clone());
        answer.findings.push(QaFinding::new(
            source.clone(),
            label.clone(),
            evidence.clone(),
            0,
            evidence.len() as u32,
            "2026-01-01T00:00:28Z".into(),
        ));
        let assert_wrapped = |runtime: &Runtime<State>, text: &str, bounds: [f32; 4]| {
            let element = runtime
                .elements()
                .into_iter()
                .find(|element| element.text.as_deref() == Some(text))
                .expect("full text should be available");
            let [x, _, width, height] = element.rect;
            assert!(height > 20.0, "the long text should wrap: {element:?}");
            assert!(x >= bounds[0] - 0.5 && x + width <= bounds[0] + bounds[2] + 0.5);
            assert!(
                element.visible[2] >= width - 0.5,
                "clipped text: {element:?}"
            );
        };

        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime = qa_drawer(size, None);
            runtime.update(|state, _| {
                state.seed_inbox_threads_fixture(
                    vec![entry.clone()],
                    vec![answer.clone()],
                    scope.clone(),
                );
                state.fixture_enable_guided_inbox();
            });
            runtime.frame(1.0);
            runtime.frame(1.25);

            let pane = runtime.presented("inbox-body").unwrap().0;
            if size.0 == 640.0 {
                assert!(!runtime.state.inbox_is_docked());
                assert!((pane[2] - inbox::DRAWER_WIDTH).abs() < 0.5);
                assert!((pane[0] + pane[2] - size.0).abs() < 0.5);
            } else {
                assert!(runtime.state.inbox_is_docked());
                assert!((pane[2] - inbox::CONTEXT_DOCK_WIDTH).abs() < 0.5);
                let workspace = runtime.presented("page-content").unwrap().0;
                assert!(workspace[2] >= crate::assistant::MIN_CENTER);
                assert!((workspace[0] + workspace[2] - pane[0]).abs() < 0.5);
            }
            let card = runtime.presented("inbox-qa-source-context").unwrap().0;
            assert_wrapped(&runtime, &title, card);

            press_disclosure(&mut runtime, SOURCES_TOGGLE, 1.5);
            let citation = runtime
                .presented(&format!("chat-citation-{TURN_ID}-0"))
                .unwrap()
                .0;
            for text in [&label, &source.id, &evidence] {
                assert_wrapped(&runtime, text, citation);
            }

            if size.0 > 640.0 {
                runtime.set_viewport((1080.0, 800.0), 1.0);
                runtime.frame(2.0);
                runtime.frame(2.25);
                assert!(runtime.state.inbox_is_docked());
                let pane = runtime.presented("inbox-body").unwrap().0;
                assert!((280.0..=crate::assistant::DOCK_WIDTH + 0.5).contains(&pane[2]));
                assert!(
                    runtime.presented("page-content").unwrap().0[2] >= crate::assistant::MIN_CENTER
                );

                // Below the minimum content width, the same session appears in the drawer.
                runtime.set_viewport((940.0, 800.0), 1.0);
                runtime.frame(2.5);
                runtime.frame(2.75);
                assert!(!runtime.state.inbox_is_docked());
            }
        }
    }

    #[test]
    fn general_next_cannot_attach_a_source_or_enable_the_editor() {
        const LINK: &str = "inbox-qa-next-0";
        let mut answer = next_route_fixture();
        answer.thread = Some(QaThreadScope::General);
        let mut runtime = qa_drawer((640.0, 480.0), Some(answer.clone()));
        runtime.update(move |state, _| {
            state.seed_inbox_threads_fixture(Vec::new(), vec![answer], QaThreadScope::General);
            state
                .inbox_qa
                .settings
                .as_mut()
                .unwrap()
                .supports_next_routes = true;
        });
        runtime.frame(0.75);
        assert!(runtime
            .elements()
            .iter()
            .any(|element| { element.key.as_deref() == Some(LINK) && !element.focusable }));
        assert!(runtime.find(COMPOSER).is_none());
        runtime.key(KeyEvent {
            key: Key::Text("unattached".into()),
            mods: Mods::default(),
        });
        runtime.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        runtime.frame(1.0);
        assert!(runtime.state.inbox_qa.draft.text.is_empty());
        assert!(runtime.state.inbox_qa.pending.is_none());
    }

    #[test]
    fn source_next_only_submits_the_current_threads_source() {
        const LINK: &str = "inbox-qa-next-0";
        let mut answer = next_route_fixture();
        let route = answer.next_routes.as_ref().unwrap()[0].clone();
        let attached = route.source.unwrap();
        let scope = QaThreadScope::Source {
            source: attached.clone(),
        };
        answer.thread = Some(scope.clone());
        let entry = QaThread::new(scope.clone(), "Actor search".into(), 1);
        let mut runtime = qa_drawer((1280.0, 800.0), Some(answer.clone()));
        runtime.update(|state, _| {
            state.seed_inbox_threads_fixture(vec![entry], vec![answer.clone()], scope.clone());
            state
                .inbox_qa
                .settings
                .as_mut()
                .unwrap()
                .supports_next_routes = true;
        });
        runtime.frame(0.75);
        assert!(runtime.find(LINK).is_some());
        assert!(runtime.find("inbox-qa-next-1").is_none());
        press_question_link(&mut runtime, LINK, 1.0);
        let pending = &runtime.state.inbox_qa.pending.as_ref().unwrap().request;
        assert_eq!(pending.question, route.prompt);
        assert_eq!(pending.thread.as_ref(), Some(&scope));
        assert_eq!(pending.source.as_ref(), Some(&attached));
        let selection = pending.next_route.as_ref().unwrap();
        assert_eq!(selection.turn_id, answer.turn_id);
        assert_eq!(selection.route_id, route.id);
    }

    fn press_question_link(runtime: &mut Runtime<State>, key: &str, now: f64) {
        runtime.update(|_, tx| {
            tx.scroll_into_view(key.to_owned());
            tx.focus(key.to_owned(), true);
        });
        runtime.frame(now);
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some(key) && element.focused && element.role == "link"
        }));
        runtime.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        runtime.frame(now + 0.25);
    }

    fn accessibility_nodes_with_key(node: &serde_json::Value, key: &str) -> usize {
        usize::from(node["key"] == key)
            + node["children"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|child| accessibility_nodes_with_key(child, key))
                .sum::<usize>()
    }

    fn accessibility_node_with_key<'a>(
        node: &'a serde_json::Value,
        key: &str,
    ) -> Option<&'a serde_json::Value> {
        if node["key"] == key {
            return Some(node);
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|child| accessibility_node_with_key(child, key))
    }

    #[test]
    fn empty_transcript_keeps_notifications_without_an_unadmitted_composer() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime = qa_drawer(size, None);
            let rendered = runtime.accessibility_json().to_string();
            assert!(!rendered.contains("Assistant message"));
            assert!(runtime.find("inbox-group-connection-toggle").is_some());
            assert!(runtime.find("inbox-chat-divider").is_none());
            assert!(runtime.find(REPLY).is_none());
            assert!(runtime.find(COMPOSER).is_none());
            assert!(runtime.find(SOURCES_TOGGLE).is_none());
            assert!(runtime.find(CONTEXT_DIAL).is_none());
            assert!(runtime.find(TRANSCRIPT_FOOTER).is_none());
            assert!(runtime.state.inbox_qa.latest.is_none());
            assert!(runtime.state.inbox_qa.pending.is_none());

            runtime.update(|state, tx| {
                let context = MutationContext::new(state.registration.context.as_ref().unwrap());
                let request = QaTurnRequest::new(
                    "fixture-queued".into(),
                    context,
                    "What is the current memory usage?".into(),
                    None,
                )
                .unwrap();
                state.inbox_qa.pending = Some(Pending::new(request, SubmissionOrigin::Composer));
                tx.scroll_to_bottom_instant(crate::inbox::SCROLL);
            });
            runtime.frame(1.0);
            assert!(runtime.find(execution::EXECUTION).is_some());
            assert!(!runtime
                .accessibility_json()
                .to_string()
                .contains("Assistant message"));
            assert_eq!(runtime.scroll_at_bottom(crate::inbox::SCROLL), Some(true));

            runtime.update(|state, _| {
                state.inbox_qa.pending = None;
                state.inbox_qa.adopt(Some(turn(QaTurnState::Answered, 3)));
            });
            runtime.frame(1.25);
            let rendered = runtime.accessibility_json().to_string();
            assert!(rendered.contains("Assistant message") && rendered.contains(FINDING));
        }
    }

    #[test]
    fn general_starters_prioritize_scoped_context_without_opening_an_editor() {
        use crate::workstation_dashboard::HostMetrics;

        const NOTICES: &str = "inbox-qa-starter-notifications";
        const RESOURCES: &str = "inbox-qa-starter-resources";
        const MEMORY: &str = "inbox-qa-starter-memory";
        const DISK: &str = "inbox-qa-starter-disk";
        const STATUS_CHECKS: &str = "inbox-qa-starter-status-checks";
        let mut runtime = qa_drawer((640.0, 480.0), None);
        let starter_keys = |runtime: &Runtime<State>| {
            runtime
                .elements()
                .iter()
                .filter(|el| el.role == "link")
                .filter_map(|el| el.key.as_ref())
                .filter(|key| key.starts_with("inbox-qa-starter-"))
                .cloned()
                .collect::<Vec<_>>()
        };
        runtime.update(|state, _| {
            state.seed_inbox_threads_fixture(Vec::new(), Vec::new(), QaThreadScope::General);
        });
        runtime.frame(0.75);
        assert!(runtime.find(STARTER_QUESTIONS).is_some());
        assert_eq!(starter_keys(&runtime).len(), 3);
        assert!(runtime.find(STATUS_CHECKS).is_some());
        assert!(runtime.find(NOTICES).is_none());

        runtime.update(|state, _| {
            state
                .connection
                .capabilities
                .as_mut()
                .unwrap()
                .features
                .push(QA_INBOX_NOTIFICATIONS_FEATURE.into());
            state.apply_host_metrics(Ok(HostMetrics {
                memory_percent: Some(92.0),
                ..HostMetrics::default()
            }));
        });
        runtime.frame(1.0);
        let keys = starter_keys(&runtime);
        assert_eq!(
            keys,
            [
                NOTICES,
                MEMORY,
                "inbox-qa-starter-status",
                "inbox-qa-starter-catalog"
            ]
        );
        assert!(runtime.find(REPLY).is_none());
        assert!(runtime.find(COMPOSER).is_none());

        runtime.update(|state, _| {
            state.apply_host_metrics(Ok(HostMetrics {
                memory_percent: Some(88.0),
                disk_percent: Some(97.0),
                ..HostMetrics::default()
            }));
        });
        runtime.frame(1.6);
        assert!(runtime.find(MEMORY).is_none());
        assert!(runtime.find(DISK).is_some());
        runtime.update(|state, _| {
            state.apply_host_metrics(Ok(HostMetrics {
                memory_percent: Some(55.0),
                disk_percent: Some(65.0),
                ..HostMetrics::default()
            }));
        });
        runtime.frame(1.7);
        assert!(runtime.find(DISK).is_none());
        assert!(runtime.find(RESOURCES).is_some());
        assert!(runtime.state.inbox_qa.draft.text.is_empty());
        assert!(runtime.state.inbox_qa.pending.is_none());

        press_question_link(&mut runtime, NOTICES, 1.75);
        let pending = runtime.state.inbox_qa.pending.as_ref().unwrap();
        assert_eq!(pending.request.question, NOTIFICATIONS_QUESTION);
        assert_eq!(pending.request.thread, Some(QaThreadScope::General));
        assert!(pending.request.source.is_none());
        assert!(runtime.find(COMPOSER).is_none());
        assert!(runtime.find(STARTER_QUESTIONS).is_none());

        let mut answer = turn(QaTurnState::Answered, 3);
        answer.thread = Some(QaThreadScope::General);
        runtime.update(|state, _| {
            state.inbox_qa.pending = None;
            state.inbox_qa.adopt(Some(answer));
        });
        runtime.frame(2.0);
        assert!(runtime.find(REPLY).is_some());
        assert!(runtime.find(STARTER_QUESTIONS).is_none());

        let scope = QaThreadScope::Source {
            source: ChatSourceReference::new(ChatSourceKind::Readiness, "actor_search".into())
                .unwrap(),
        };
        runtime.update(|state, _| {
            let entry = QaThread::new(scope.clone(), "Actor search".into(), 1);
            state.seed_inbox_threads_fixture(vec![entry], Vec::new(), scope);
        });
        runtime.frame(2.25);
        assert!(runtime.find(STARTER_QUESTIONS).is_none());
    }

    #[test]
    fn assistant_only_messages_are_horizontally_centered() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            for (request, question) in [
                ("goto-thread-fixture-request", "How far along is it?"),
                ("fixture-no-question", " "),
            ] {
                let mut answered = turn(QaTurnState::Answered, 3);
                answered.request_id = request.into();
                answered.question = question.into();
                let runtime = qa_drawer(size, Some(answered));
                assert!(runtime.find(QUESTION_ROW).is_none());
                let (row, _) = runtime.presented(ANSWER_ROW).unwrap();
                let (reply, _) = runtime.presented(REPLY).unwrap();
                assert!(reply[2] < row[2]);
                assert!((reply[0] + reply[2] * 0.5 - row[0] - row[2] * 0.5).abs() < 0.5);
            }
        }
    }

    #[test]
    fn transcript_centers_execution_and_keeps_long_drafts_scrollable() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime = active_drawer(size);
            let (viewport, _) = runtime.presented(crate::inbox::SCROLL).unwrap();
            let (context, _) = runtime.presented(CONTEXT_DIAL).unwrap();
            let (status, _) = runtime.presented(execution::EXECUTION).unwrap();
            let (question, _) = runtime.presented(QUESTION_ROW).unwrap();
            assert!((status[0] + status[2] * 0.5 - viewport[0] - viewport[2] * 0.5).abs() < 0.5);
            assert!(question[1] + question[3] <= status[1]);
            let centered_top = viewport[1] + (viewport[3] - status[3]) * 0.5;
            let below_question = question[1] + question[3] + 1.0;
            assert!(
                (status[1] - centered_top.max(below_question)).abs() < 0.5,
                "status {status:?} should be centered in {viewport:?} without covering {question:?}"
            );

            runtime.update(|state, tx| {
                let mut running = turn(QaTurnState::Running, 2);
                running.stage = Some(QaTurnStage::Writing);
                running.provisional_reply =
                    Some("The search service is still warming up. ".repeat(75));
                state.inbox_qa.adopt(Some(running));
                tx.scroll_to_y(crate::inbox::SCROLL, 0.0);
            });
            runtime.frame(1.0);
            let (question, _) = runtime.presented(QUESTION_ROW).unwrap();
            assert!((question[1] - viewport[1] - 12.0).abs() < 0.5);
            assert_eq!(runtime.scroll_at_bottom(crate::inbox::SCROLL), Some(false));
            assert_eq!(runtime.presented(CONTEXT_DIAL).unwrap().0, context);
        }
    }

    #[test]
    fn assistant_tab_and_popout_center_the_same_execution_view() {
        for (size, popout) in [((640.0, 480.0), false), ((1440.0, 800.0), true)] {
            let mut thinking = turn(QaTurnState::Running, 1);
            thinking.stage = Some(QaTurnStage::Thinking);
            let mut runtime = qa_drawer(size, Some(thinking));
            attach_ready_fixture_source(&mut runtime);
            press_disclosure(&mut runtime, "inbox-tab-assistant", 1.0);
            if popout {
                press_disclosure(&mut runtime, inbox::WORKSTATION_QA_TRIGGER, 1.5);
            }
            runtime.frame(2.0);
            let tree = runtime.accessibility_json();
            assert_eq!(accessibility_nodes_with_key(&tree, execution::EXECUTION), 1);
            assert!(tree.to_string().contains("Thinking, In progress"));
            let (viewport, _) = runtime.presented(inbox::SCROLL).unwrap();
            let (timeline, _) = runtime.presented(execution::EXECUTION).unwrap();
            let (question, _) = runtime.presented(QUESTION_ROW).unwrap();
            let (composer, _) = runtime.presented(COMPOSER).unwrap();
            assert!(
                (timeline[0] + timeline[2] * 0.5 - viewport[0] - viewport[2] * 0.5).abs() < 0.5
            );
            assert!(
                (timeline[1] + timeline[3] * 0.5 - viewport[1] - viewport[3] * 0.5).abs() < 0.5
            );
            assert!(question[1] + question[3] <= timeline[1]);
            assert!(viewport[1] + viewport[3] <= composer[1]);
        }
    }

    #[test]
    fn transcript_keeps_evidence_actions_together_above_the_composer() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            const ATTACH: &str = "inbox-qa-pin-source";
            const ATTACHED: &str = "inbox-qa-attached-source";
            const REMOVE: &str = "inbox-qa-clear-source";
            let mut runtime = qa_drawer(size, Some(turn(QaTurnState::Answered, 3)));
            runtime.update(|state, _| state.selected_readiness = Some("actor_search".into()));
            runtime.frame(1.0);

            let (toolbar, _) = runtime.presented(TRANSCRIPT_FOOTER).unwrap();
            let (scroll, _) = runtime.presented(crate::inbox::SCROLL).unwrap();
            let (composer, _) = runtime.presented("inbox-qa-footer").unwrap();
            let (sources, _) = runtime.presented(SOURCES_TOGGLE).unwrap();
            assert!(scroll[1] + scroll[3] <= toolbar[1] + 0.5);
            assert!(toolbar[1] + toolbar[3] <= composer[1] + 0.5);
            let (attach, _) = runtime.presented(ATTACH).unwrap();
            assert!(sources[0] + sources[2] <= attach[0]);
            assert!((attach[1] - sources[1]).abs() < 0.5);
            assert!((sources[0] - toolbar[0] - 12.0).abs() < 0.5);

            press_disclosure(&mut runtime, ATTACH, 1.25);
            let (attached, _) = runtime.presented(ATTACHED).unwrap();
            assert!(sources[0] + sources[2] <= attached[0]);
            let (attached_toolbar, _) = runtime.presented(TRANSCRIPT_FOOTER).unwrap();
            let (composer, _) = runtime.presented(COMPOSER).unwrap();
            assert_eq!(attached_toolbar[0], toolbar[0]);
            assert_eq!(attached_toolbar[2], toolbar[2]);
            assert!(attached_toolbar[1] + attached_toolbar[3] <= composer[1]);
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains("Attached evidence: Readiness: actor_search"));

            press_disclosure(&mut runtime, REMOVE, 1.5);
            assert!(runtime.find(ATTACHED).is_none());
            assert!(runtime.find(ATTACH).is_some());
            assert_eq!(runtime.presented(SOURCES_TOGGLE).unwrap().0, sources);
            assert!(runtime.find(COMPOSER).is_none());
            assert!(runtime
                .elements()
                .iter()
                .any(|element| { element.key.as_deref() == Some(ATTACH) && element.focused }));
        }
    }

    #[test]
    fn composer_includes_the_selected_readiness_check_for_one_submission() {
        let mut runtime = qa_drawer((640.0, 480.0), None);
        let key = "inbox-qa-pin-source";
        let clear_key = "inbox-qa-clear-source";
        assert!(runtime.find(key).is_none());

        runtime.update(|state, _| state.selected_readiness = Some("actor_search".into()));
        runtime.frame(1.0);
        assert!(runtime.find(key).is_some());
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Include readiness"));

        press_disclosure(&mut runtime, key, 1.25);
        assert!(runtime.find(clear_key).is_some());
        assert!(runtime.find("inbox-qa-attached-source").is_some());
        assert!(runtime.find("inbox-qa-generator-picker-trigger").is_none());
        runtime.update(|state, _| {
            let context = state.registration.context.as_ref().unwrap();
            let request = state
                .inbox_question_request(
                    "fixture-readiness-request".into(),
                    context,
                    "What happened with this readiness check?",
                )
                .unwrap();
            let source = request.source.as_ref().unwrap();
            assert_eq!(source.kind, ChatSourceKind::Readiness);
            assert_eq!(source.id, "actor_search");
            let turn = QaTurn::queued(
                "fixture-readiness-turn".into(),
                request.request_id.clone(),
                request.question.clone(),
            );
            state
                .inbox_qa
                .begin_submission(request.clone(), SubmissionOrigin::Composer);
            assert_eq!(state.inbox_qa.pending.as_ref().unwrap().request, request);
            assert!(state.inbox_qa.accept_pending(&turn).is_some());

            let follow_up = state
                .inbox_question_request(
                    "fixture-general-request".into(),
                    state.registration.context.as_ref().unwrap(),
                    "What is the capital of Japan?",
                )
                .unwrap();
            assert!(follow_up.source.is_none());
        });
        runtime.frame(1.75);
        assert!(runtime.find(clear_key).is_none());
        assert!(runtime.find(key).is_some());
    }

    #[test]
    fn legacy_shortcut_previews_its_source_while_waiting_and_submits_once_ready() {
        const JOB_ID: &str = "fixture-failed-job";
        const QUESTION: &str = "Did the indexing job finish?";
        const UNSENT: &str = "Question from before opening Explain";
        const CLEAR: &str = "inbox-qa-clear-source";
        for (size, origin, glyph) in [
            (
                (640.0, 480.0),
                ExplainOrigin::Job,
                "inbox-qa-explain-job-icon",
            ),
            (
                (1280.0, 800.0),
                ExplainOrigin::Notification,
                "inbox-qa-explain-inbox-icon",
            ),
        ] {
            let mut previous = turn(QaTurnState::Answered, 3);
            previous.reply = Some("Actor search was unavailable earlier. ".repeat(90));
            let mut runtime = qa_drawer(size, Some(previous));
            runtime.update(|state, tx| {
                state.inbox = crate::inbox::Inbox::default();
                state.fixture_show_triage_job_notice();
                state.inbox_qa.draft = TextEdit::new(UNSENT);
                state
                    .connection
                    .capabilities
                    .as_mut()
                    .unwrap()
                    .features
                    .push(QA_TRIAGE_FEATURE.into());
                tx.scroll_to_y(crate::inbox::SCROLL, 22.0);
            });
            runtime.frame(0.75);
            assert!(runtime.find(REPLY).is_some());
            assert!(runtime.find(CONTEXT_DIAL).is_some());
            let before = runtime.state.inbox_qa.reply_scroll_offset.get();
            assert!((before - 22.0).abs() < 1.0);

            let open = |runtime: &mut Runtime<State>, now| {
                runtime.update(|state, tx| {
                    let source = ChatSourceReference::new(ChatSourceKind::Job, JOB_ID.into())
                        .expect("fixture job reference");
                    state.explain_inbox_source(&source, "Fixture job", origin, tx);
                });
                runtime.frame(now);
            };
            runtime.update(|state, _| state.inbox_qa.resume = true);
            open(&mut runtime, 1.0);
            runtime.frame(0.25);
            assert_eq!(runtime.state.inbox_qa.draft.text, "");
            assert!(runtime.state.inbox_qa.draft.focused);
            assert!(runtime.state.inbox_qa.pending.is_none());
            assert!(runtime.find(glyph).is_some());
            assert!(runtime.find(TRANSCRIPT_TOGGLE).is_some());
            for key in [
                REPLY,
                CONTEXT_DIAL,
                TRANSCRIPT_FOOTER,
                "inbox-qa-attached-source",
            ] {
                assert!(runtime.find(key).is_none(), "{key} remained during Explain");
            }
            let tree = runtime.accessibility_json().to_string();
            assert!(tree.contains("Attached evidence: Job · Fixture job"));
            assert!(!tree.contains("Attached evidence: Job · Job failed"));
            assert!(runtime.find("inbox-filter").is_some());
            let scroll = runtime.presented(crate::inbox::SCROLL).unwrap().0;
            let avatar = runtime.presented("inbox-qa-explain-avatar").unwrap().0;
            let row = runtime.presented(EXPLAIN_SOURCE_ROW).unwrap().0;
            let mid_x = scroll[0] + scroll[2] / 2.0;
            assert!((avatar[0] + avatar[2] / 2.0 - mid_x).abs() < 1.0);
            assert!((row[0] + row[2] / 2.0 - mid_x).abs() < 1.0);
            assert!(avatar[1] + avatar[3] <= row[1]);
            assert!((avatar[1] + row[1] + row[3] - 2.0 * scroll[1] - scroll[3]).abs() < 2.0);
            assert!(avatar[1] >= scroll[1] - 0.5);
            assert!(row[1] + row[3] <= scroll[1] + scroll[3] + 0.5);
            let legacy = runtime
                .state
                .inbox_question_request(
                    "legacy-job-notice".into(),
                    runtime.state.registration.context.as_ref().unwrap(),
                    QUESTION,
                )
                .unwrap();
            assert!(!legacy.job_notification);

            runtime.key(KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            });
            runtime.frame(0.25);
            assert!(
                runtime.find(EXPLAIN_PREVIEW).is_some(),
                "an empty send hid Explain"
            );
            let type_question = |runtime: &mut Runtime<State>| {
                runtime.key(KeyEvent {
                    key: Key::Text(QUESTION.into()),
                    mods: Mods::default(),
                });
                runtime.frame(0.25);
                assert_eq!(runtime.state.inbox_qa.draft.text, QUESTION);
            };
            type_question(&mut runtime);
            press_disclosure(&mut runtime, CLEAR, 1.5);
            runtime.frame(0.25);
            assert!(runtime.find(EXPLAIN_PREVIEW).is_none());
            assert!(runtime.find(REPLY).is_some());
            assert!(runtime.find(CONTEXT_DIAL).is_some());
            assert!((runtime.state.inbox_qa.reply_scroll_offset.get() - before).abs() < 1.0);
            assert_eq!(runtime.state.inbox_qa.draft.text, QUESTION);
            assert!(runtime.state.inbox_qa.queued_explanation.is_none());

            runtime.update(|state, _| {
                state.inbox_qa.resume = false;
                state
                    .connection
                    .capabilities
                    .as_mut()
                    .unwrap()
                    .features
                    .push(QA_JOB_NOTIFICATION_LOGS_FEATURE.into());
            });
            open(&mut runtime, 2.0);
            runtime.frame(0.25);
            let request = &runtime
                .state
                .inbox_qa
                .pending
                .as_ref()
                .expect("dispatched request")
                .request;
            let source = request.source.as_ref().expect("retained job attachment");
            assert_eq!(request.source, legacy.source);
            assert_eq!(source.kind, ChatSourceKind::Job);
            assert_eq!(source.id, JOB_ID);
            let expected = match origin {
                ExplainOrigin::Job => "How far along is it?",
                ExplainOrigin::Analysis => {
                    unreachable!("this fixture covers legacy sources")
                }
                ExplainOrigin::Notification => "What happened with this job?",
            };
            assert_eq!(request.question, expected);
            assert_eq!(
                request.job_notification,
                matches!(origin, ExplainOrigin::Notification)
            );

            assert!(runtime.find(EXPLAIN_PREVIEW).is_none());
            assert!(runtime.find(QUESTION_ROW).is_some());
            assert!(runtime.find(ANSWER_ROW).is_some());
            let tree = runtime.accessibility_json().to_string();
            assert!(tree.contains(expected));
            assert!(tree.contains("Waiting for the backend to accept this question."));
            let follow_up = runtime
                .state
                .inbox_question_request(
                    "fixture-job-follow-up".into(),
                    runtime.state.registration.context.as_ref().unwrap(),
                    QUESTION,
                )
                .unwrap();
            assert!(follow_up.source.is_none());
            assert!(!follow_up.job_notification);
        }
    }

    #[test]
    fn disconnected_inbox_opens_guided_workstation_setup() {
        const ACTION: &str = "inbox-qa-settings";
        let mut runtime = active_drawer((640.0, 480.0));
        runtime.on_key = crate::app::spec().on_key;
        runtime.update(|state, _| {
            state.connection.status = crate::connection::ConnectionStatus::Disconnected;
        });
        runtime.frame(0.5);
        assert!(runtime.find("inbox-toggle").is_some());
        assert!(!runtime.state.inbox_available());
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some(ACTION)
                && element.label.as_deref() == Some("Workstation setup")
        }));
        press_disclosure(&mut runtime, ACTION, 0.5);
        assert!(runtime.state.startup.active());
        assert!(!runtime.state.connection_setup_active());
        assert!(!runtime.state.settings_open);
        assert!(!runtime.state.inbox.open);
        assert!(runtime.find("startup-folder-grid").is_some());
        assert!(runtime.find("startup-distributed").is_some());
        assert!(runtime
            .elements()
            .iter()
            .any(|element| { element.key.as_deref() == Some("startup-local") && element.focused }));
        runtime.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.6);
        assert!(!runtime.state.startup.active());
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some(crate::views::WORKSTATION_FOLDER_TOGGLE)
                && element.focused
                && element.rect == element.visible
        }));
    }

    #[test]
    fn computer_assistant_switch_reports_checked_and_pending_states() {
        let assert_switch = |runtime: &Runtime<State>, checked, disabled| {
            let tree = runtime.accessibility_json();
            let switch = accessibility_node_with_key(&tree, SETTINGS_CONTROL)
                .expect("Assistant switch in Computer settings");
            assert_eq!(switch["role"], "switch");
            assert_eq!(switch["name"], "Assistant");
            let states = switch["states"].as_array().expect("switch state");
            assert!(states
                .iter()
                .any(|state| state == if checked { "checked" } else { "unchecked" }));
            assert_eq!(states.iter().any(|state| state == "disabled"), disabled);
        };
        let mut runtime = active_drawer((640.0, 480.0));
        runtime.update(|state, _| {
            state.inbox.close();
            state.open_workstation_settings();
            state.seed_inbox_qa_fixture(
                model_settings(QaGeneratorPreference::Gpt2Small, 2, 2),
                None,
            );
        });
        runtime.frame(1.0);
        assert!(runtime.find(SETTINGS_CONTROL).is_none());
        press_disclosure(&mut runtime, "settings-category-resources", 1.5);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains(r#""name":"Computer""#));
        assert!(!tree.contains("GPT-2"));
        assert_switch(&runtime, true, false);
        assert!(runtime.find("settings-category-assistant").is_none());
        assert!(!tree.contains("Platform qualification"));

        runtime.update(|state, _| {
            state
                .inbox_qa
                .apply_settings(QaSettings::new(false, QaPhase::Off, 3, 3, true), 2.5);
        });
        runtime.frame(2.5);
        assert_switch(&runtime, false, false);

        runtime.update(|state, _| state.inbox_qa.pending_inference = Some(true));
        runtime.frame(2.75);
        let elements = runtime.elements();
        assert!(elements.iter().any(|element| {
            element.key.as_deref() == Some(SETTINGS_STATUS)
                && element.label.as_deref() == Some("Starting")
        }));
        assert_switch(&runtime, true, true);

        runtime.update(|state, _| {
            state.inbox_qa.pending_inference = None;
            state
                .inbox_qa
                .apply_settings(QaSettings::new(false, QaPhase::Off, 4, 4, false), 2.9);
        });
        runtime.frame(2.9);
        assert!(runtime.find(SETTINGS_CONTROL).is_none());

        runtime.update(|state, _| {
            state.backend_kind = BackendKind::Remote;
            state.settings_open = false;
            state.seed_inbox_qa_drawer_fixture();
            state.seed_inbox_qa_fixture(
                QaSettings::new(true, QaPhase::Ready, 1, 1, true),
                Some(turn(QaTurnState::Answered, 3)),
            );
        });
        runtime.frame(3.0);
        assert!(runtime.find("inbox-group-connection-toggle").is_some());
        assert!(runtime.find("inbox-qa-footer").is_none());
        assert!(runtime.find("inbox-qa-exchange").is_none());
    }

    fn model_settings(
        generator: QaGeneratorPreference,
        revision: u64,
        generation: u64,
    ) -> QaSettings {
        let mut settings = QaSettings::new(true, QaPhase::Ready, revision, generation, true);
        settings.model_target = generator.explicit_target().unwrap_or_default();
        settings.generator = Some(QaGeneratorSettings::new(
            generator,
            Some(settings.model_target),
            QaPhase::Ready,
            None,
        ));
        settings
    }

    #[test]
    fn strict_assistant_accepts_the_ready_gpt2_worker_with_a_legacy_flan_preference() {
        let mut runtime = qa_drawer((640.0, 480.0), None);
        runtime.update(|state, _| {
            let mut settings = model_settings(QaGeneratorPreference::Gpt2Small, 2, 1);
            settings.generator.as_mut().unwrap().preference = QaGeneratorPreference::FlanT5Small;
            settings.supports_next_routes = true;
            state.inbox_qa.apply_settings(settings, 0.75);
        });
        runtime.frame(0.75);
        assert!(runtime.state.can_send_inbox_qa());
        assert!(runtime.find(COMPOSER).is_none());
    }

    #[test]
    fn unavailable_generator_disables_chat_without_hiding_stop_or_retained_exchanges() {
        let mut runtime = active_drawer((640.0, 480.0));
        let ready_settings = model_settings(QaGeneratorPreference::Gpt2Small, 3, 1);
        runtime.update(move |state, tx| {
            let capabilities = state.connection.capabilities.as_mut().unwrap();
            capabilities.features.extend([
                QA_MODEL_SETTINGS_FEATURE.to_owned(),
                QA_TRIAGE_FEATURE.to_owned(),
            ]);
            let mut unavailable = ready_settings;
            unavailable.revision = 2;
            unavailable.generator.as_mut().unwrap().effective = Some(QaModelTarget::FlanT5Small);
            state.inbox_qa.apply_settings(unavailable, 0.75);
            let mut earlier = turn(QaTurnState::Answered, 3);
            earlier.turn_id = "earlier-turn".into();
            earlier.request_id = "earlier-request".into();
            earlier.question = "Which earlier check finished?".into();
            state.seed_inbox_qa_history_fixture(vec![earlier]);
            state.inbox_qa.draft = TextEdit::new("Unsent follow-up");
            tx.focus(COMPOSER, true);
        });
        attach_ready_fixture_source(&mut runtime);
        runtime.frame(0.75);
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("The selected Assistant generator is unavailable"));
        assert!(!runtime.state.can_send_inbox_qa());
        assert!(runtime.find("inbox-qa-send").is_none());
        let elements = runtime.elements();
        assert!(elements.iter().any(|element| {
            element.key.as_deref() == Some("inbox-qa-stop") && element.focusable
        }));
        assert!(elements
            .iter()
            .any(|element| { element.key.as_deref() == Some(COMPOSER) && !element.focusable }));
        assert!(!runtime.accessibility_action(
            COMPOSER,
            rune::accesskit::Action::SetValue,
            Some(rune::accesskit::ActionData::Value("Blocked edit".into())),
        ));
        assert_eq!(runtime.state.inbox_qa.draft.text, "Unsent follow-up");

        runtime.update(|state, _| state.inbox_qa.adopt(Some(turn(QaTurnState::Answered, 3))));
        runtime.frame(1.0);
        assert!(runtime
            .elements()
            .iter()
            .any(|element| { element.key.as_deref() == Some(COMPOSER) && !element.focusable }));
        press_disclosure(&mut runtime, HISTORY_PREVIOUS, 1.25);
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Which earlier check finished?"));

        runtime.update(move |state, _| state.inbox_qa.apply_settings(ready_settings, 2.0));
        runtime.frame(2.0);
        assert!(runtime.state.can_send_inbox_qa());
        assert_eq!(runtime.state.inbox_qa.draft.text, "Unsent follow-up");
        assert!(runtime.find(COMPOSER).is_some());
        assert!(runtime.find("inbox-qa-generator-picker-trigger").is_none());
        assert!(runtime.find(execution::EXECUTION).is_none());
        assert!(runtime.find(HISTORY_NEXT).is_some());
    }

    #[test]
    fn initial_inference_read_uses_an_accessible_placeholder_and_exposes_failure() {
        let mut runtime = qa_drawer((640.0, 480.0), None);
        runtime.update(|state, _| {
            state.inbox_qa.settings_loaded = false;
            state.inbox_qa.status = None;
        });
        runtime.frame(1.0);
        let placeholder = runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("inbox-qa-inference-loading"))
            .expect("initial inference loading status");
        assert_eq!(placeholder.role, "status");
        assert_eq!(
            placeholder.label.as_deref(),
            Some("Checking backend inference")
        );
        assert!(placeholder.text.is_none());
        assert!(!runtime.elements().iter().any(|element| {
            element.path.starts_with(&placeholder.path)
                && element.key.as_deref() == Some("skeleton-shimmer")
        }));

        runtime.update(|state, _| {
            state.inbox_qa.status = Some(QaStatus::Settings("Could not check backend inference."));
        });
        runtime.frame(1.25);
        assert!(runtime.find("inbox-qa-inference-loading").is_none());
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Could not check backend inference."));
    }

    #[test]
    fn inbox_bell_returns_focus_and_home_keeps_its_readiness_checks() {
        const SHORTCUT: &str = "inbox-toggle";
        let mut runtime = active_drawer((640.0, 480.0));
        runtime.update(|state, _| state.inbox.close());
        runtime.frame(1.0);
        assert!(runtime.find("workstation-open-assistant").is_none());

        press_disclosure(&mut runtime, SHORTCUT, 1.5);
        assert!(runtime.find("inbox-layer").is_some());
        assert!(runtime.find("inbox-filter").is_some());
        runtime.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        runtime.frame(2.0);
        assert!(runtime.find("inbox-layer").is_none());
        assert!(runtime
            .elements()
            .iter()
            .any(|element| element.key.as_deref() == Some(SHORTCUT) && element.focused));

        runtime.update(|state, _| {
            state
                .inbox_qa
                .apply_settings(QaSettings::new(false, QaPhase::Off, 2, 2, true), 2.5);
        });
        runtime.frame(2.5);
        assert!(runtime.find(SHORTCUT).is_some());
        assert!(runtime.find("workstation-health").is_none());
        assert!(runtime.find("today-health-details").is_some());
        assert!(runtime
            .find(crate::views::WORKSTATION_FOLDER_TOGGLE)
            .is_some());
        assert!(runtime.find("workstation-status-actions").is_none());
        press_disclosure(&mut runtime, crate::views::WORKSTATION_FOLDER_TOGGLE, 2.75);
        assert!(runtime.find("workstation-status-actions").is_some());
        assert!(runtime.find(crate::views::CONNECT_EMBEDDED).is_some());
        assert!(runtime.find(crate::views::CONNECT_DISTRIBUTED).is_some());
    }

    #[test]
    fn provisional_text_recovers_in_one_bubble_and_yields_to_the_canonical_turn() {
        let mut runtime = active_drawer((640.0, 480.0));
        let draft = "Provisional model draft";
        runtime.update(move |state, _| {
            let mut running = turn(QaTurnState::Running, 1);
            running.cursor = 2;
            running.stage = Some(QaTurnStage::Writing);
            running.provisional_reply = Some(draft.into());
            state.inbox_qa.adopt(Some(running));
        });
        runtime.frame(1.0);
        let tree = runtime.accessibility_json();
        assert_eq!(accessibility_nodes_with_key(&tree, REPLY), 1);
        let rendered = tree.to_string();
        assert!(rendered.contains(draft));
        assert!(rendered.contains("Draft · unverified"));
        assert!(rendered.contains("Writing, In progress"));
        assert!(runtime.find("inbox-qa-stop").is_some());

        runtime.update(move |state, _| {
            let mut recovered = turn(QaTurnState::Running, 1);
            recovered.cursor = 4;
            recovered.stage = Some(QaTurnStage::Writing);
            recovered.provisional_reply = Some(format!("{draft} from a recovered page"));
            state.inbox_qa.adopt(Some(recovered));
        });
        runtime.frame(1.25);
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("from a recovered page"));

        runtime.update(|state, _| {
            let mut answer = turn(QaTurnState::Answered, 5);
            answer.reply = Some(FINDING.into());
            state.inbox_qa.adopt(Some(answer));
        });
        runtime.frame(1.5);
        let tree = runtime.accessibility_json();
        assert_eq!(accessibility_nodes_with_key(&tree, REPLY), 1);
        let rendered = tree.to_string();
        assert!(rendered.contains(FINDING));
        assert!(!rendered.contains(draft));
        assert!(!rendered.contains("Draft · unverified"));
        assert!(runtime.find(SOURCES_TOGGLE).is_some());
        assert!(runtime.find("inbox-qa-stop").is_none());
    }

    #[test]
    fn context_dial_uses_the_response_usage_and_distinguishes_bypass_from_unknown() {
        const ANSWER_HEADER: &str = "chat-message-inbox-qa-answer-header";
        const ANSWER_TIME: &str = "chat-message-inbox-qa-answer-time";
        let mut runtime = active_drawer((640.0, 480.0));
        let assert_unknown = |runtime: &Runtime<State>| {
            let tree = runtime.accessibility_json();
            assert_eq!(accessibility_nodes_with_key(&tree, CONTEXT_DIAL), 1);
            let rendered = tree.to_string();
            assert!(rendered.contains("Model context window, usage unavailable"));
            assert!(!rendered.contains("model bypassed"));
            assert!(runtime.find(RESPONSE_TIME).is_none());
            assert!(runtime.find(PREVIOUS_EXCHANGE_USED).is_none());
        };
        assert_unknown(&runtime);

        runtime.update(|state, _| {
            state
                .connection
                .capabilities
                .as_mut()
                .unwrap()
                .features
                .push(QA_TRIAGE_FEATURE.into());
            let mut modeled = turn(QaTurnState::Answered, 2);
            modeled.reply = Some(format!("Here are the current checks. {FINDING}"));
            modeled.notice = Some(QaTurnNotice::Greeting);
            modeled.conversation = Some(QaConversationReply::Help);
            modeled.completed_at = Some(1_767_225_665);
            modeled.response_time_ms = Some(1_240);
            modeled.used_previous_exchange = true;
            modeled.context = Some(QaContextUsage::new(
                QaModelTarget::FlanT5Small.input_tokens(),
                448,
                1,
            ));
            state.inbox_qa.adopt(Some(modeled));
        });
        runtime.frame(1.0);
        let tree = runtime.accessibility_json();
        assert_eq!(accessibility_nodes_with_key(&tree, REPLY), 1);
        assert_eq!(accessibility_nodes_with_key(&tree, CONTEXT_DIAL), 1);
        let rendered = tree.to_string();
        assert!(rendered.contains("Here are the current checks."));
        assert!(rendered.contains(FINDING));
        assert!(!rendered.contains("How can I help?"));
        assert!(!rendered.contains("Select a job to ask about its status"));
        assert!(runtime.find(SOURCES_TOGGLE).is_some());
        assert!(runtime.find(FIXTURE_CITATION).is_none());
        assert!(rendered.contains("Assistant message"));
        assert!(rendered.contains("448 of 512 tokens, 88% peak usage"));
        assert!(rendered.contains("Used previous exchange"));
        assert!(rendered.contains("Response time 1.2 s"));
        let elements = runtime.elements();
        for text in ["448/512", "1.2 s", "You"] {
            assert!(elements
                .iter()
                .any(|element| !element.exiting && element.text.as_deref() == Some(text)));
        }
        let (header, _) = runtime.presented(ANSWER_HEADER).unwrap();
        let (timestamp, _) = runtime.presented(ANSWER_TIME).unwrap();
        let (duration, _) = runtime.presented(RESPONSE_TIME).unwrap();
        assert!(timestamp[0] >= header[0] - 0.5);
        assert!(timestamp[0] + timestamp[2] < duration[0]);
        assert!(timestamp[1] >= header[1] - 0.5);
        assert!(timestamp[1] + timestamp[3] <= header[1] + header[3] + 0.5);
        assert!((duration[0] + duration[2] - header[0] - header[2]).abs() < 0.5);
        assert!((duration[1] + duration[3] * 0.5 - timestamp[1] - timestamp[3] * 0.5).abs() < 0.5);
        assert!(duration[1] >= header[1] && duration[1] + duration[3] <= header[1] + header[3]);
        assert!(!elements.iter().any(|element| {
            element.text.as_deref() == Some("Assistant")
                && element.rect[0] >= header[0]
                && element.rect[0] < header[0] + header[2]
                && element.rect[1] >= header[1]
                && element.rect[1] < header[1] + header[3]
        }));
        let (transcript_header, _) = runtime.presented(TRANSCRIPT_HEADER).unwrap();
        let (scroll, _) = runtime.presented(crate::inbox::SCROLL).unwrap();
        let (divider, _) = runtime.presented("inbox-chat-divider").unwrap();
        let (context, _) = runtime.presented(CONTEXT_DIAL).unwrap();
        let (previous, _) = runtime.presented(PREVIOUS_EXCHANGE_USED).unwrap();
        let percentage = elements
            .iter()
            .find(|element| !element.exiting && element.text.as_deref() == Some("88%"))
            .expect("context percentage is visible");
        assert!((percentage.rect[0] - context[0]).abs() < 1.0);
        assert!(transcript_header[1] >= divider[1] + divider[3] - 0.5);
        assert!(transcript_header[1] + transcript_header[3] <= scroll[1] + 0.5);
        assert!(previous[1] >= transcript_header[1]);
        assert!(previous[1] + previous[3] <= transcript_header[1] + transcript_header[3]);
        let (toolbar, _) = runtime.presented(TRANSCRIPT_FOOTER).unwrap();
        let (composer, _) = runtime.presented("inbox-qa-footer").unwrap();
        assert!((context[0] + context[2] - toolbar[0] - toolbar[2] + 12.0).abs() < 0.5);
        assert!(context[1] >= toolbar[1] && context[1] + context[3] <= toolbar[1] + toolbar[3]);
        assert!(toolbar[1] >= scroll[1] + scroll[3] - 0.5);
        assert!(toolbar[1] + toolbar[3] <= composer[1] + 0.5);

        runtime.update(|state, _| {
            state.inbox_qa.latest.as_mut().unwrap().context = Some(QaContextUsage::new(
                QaModelTarget::Gpt2Small.input_tokens(),
                640,
                1,
            ));
        });
        runtime.frame(1.25);
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("640 of 896 tokens, 71% peak usage"));

        runtime.update(|state, _| {
            let mut direct = turn(QaTurnState::Answered, 2);
            direct.reply = None;
            direct.turn_id = "fixture-direct".into();
            direct.request_id = "fixture-direct-request".into();
            direct.context = Some(QaContextUsage::new(
                QaModelTarget::FlanT5Base.input_tokens(),
                0,
                0,
            ));
            state.inbox_qa.adopt(Some(direct));
        });
        runtime.frame(1.5);
        let rendered = runtime.accessibility_json().to_string();
        assert!(rendered.contains("0 of 512 tokens, 0%, model bypassed"));
        assert!(!rendered.contains("448 of 512 tokens"));
        assert!(runtime.find(RESPONSE_TIME).is_none());
        assert!(runtime.find(PREVIOUS_EXCHANGE_USED).is_none());

        runtime.update(|state, _| {
            let mut stopped = turn(QaTurnState::Canceled, 3);
            stopped.turn_id = "fixture-stopped".into();
            stopped.request_id = "fixture-stopped-request".into();
            state.inbox_qa.adopt(Some(stopped));
        });
        runtime.frame(2.0);
        assert_unknown(&runtime);
    }

    #[test]
    fn qa_drawer_pins_composer_and_updates_one_answer_at_both_window_sizes() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime = active_drawer(size);
            let (drawer, _) = runtime.presented("inbox-body").unwrap();
            let (scroll, _) = runtime.presented(crate::inbox::SCROLL).unwrap();
            let (footer, _) = runtime.presented("inbox-qa-footer").unwrap();
            assert!(scroll[1] + scroll[3] <= footer[1] + 0.5);
            assert!((footer[1] + footer[3] - drawer[1] - drawer[3]).abs() < 1.5);
            let (notifications, _) = runtime
                .presented(crate::inbox::NOTIFICATIONS_SCROLL)
                .unwrap();
            let (divider, _) = runtime.presented("inbox-chat-divider").unwrap();
            assert!(notifications[3] > 0.0 && notifications[3] <= drawer[3] * 0.5);
            assert!(notifications[1] + notifications[3] <= divider[1] + 0.5);
            assert!(divider[2] > 0.0 && divider[3] > 0.0);
            assert!(divider[1] + divider[3] <= scroll[1] + 0.5);
            assert!(runtime.find("inbox-qa-stop").is_some());
            assert!(runtime.find(SOURCES_TOGGLE).is_none());
            let unread = runtime.state.inbox.unread();

            runtime.update(|state, _| {
                let mut running = turn(QaTurnState::Running, 2);
                let memory = "Workstation memory usage is 42%.";
                running.findings.push(QaFinding::new(
                    ChatSourceReference::new(ChatSourceKind::HostMetric, "memory".into()).unwrap(),
                    "Memory usage".into(),
                    memory.into(),
                    0,
                    memory.len() as u32,
                    "2026-01-01T00:00:01Z".into(),
                ));
                state.inbox_qa.adopt(Some(running));
            });
            runtime.frame(1.0);
            assert!(runtime.find(FIXTURE_CITATION).is_none());
            let elements = runtime.elements();
            let toggle = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(SOURCES_TOGGLE))
                .expect("Sources button for the cited findings");
            assert_eq!(toggle.role, "button");
            assert_eq!(toggle.label.as_deref(), Some("Sources (2)"));
            assert_eq!(toggle.expanded, None);
            let (toolbar, _) = runtime.presented(TRANSCRIPT_FOOTER).unwrap();
            assert!((toggle.rect[0] - toolbar[0] - 12.0).abs() < 0.5);
            assert!(toggle.visible == toggle.rect);
            assert!(toggle.rect[1] >= scroll[1] + scroll[3] - 0.5);
            let glyph_path = format!("{}/icon", toggle.path);
            let glyph = elements
                .iter()
                .find(|el| el.path == glyph_path)
                .expect("Sources icon");
            let caption = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(SOURCES_CAPTION))
                .expect("visible Sources caption");
            assert_eq!(caption.text.as_deref(), Some("Sources"));
            assert_eq!(caption.visible, caption.rect);
            assert!(glyph.rect[0] + glyph.rect[2] <= caption.rect[0]);
            assert!(caption.rect[0] + caption.rect[2] <= toggle.rect[0] + toggle.rect[2] + 0.5);
            assert!(!runtime.accessibility_json().to_string().contains(FINDING));
            let (exchange, _) = runtime.presented("inbox-qa-exchange").unwrap();
            assert_eq!(
                runtime
                    .presented(crate::inbox::NOTIFICATIONS_SCROLL)
                    .unwrap()
                    .0,
                notifications,
            );

            press_disclosure(&mut runtime, SOURCES_TOGGLE, 1.25);
            let elements = runtime.elements();
            assert!(runtime.find(SOURCES_TOGGLE).is_none());
            let back = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(SOURCES_BACK))
                .expect("Back to reply button");
            assert!(back.focused && back.visible == back.rect);
            assert!(runtime.find(FIXTURE_CITATION).is_some());
            let (sources, _) = runtime.presented(SOURCES_CONTENT).unwrap();
            assert!((sources[0] - exchange[0]).abs() < 0.5);
            assert!((sources[2] - exchange[2]).abs() < 0.5);
            assert!(elements.iter().any(|element| {
                element.key.as_deref() == Some("inbox-qa-source-finding-fixture-turn-0")
                    && element.text.as_deref() == Some(FINDING)
            }));
            for group in ["Readiness", "Host metric"] {
                assert!(runtime
                    .find(&format!("inbox-qa-sources-group-{group}"))
                    .is_some());
            }
            let rendered = runtime.accessibility_json().to_string();
            assert!(rendered.contains("Observed 2026-01-01T00:00:00Z"));
            assert!(rendered.contains("Workstation memory usage is 42%."));

            runtime.update(|state, _| {
                state.inbox_qa.adopt(Some(turn(QaTurnState::Canceled, 3)));
            });
            runtime.frame(1.75);
            assert!(runtime.find("inbox-qa-stop").is_none());
            assert!(runtime.find(FIXTURE_CITATION).is_some());
            assert!(runtime.find(REPLY).is_none());
            assert_eq!(runtime.state.inbox.unread(), unread);

            runtime.key(KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            });
            runtime.frame(2.0);
            assert!(runtime.state.inbox.open);
            assert!(runtime.find(FIXTURE_CITATION).is_none());
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(SOURCES_TOGGLE) && element.focused
            }));
            let tree = runtime.accessibility_json();
            assert_eq!(accessibility_nodes_with_key(&tree, execution::EXECUTION), 1);
            let rendered = tree.to_string();
            assert!(!rendered.contains("Assistant message"));
            assert!(rendered.contains("Phase unavailable"));
            assert!(rendered.contains("live-polite"));
            assert!(rendered.contains("Reply stopped"));
            assert_eq!(runtime.state.inbox.unread(), unread);

            press_disclosure(&mut runtime, SOURCES_TOGGLE, 2.5);
            assert!(runtime.find(FIXTURE_CITATION).is_some());
            runtime.update(|state, _| {
                let mut next = turn(QaTurnState::Answered, 2);
                next.reply = None;
                next.turn_id = "fixture-next-turn".into();
                next.request_id = "fixture-next-request".into();
                state.inbox_qa.adopt(Some(next));
            });
            runtime.frame(3.0);
            assert!(runtime.find(SOURCES_TOGGLE).is_some());
            let next_citation = "chat-citation-fixture-next-turn-0";
            assert!(runtime.find(next_citation).is_none());
            press_disclosure(&mut runtime, SOURCES_TOGGLE, 3.1);
            assert!(runtime.find(next_citation).is_some());
            assert!(runtime.find(FIXTURE_CITATION).is_none());
            let rendered = runtime.accessibility_json().to_string();
            assert!(rendered.contains(FINDING));
            assert!(!rendered.contains("Assistant message"));

            runtime.update(|state, _| {
                state
                    .inbox_qa
                    .apply_settings(QaSettings::new(false, QaPhase::Off, 2, 2, false), 3.5);
            });
            runtime.frame(3.5);
            assert!(runtime.find(COMPOSER).is_none());
            assert!(runtime.find(REPLY).is_none());
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains(OPERATOR_NUDGE));
            assert_eq!(runtime.state.inbox.unread(), unread);
        }
    }

    #[test]
    fn transcript_arrows_browse_retained_turns_without_changing_the_live_exchange() {
        const OLDER_QUESTION: &str = "Which earlier check finished?";
        const OLDER_CITATION: &str = "chat-citation-older-turn-0";
        const OLDEST_QUESTION: &str = "Which check was first?";
        const QUESTION_TIME: &str = "chat-message-inbox-qa-question-time";
        const ANSWER_TIME: &str = "chat-message-inbox-qa-answer-time";
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime = active_drawer(size);
            let mut older = turn(QaTurnState::Answered, 3);
            older.turn_id = "older-turn".into();
            older.request_id = "older-request".into();
            older.question = OLDER_QUESTION.into();
            older.accepted_at = Some(1_767_225_600);
            older.completed_at = Some(1_767_225_665);
            older.response_time_ms = Some(65_000);
            older.used_previous_exchange = true;
            older.context = Some(QaContextUsage::new(512, 0, 0));
            let older_times = [
                (
                    QUESTION_TIME,
                    local_message_time(older.accepted_at).unwrap(),
                ),
                (ANSWER_TIME, local_message_time(older.completed_at).unwrap()),
            ];
            let mut oldest = turn(QaTurnState::Answered, 3);
            oldest.turn_id = "oldest-turn".into();
            oldest.request_id = "oldest-request".into();
            oldest.question = OLDEST_QUESTION.into();
            runtime.update(move |state, tx| {
                let mut live = turn(QaTurnState::Running, 1);
                live.provisional_reply =
                    Some("The search service is still warming up. ".repeat(75));
                state.inbox_qa.adopt(Some(live));
                state.seed_inbox_qa_history_fixture(vec![
                    turn(QaTurnState::Running, 1),
                    older.clone(),
                    older,
                    oldest,
                ]);
                state.inbox_qa.draft = TextEdit::new("Unsent follow-up");
                tx.scroll_to_y(crate::inbox::SCROLL, 0.0);
            });
            runtime.frame(0.75);
            assert!(runtime.find(HISTORY_NEXT).is_none());
            assert!(runtime.find(ANSWER_TIME).is_none());
            assert!(runtime.find(RESPONSE_TIME).is_none());
            assert!(runtime.find(PREVIOUS_EXCHANGE_USED).is_none());
            assert_eq!(
                accessibility_nodes_with_key(&runtime.accessibility_json(), HISTORY_NEXT),
                0
            );
            let (latest_rect, _) = runtime.presented("inbox-qa-turn-fixture-request").unwrap();
            assert_eq!(runtime.scroll_at_bottom(crate::inbox::SCROLL), Some(false));
            press_disclosure(&mut runtime, HISTORY_PREVIOUS, 0.75);
            assert_eq!(runtime.scroll_at_bottom(crate::inbox::SCROLL), Some(true));
            let tree = runtime.accessibility_json();
            assert!(tree.to_string().contains(OLDER_QUESTION));
            for (key, time) in older_times {
                assert!(runtime.find(key).is_some());
                assert!(time.ends_with(" AM") || time.ends_with(" PM"));
                let hour = time.split_once(':').unwrap().0.parse::<u8>().unwrap();
                assert!((1..=12).contains(&hour));
                assert!(tree.to_string().contains(&time));
            }
            assert!(runtime.find(RESPONSE_TIME).is_some());
            let rendered = tree.to_string();
            assert!(rendered.contains("1m 5s"));
            assert!(rendered.contains("0 of 512 tokens, 0%, model bypassed"));
            assert!(rendered.contains("Used previous exchange"));
            assert!(runtime.find("inbox-qa-stop").is_some());
            let (middle_rect, _) = runtime.presented("inbox-qa-turn-older-request").unwrap();
            let (navigation, _) = runtime.presented(HISTORY_NAVIGATION).unwrap();
            let (viewport, _) = runtime.presented(crate::inbox::SCROLL).unwrap();
            let (footer, _) = runtime.presented(TRANSCRIPT_FOOTER).unwrap();
            assert!((navigation[1] - viewport[1] - viewport[3]).abs() < 0.5);
            assert!((navigation[1] + navigation[3] - footer[1]).abs() < 0.5);
            let elements = runtime.elements();
            for (key, label) in [
                (HISTORY_PREVIOUS, "Previous exchange"),
                (HISTORY_NEXT, "Next exchange"),
            ] {
                let arrow = elements
                    .iter()
                    .find(|element| element.key.as_deref() == Some(key))
                    .expect("transcript control");
                assert_eq!(arrow.label.as_deref(), Some(label));
                assert!(arrow.focusable);
                let mid_y = navigation[1] + navigation[3] * 0.5;
                assert!((arrow.rect[1] + arrow.rect[3] * 0.5 - mid_y).abs() < 1.0);
            }
            let (previous, _) = runtime.presented(HISTORY_PREVIOUS).unwrap();
            let (next, _) = runtime.presented(HISTORY_NEXT).unwrap();
            assert!((previous[0] - navigation[0] - 12.0).abs() < 0.5);
            assert!((navigation[0] + navigation[2] - next[0] - next[2] - 12.0).abs() < 0.5);
            assert!((latest_rect[0] - middle_rect[0]).abs() < 1.0);
            assert!((latest_rect[2] - middle_rect[2]).abs() < 1.0);

            press_disclosure(&mut runtime, HISTORY_PREVIOUS, 1.1);
            let tree = runtime.accessibility_json();
            assert!(tree.to_string().contains(OLDEST_QUESTION));
            assert!(runtime.find(HISTORY_PREVIOUS).is_none());
            assert_eq!(accessibility_nodes_with_key(&tree, HISTORY_PREVIOUS), 0);
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(HISTORY_NEXT) && element.focused
            }));
            press_disclosure(&mut runtime, HISTORY_NEXT, 1.5);
            press_disclosure(&mut runtime, SOURCES_TOGGLE, 1.9);
            assert!(runtime.find(OLDER_CITATION).is_some());
            assert!(runtime.find(RESPONSE_TIME).is_none());
            assert!(runtime.find(HISTORY_NAVIGATION).is_none());

            runtime.update(|state, _| {
                state.inbox_qa.adopt(Some(turn(QaTurnState::Answered, 3)));
            });
            runtime.frame(2.5);
            assert!(runtime.find(OLDER_CITATION).is_some());
            assert!(runtime.find("inbox-qa-stop").is_none());
            press_disclosure(&mut runtime, SOURCES_BACK, 2.75);
            assert!(runtime.find(RESPONSE_TIME).is_some());
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains(OLDER_QUESTION));
            press_disclosure(&mut runtime, HISTORY_NEXT, 3.1);
            let tree = runtime.accessibility_json();
            assert!(!tree.to_string().contains(OLDER_QUESTION));
            assert!(runtime.find(OLDER_CITATION).is_none());
            assert!(runtime.find(RESPONSE_TIME).is_none());
            assert!(runtime.find(PREVIOUS_EXCHANGE_USED).is_none());
            assert_eq!(runtime.state.inbox_qa.draft.text, "Unsent follow-up");
            assert!(runtime.find(HISTORY_NEXT).is_none());
            assert_eq!(accessibility_nodes_with_key(&tree, HISTORY_NEXT), 0);
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(HISTORY_PREVIOUS) && element.focused
            }));
        }
    }

    #[test]
    fn history_reconciliation_removes_expired_turns_and_fences_a_detached_reply() {
        let mut runtime = qa_drawer((640.0, 480.0), Some(turn(QaTurnState::Answered, 3)));
        let mut older = turn(QaTurnState::Answered, 3);
        older.turn_id = "old-turn".into();
        older.request_id = "old-request".into();
        runtime.update(|state, _| {
            state.fixture = false;
            assert!(state.sync_inbox_qa_binding());
            state.fixture = true;
        });
        runtime.update(|state, tx| {
            state.seed_inbox_qa_history_fixture(vec![older.clone()]);
            state.browse_inbox_qa_history(HistoryDirection::Previous, tx);
            assert!(state.browsed_inbox_qa_turn().is_some());
            let ticket = Ticket {
                epoch: state.connection.epoch,
                origin_revision: state.origin_revision,
                request_revision: state.inbox_qa.request_revision,
            };
            state.receive_inbox_qa(
                ticket,
                Reply::History(Ok(vec![turn(QaTurnState::Answered, 3)])),
                tx,
            );
            assert!(state.browsed_inbox_qa_turn().is_none());
            assert!(!state.inbox_qa.can_browse(HistoryDirection::Previous));
            state.inbox_qa.detach();
            state.receive_inbox_qa(ticket, Reply::History(Ok(vec![older])), tx);
            assert!(state.inbox_qa.history.turns.is_empty());
        });
    }

    #[test]
    fn legacy_notice_flags_do_not_supply_assistant_message_text() {
        let mut runtime = active_drawer((640.0, 480.0));
        for (index, (notice, conversation, copy)) in [
            (QaTurnNotice::Greeting, None, "How can I help?"),
            (
                QaTurnNotice::OutOfScope,
                Some(QaConversationReply::Acknowledgement),
                "What else can I help with?",
            ),
            (
                QaTurnNotice::OutOfScope,
                Some(QaConversationReply::Help),
                "Select a job to ask about its status",
            ),
            (
                QaTurnNotice::OutOfScope,
                None,
                "What would you like to work through?",
            ),
            (
                QaTurnNotice::OutOfScope,
                Some(QaConversationReply::ContextNeeded),
                "select a related job, news cycle, or status check",
            ),
            (
                QaTurnNotice::OutOfScope,
                Some(QaConversationReply::FollowUpNeedsTopic),
                "What’s the current memory usage?",
            ),
            (
                QaTurnNotice::OutOfScope,
                Some(QaConversationReply::ChooseSubject),
                "Which should I check first?",
            ),
            (
                QaTurnNotice::OutOfScope,
                Some(QaConversationReply::RecallNeedsHistory),
                "then I can recap our recent exchange",
            ),
            (
                QaTurnNotice::ObservationUnavailable,
                None,
                "Try again in a moment.",
            ),
            (
                QaTurnNotice::ObservationUnavailable,
                Some(QaConversationReply::Unknown),
                "Try again in a moment.",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            runtime.update(move |state, _| {
                let mut reply = turn(QaTurnState::Answered, 1);
                reply.turn_id = format!("fixture-notice-{index}");
                reply.notice = Some(notice);
                reply.conversation = conversation;
                state.inbox_qa.adopt(Some(reply));
            });
            runtime.frame(1.0 + index as f64 / 4.0);
            let tree = runtime.accessibility_json().to_string();
            assert!(
                !tree.contains(copy),
                "legacy notice became a reply for {notice:?} {conversation:?}"
            );
            assert!(!tree.contains("Assistant message"));
            assert!(tree.contains("Reply unavailable"));
            assert!(runtime.find(REPLY).is_none());
            assert!(runtime.find(execution::EXECUTION).is_some());
            assert!(runtime.find(COMPOSER).is_none());
            assert!(runtime.find(SOURCES_TOGGLE).is_none());
        }
    }

    #[test]
    fn terminal_states_remain_visible_without_supplying_assistant_text() {
        let mut runtime = active_drawer((640.0, 480.0));
        for (index, (state, limitation, status)) in [
            (QaTurnState::Canceled, None, "Reply stopped"),
            (QaTurnState::Failed, None, "Reply interrupted"),
            (
                QaTurnState::InsufficientContext,
                None,
                "Verified answer unavailable",
            ),
            (
                QaTurnState::InsufficientContext,
                Some(QaTurnLimitation::CapabilityUnavailable),
                "Model capability unavailable",
            ),
            (
                QaTurnState::InsufficientContext,
                Some(QaTurnLimitation::QuestionTooLong),
                "Question exceeds the model context window",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            runtime.update(move |app, _| {
                let mut terminal = turn(state, 1);
                terminal.turn_id = format!("fixture-terminal-{index}");
                terminal.limitation = limitation;
                terminal.provisional_reply = Some("Superseded draft".into());
                app.inbox_qa.adopt(Some(terminal));
            });
            runtime.frame(1.0 + index as f64 / 4.0);
            let tree = runtime.accessibility_json().to_string();
            assert!(tree.contains(status), "{status}");
            assert!(tree.contains("Phase unavailable"));
            assert!(!tree.contains("Last observed"));
            assert!(!tree.contains("Assistant message"));
            assert!(!tree.contains("Superseded draft"));
            assert!(runtime.find(RETRY_QUESTION).is_none());
            assert!(runtime.find("inbox-qa-stop").is_none());
            assert!(runtime.find(COMPOSER).is_none());
        }
    }

    #[test]
    fn submitted_question_enters_once_and_execution_stays_mounted_during_streaming() {
        const TURN: &str = "inbox-qa-turn-fixture-queued";
        for reduced_motion in [false, true] {
            let mut runtime = active_drawer((1280.0, 800.0));
            runtime.update(move |state, _| {
                state
                    .accessibility
                    .fixture_override
                    .as_mut()
                    .unwrap()
                    .reduced_motion = reduced_motion;
            });
            runtime.frame(0.5);
            runtime.update(|state, tx| {
                let context = MutationContext::new(state.registration.context.as_ref().unwrap());
                let request = QaTurnRequest::new(
                    "fixture-queued".into(),
                    context,
                    "What is the current memory usage?".into(),
                    None,
                )
                .unwrap();
                state.inbox_qa.pending = Some(Pending::new(request, SubmissionOrigin::Composer));
                tx.scroll_to_y(crate::inbox::SCROLL, 0.0);
            });
            runtime.frame(0.0);
            let entering = runtime.presented(QUESTION_ROW).unwrap();
            runtime.frame(0.5);
            let settled = runtime.presented(QUESTION_ROW).unwrap();
            if reduced_motion {
                assert_eq!(entering, settled);
            } else {
                assert!(entering.0[1] > settled.0[1] + 1.0);
                assert!(entering.1 < settled.1);
            }
            runtime.update(|state, _| {
                let mut accepted = turn(QaTurnState::Running, 1);
                accepted.turn_id = "fixture-accepted".into();
                accepted.request_id = "fixture-queued".into();
                accepted.question = "What is the current memory usage?".into();
                accepted.stage = Some(QaTurnStage::Writing);
                assert!(state.inbox_qa.accept_pending(&accepted).is_some());
                state.inbox_qa.adopt(Some(accepted));
            });
            runtime.frame(0.0);
            assert_eq!(runtime.presented(QUESTION_ROW).unwrap().1, 1.0);
            assert!(runtime.find(TURN).is_some());
            runtime.frame(0.25);
            let status = runtime.presented(execution::EXECUTION).unwrap();

            for draft in ["Memory usage", "Memory usage is 51%."] {
                runtime.update(move |state, _| {
                    let mut streaming = state.inbox_qa.latest.as_ref().unwrap().clone();
                    streaming.cursor += 1;
                    streaming.provisional_reply = Some(draft.into());
                    state.inbox_qa.adopt(Some(streaming));
                });
                runtime.frame(0.0);
                assert_eq!(runtime.presented(QUESTION_ROW).unwrap().1, 1.0);
                let presented = runtime.presented(execution::EXECUTION).unwrap();
                assert_eq!(presented.1, status.1);
                assert!(
                    presented
                        .0
                        .into_iter()
                        .zip(status.0)
                        .all(|(current, previous)| (current - previous).abs() < 1.0),
                    "The retained timeline moved during streaming: {status:?} to {presented:?}"
                );
                let tree = runtime.accessibility_json().to_string();
                assert!(tree.contains(draft) && tree.contains("Writing, In progress"));
            }
        }
    }

    #[test]
    fn qa_updates_preserve_earlier_scroll_position_and_draft() {
        let mut runtime = active_drawer((640.0, 480.0));
        let mut running = turn(QaTurnState::Running, 2);
        running.findings[0].text = format!("{FINDING}\n").repeat(24);
        let mut completed = running.clone();
        completed.cursor = 3;
        completed.state = QaTurnState::Canceled;
        runtime.update(move |state, _| {
            state.inbox_qa.adopt(Some(running));
            state.inbox_qa.draft = TextEdit::new("An unsent follow-up");
        });
        runtime.frame(0.75);
        let reply_offset = runtime.state.inbox_qa.reply_scroll_offset.get();
        press_disclosure(&mut runtime, SOURCES_TOGGLE, 0.75);
        assert_eq!(runtime.scroll_at_bottom(crate::inbox::SCROLL), Some(false));
        runtime.update(|_, tx| tx.scroll_to_bottom_instant(crate::inbox::SCROLL));
        runtime.frame(1.0);
        assert_eq!(runtime.scroll_at_bottom(crate::inbox::SCROLL), Some(true));

        runtime.update(|state, _| state.seed_inbox_qa_overflow_fixture());
        runtime.frame(1.0);
        let (exchange, _) = runtime.presented("inbox-qa-exchange").unwrap();
        assert_eq!(
            runtime.scroll_at_bottom(crate::inbox::NOTIFICATIONS_SCROLL),
            Some(false),
        );

        runtime.update(|_, tx| tx.scroll_to_bottom_instant(crate::inbox::NOTIFICATIONS_SCROLL));
        runtime.frame(1.25);
        assert_eq!(
            runtime.scroll_at_bottom(crate::inbox::NOTIFICATIONS_SCROLL),
            Some(true),
        );
        assert_eq!(runtime.presented("inbox-qa-exchange").unwrap().0, exchange);
        assert_eq!(runtime.scroll_at_bottom(crate::inbox::SCROLL), Some(true));

        runtime.update(|_, tx| tx.scroll_to_y(crate::inbox::SCROLL, 0.0));
        runtime.frame(1.5);
        let (sources_back, _) = runtime.presented(SOURCES_BACK).unwrap();
        let (older_notice, _) = runtime.presented("inbox-group-connection-toggle").unwrap();
        assert_eq!(runtime.scroll_at_bottom(crate::inbox::SCROLL), Some(false));

        runtime.update(move |state, _| state.inbox_qa.adopt(Some(completed)));
        runtime.frame(1.75);
        assert_eq!(
            runtime
                .presented("inbox-group-connection-toggle")
                .unwrap()
                .0,
            older_notice,
        );
        assert_eq!(runtime.presented(SOURCES_BACK).unwrap().0, sources_back);
        assert_eq!(runtime.scroll_at_bottom(crate::inbox::SCROLL), Some(false));
        assert_eq!(
            runtime.state.inbox_qa.reply_scroll_offset.get(),
            reply_offset
        );
        assert_eq!(runtime.state.inbox_qa.draft.text, "An unsent follow-up");
    }

    #[test]
    fn guided_reply_uses_authorized_measurements_and_never_submits_a_question() {
        use fleetworks_contracts::chat::{QaMeasurement, QaMeasurementUnit};

        let mut reply = turn(QaTurnState::Answered, 3);
        let mut cpu = QaFinding::new(
            ChatSourceReference::new(ChatSourceKind::HostMetric, "cpu".into()).unwrap(),
            "CPU usage".into(),
            "CPU usage was 60%.".into(),
            0,
            18,
            "2026-01-01T00:00:00Z".into(),
        );
        cpu.measurement = Some(QaMeasurement::new(
            600,
            QaMeasurementUnit::PercentTenths,
            "CPU usage".into(),
        ));
        reply.findings.insert(0, cpu);
        reply.reply = Some(format!("CPU usage was 60%. {FINDING}"));
        let mut runtime = qa_drawer((1280.0, 800.0), Some(reply));
        assert!(runtime.find("inbox-qa-guide-bar").is_some());
        assert!(runtime.find("inbox-qa-guide-step").is_none());
        press_disclosure(&mut runtime, "inbox-qa-guide-toggle", 1.0);
        assert!(runtime.find("inbox-qa-guide-step").is_some());
        press_disclosure(&mut runtime, "inbox-qa-guide-next", 1.5);
        assert!(runtime.find("inbox-qa-guide-bar").is_none());
        assert!(runtime.find("inbox-qa-guide-back").is_some());
        assert!(runtime.state.inbox_qa.pending.is_none());
        runtime.update(|state, _| {
            let mut next = turn(QaTurnState::Answered, 3);
            next.turn_id = "next-answer".into();
            next.request_id = "next-request".into();
            state.inbox_qa.adopt(Some(next));
        });
        runtime.frame(2.0);
        assert!(runtime.find("inbox-qa-guide-step").is_none());
    }

    fn press_disclosure(runtime: &mut Runtime<State>, key: &'static str, now: f64) {
        runtime.update(|_, tx| {
            tx.scroll_into_view(key);
            tx.focus(key, true);
        });
        runtime.frame(now);
        assert!(runtime
            .elements()
            .iter()
            .any(|element| { element.key.as_deref() == Some(key) && element.focused }));
        runtime.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        runtime.frame(now + 0.25);
    }

    #[test]
    fn embedded_inference_failures_keep_notifications_available_and_distinguish_recovery() {
        let cases = [
            (
                QaAvailabilityReason::PackMissing,
                "Assistant files are missing",
                "Install the Fleetworks package with Assistant support",
            ),
            (
                QaAvailabilityReason::PackInvalid,
                "Assistant files could not be verified",
                "Update Fleetworks with the package for this device",
            ),
            (
                QaAvailabilityReason::SandboxUnsupported,
                "Linux sandbox unavailable for Assistant",
                "requires Landlock ABI 3 or newer",
            ),
            (
                QaAvailabilityReason::WorkerStartFailed,
                "Embedded inference worker could not start",
                "Check the Embedded companion logs",
            ),
            (
                QaAvailabilityReason::InsufficientResources,
                "Not enough resources for Assistant",
                "Free memory or disk space",
            ),
            (
                QaAvailabilityReason::ModelProvisionFailed,
                "Assistant model provisioning failed",
                "Check network access and free disk space",
            ),
        ];
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime = active_drawer(size);
            attach_ready_fixture_source(&mut runtime);
            let unread = runtime.state.inbox.unread();
            for (index, (reason, status, details)) in cases.into_iter().enumerate() {
                let now = 1.0 + index as f64;
                runtime.update(|state, _| {
                    state.backend_kind = BackendKind::Local;
                    let mut settings = QaSettings::new(true, QaPhase::Unavailable, 2, 2, true);
                    settings.availability_reason = Some(reason);
                    state.inbox_qa.apply_settings(settings, now);
                });
                runtime.frame(now);
                let tree = runtime.accessibility_json().to_string();
                assert!(tree.contains(status), "{size:?} {reason:?}");
                assert!(!tree.contains(details));
                assert!(runtime.find("inbox-qa-stop").is_some());
                assert!(runtime.elements().iter().any(|element| {
                    element.key.as_deref() == Some(COMPOSER) && !element.focusable
                }));
                assert!(runtime.find("inbox-filter").is_some());
                assert!(runtime.find("inbox-group-connection-toggle").is_some());
                assert_eq!(runtime.state.inbox.unread(), unread);

                press_disclosure(&mut runtime, DETAILS_TOGGLE, now + 0.25);
                assert!(runtime.accessibility_json().to_string().contains(details));
                let (footer, _) = runtime.presented("inbox-qa-footer").unwrap();
                let (scroll, _) = runtime.presented(crate::inbox::SCROLL).unwrap();
                let (drawer, _) = runtime.presented("inbox-body").unwrap();
                assert!(scroll[1] + scroll[3] <= footer[1] + 0.5);
                assert!((footer[1] + footer[3] - drawer[1] - drawer[3]).abs() < 1.5);
            }
        }
    }

    #[test]
    fn assistant_settings_recovery_retains_the_attached_conversation_and_draft() {
        let mut runtime = active_drawer((1280.0, 800.0));
        attach_ready_fixture_source(&mut runtime);
        runtime.update(|state, _| {
            state.backend_kind = BackendKind::Local;
            let mut settings = QaSettings::new(true, QaPhase::Unavailable, 2, 2, true);
            settings.availability_reason = Some(QaAvailabilityReason::WorkerStartFailed);
            state.inbox_qa.apply_settings(settings, 1.0);
            state.inbox_qa.draft = TextEdit::new("Retain the current draft");
        });
        runtime.frame(1.0);
        let source = runtime.state.inbox_qa.source.clone().unwrap();
        press_disclosure(&mut runtime, "inbox-qa-settings", 1.25);
        assert!(runtime.state.settings_open);
        assert!(runtime.state.inbox.open);
        assert_eq!(
            runtime.state.inbox_qa.draft.text,
            "Retain the current draft"
        );
        let retained = runtime.state.inbox_qa.source.as_ref().unwrap();
        assert_eq!(retained.reference, source.reference);
        assert_eq!(retained.title, source.title);
        assert!(retained.origin == source.origin);
        assert!(runtime.find("settings-section-title").is_some());
    }

    #[test]
    fn computer_settings_discloses_the_embedded_host_prerequisite() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime = active_drawer(size);
            runtime.update(|state, _| {
                state.backend_kind = BackendKind::Local;
                let mut settings = QaSettings::new(true, QaPhase::Unavailable, 2, 2, true);
                settings.availability_reason = Some(QaAvailabilityReason::SandboxUnsupported);
                state.inbox_qa.apply_settings(settings, 1.0);
                state.inbox.close();
                state.open_computer_settings();
            });
            runtime.frame(1.0);
            runtime.frame(1.25);
            let tree = runtime.accessibility_json().to_string();
            assert!(tree.contains("Linux sandbox unavailable for Assistant"));
            assert!(runtime.find(SETTINGS_CONTROL).is_some());
            assert!(!tree.contains("Landlock"));

            press_disclosure(&mut runtime, DETAILS_TOGGLE, 1.5);
            let tree = runtime.accessibility_json();
            assert_eq!(accessibility_nodes_with_key(&tree, DETAILS), 1);
            let text = tree.to_string();
            assert!(text.contains("requires Landlock ABI 3 or newer"));
            assert!(text.contains("connect to a workstation"));
        }
    }

    #[test]
    fn computer_settings_keeps_pack_diagnosis_after_a_rejected_toggle() {
        let mut runtime = active_drawer((640.0, 480.0));
        let mut missing_pack = QaSettings::new(true, QaPhase::Unavailable, 2, 2, true);
        missing_pack.availability_reason = Some(QaAvailabilityReason::PackMissing);
        runtime.update(|state, _| {
            state.inbox.close();
            state.open_computer_settings();
            state.fixture = false;
            assert!(state.sync_inbox_qa_binding());
            state.fixture = true;
            state.inbox_qa.apply_settings(missing_pack, 1.0);
            state.inbox_qa.details_open = true;
            state.inbox_qa.pending_inference = Some(false);
        });

        receive_fixture_qa_reply(&mut runtime, Reply::Update(Err(ClientError::Status(409))));
        missing_pack.revision += 1;
        receive_fixture_qa_reply(&mut runtime, Reply::Settings(Ok(missing_pack)));
        runtime.frame(1.0);
        runtime.frame(1.25);

        let tree = runtime.accessibility_json();
        let text = tree.to_string();
        assert!(text.contains("Assistant files are missing"));
        assert!(
            text.contains("Install the Fleetworks package with Assistant support for this device.")
        );
        assert!(
            text.contains("Settings changed. Review the current inference status and try again.")
        );
        let switch =
            accessibility_node_with_key(&tree, SETTINGS_CONTROL).expect("Assistant switch");
        let states = switch["states"].as_array().expect("switch state");
        assert!(states.iter().any(|state| state == "checked"));
        assert!(!states.iter().any(|state| state == "disabled"));

        runtime.update(|state, _| {
            state.local_backend.stderr_excerpt = Some(
                "WARN argos_osint_api::inbox_qa: Inbox settings storage error \
                 qa_settings_stage=\"write_setting\" qa_settings_error=\"contention\" extra=private"
                    .into(),
            );
        });
        receive_fixture_qa_reply(&mut runtime, Reply::Update(Err(ClientError::Status(503))));
        runtime.frame(1.5);
        let text = runtime.accessibility_json().to_string();
        assert!(text.contains("Backend inference is unavailable."));
        assert!(text.contains("qa_settings_stage=write_setting · qa_settings_error=contention"));
        assert!(!text.contains("extra=private"));

        runtime.update(|state, _| state.close_workstation_settings());
        runtime.frame(1.75);
        let tree = runtime.accessibility_json();
        assert!(
            accessibility_node_with_key(&tree, "local-assistant-settings-diagnostic").is_some()
        );
        assert!(tree.to_string().contains("qa_settings_error=contention"));
    }

    #[test]
    fn computer_pack_failure_replaces_verification_on_the_first_frame() {
        const VERIFYING: &str = "Verifying Assistant files";
        const PACK_FAILURE: &str = "Assistant files could not be verified";
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime = active_drawer(size);
            runtime.update(|state, _| {
                state
                    .accessibility
                    .fixture_override
                    .as_mut()
                    .unwrap()
                    .reduced_motion = false;
                state.inbox.close();
                state.open_computer_settings();
                let mut settings = QaSettings::new(true, QaPhase::Starting, 2, 1, true);
                settings.startup_stage = Some(QaStartupStage::VerifyingPack);
                state.inbox_qa.apply_settings(settings, 1.0);
            });
            runtime.frame(0.5);
            runtime.frame(0.5);
            assert!(runtime.accessibility_json().to_string().contains(VERIFYING));
            runtime.update(|_, tx| {
                tx.scroll_into_view(SETTINGS_CONTROL);
                tx.focus(SETTINGS_CONTROL, true);
            });
            runtime.frame(0.5);

            runtime.update(|state, tx| {
                let mut settings = QaSettings::new(true, QaPhase::Unavailable, 2, 1, true);
                settings.availability_reason = Some(QaAvailabilityReason::PackInvalid);
                state.inbox_qa.apply_settings(settings, tx.clock());
                tx.animated();
            });
            runtime.frame(0.0);
            let elements = runtime.elements();
            assert!(
                !elements.iter().any(|el| {
                    el.key.as_deref() == Some(SETTINGS_STATUS)
                        || el.text.as_deref() == Some(VERIFYING)
                }),
                "the outgoing verification message still exists at {size:?}"
            );
            let tree = runtime.accessibility_json();
            assert_eq!(accessibility_nodes_with_key(&tree, SETTINGS_ERROR), 1);
            assert!(tree.to_string().contains(PACK_FAILURE));
            let mut controls = elements
                .iter()
                .filter(|el| el.key.as_deref() == Some(SETTINGS_CONTROL));
            let switch = controls.next().expect("Assistant switch remains available");
            assert!(
                controls.next().is_none(),
                "Assistant switch still has an outgoing duplicate"
            );
            assert!(!switch.exiting && switch.focused && switch.focus_visible);
            assert_eq!(switch.label.as_deref(), Some("Assistant"));

            runtime.update(|_, tx| {
                tx.scroll_into_view(DETAILS_TOGGLE);
                tx.focus(DETAILS_TOGGLE, true);
            });
            runtime.frame(0.5);
            runtime.key(KeyEvent {
                key: Key::Text(" ".into()),
                mods: Mods::default(),
            });
            runtime.frame(0.0);
            let (card, _) = runtime.presented(SETTINGS_CARD).unwrap();
            let [error, details_button, switch, details] =
                [SETTINGS_ERROR, DETAILS_TOGGLE, SETTINGS_CONTROL, DETAILS]
                    .map(|key| runtime.presented(key).unwrap().0);
            assert!(error[1] + error[3] <= details_button[1] + 0.5);
            assert!(
                details_button[0] + details_button[2] <= switch[0] + 0.5
                    || details_button[1] + details_button[3] <= switch[1] + 0.5
            );
            assert!(switch[1] + switch[3] <= details[1] + 0.5);
            for rect in [error, details_button, switch, details] {
                assert!(
                    rect[1] >= card[1] - 0.5 && rect[1] + rect[3] <= card[1] + card[3] + 0.5,
                    "element {rect:?} clipped by inference card {card:?} at {size:?}"
                );
            }

            runtime.update(|_, tx| tx.scroll_into_view(DETAILS));
            runtime.frame(0.5);
            let elements = runtime.elements();
            for key in [SETTINGS_ERROR, DETAILS_TOGGLE, SETTINGS_CONTROL, DETAILS] {
                let element = elements
                    .iter()
                    .find(|element| element.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("{key} is missing at {size:?}"));
                assert!(
                    element.visible[3] >= element.rect[3] - 0.5,
                    "{key} is clipped after scrolling at {size:?}"
                );
            }
            let (resources, _) = runtime.presented("settings-computer-resources").unwrap();
            let (assistant, _) = runtime.presented(SETTINGS_CARD).unwrap();
            for edge in [0, 2] {
                assert!(
                    (resources[edge] - assistant[edge]).abs() <= 0.5,
                    "Computer resource and Assistant card edges are misaligned at {size:?}"
                );
            }
        }
    }

    #[test]
    fn embedded_startup_stages_appear_inline_and_in_computer_settings() {
        let stages = [
            (
                QaPhase::Starting,
                QaStartupStage::DownloadingPack,
                "Downloading Assistant files",
            ),
            (
                QaPhase::Unavailable,
                QaStartupStage::VerifyingPack,
                "Verifying Assistant files",
            ),
            (
                QaPhase::Starting,
                QaStartupStage::LoadingModel,
                "Loading Assistant model",
            ),
            (
                QaPhase::Starting,
                QaStartupStage::Activating,
                "Activating Assistant model",
            ),
        ];
        let mut runtime = active_drawer((640.0, 480.0));
        for (index, (phase, stage, label)) in stages.into_iter().enumerate() {
            let now = 1.0 + index as f64;
            runtime.update(|state, _| {
                state.backend_kind = BackendKind::Local;
                let mut settings = QaSettings::new(true, phase, 2, 2, true);
                settings.startup_stage = Some(stage);
                if phase == QaPhase::Unavailable {
                    settings.availability_reason = Some(QaAvailabilityReason::PackMissing);
                }
                state.inbox_qa.apply_settings(settings, now);
            });
            runtime.frame(now);
            let tree = runtime.accessibility_json();
            assert_eq!(
                accessibility_nodes_with_key(&tree, "inbox-qa-startup-status"),
                1
            );
            assert!(tree.to_string().contains(label));
            assert!(runtime.find(DETAILS_TOGGLE).is_none());
            assert!(runtime.find(execution::EXECUTION).is_some());
            assert!(runtime.find("inbox-qa-stop").is_some());
        }

        runtime.update(|state, _| {
            state.inbox.close();
            state.open_computer_settings();
        });
        runtime.frame(5.0);
        runtime.frame(5.25);
        let tree = runtime.accessibility_json();
        assert_eq!(accessibility_nodes_with_key(&tree, SETTINGS_STATUS), 1);
        assert!(tree.to_string().contains("Activating Assistant model"));

        runtime.update(|state, _| {
            state.close_workstation_settings();
            state.fixture_show_startup_setup(BackendKind::Local);
            state.fixture_show_embedded_health_checks();
        });
        runtime.frame(5.5);
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some("startup-wiring-health-check-assistant")
                && element.label.as_deref() == Some("Assistant: Activating model")
        }));
    }

    #[test]
    fn assistant_health_tracks_scoped_observations_in_status_computer_and_inbox() {
        use fleetworks_contracts::readiness::WorkstationReadiness;

        const STATUS: &str = "readiness-assistant-health";
        const ACTION: &str = "readiness-assistant-settings";
        const INBOX: &str = "inbox-assistant-health";
        let mut runtime = qa_drawer((640.0, 480.0), Some(turn(QaTurnState::Queued, 1)));
        runtime.update(|state, _| {
            state.inbox.close();
            state.fixture = false;
            assert!(state.sync_inbox_qa_binding());
            state.fixture = true;
            state.workstation_status_checks_open = true;
            state.readiness = crate::app::Load::Ready(WorkstationReadiness::new(
                "synthetic-deployment".into(),
                "2026-12-01T12:00:00Z".into(),
                Vec::new(),
            ));
        });
        let assert_label = |runtime: &Runtime<State>, key, label| {
            assert!(
                runtime.elements().iter().any(|element| {
                    !element.exiting
                        && element.key.as_deref() == Some(key)
                        && element.label.as_deref() == Some(label)
                }),
                "expected {key} with name {label}"
            );
        };
        runtime.frame(1.0);
        assert_label(&runtime, STATUS, "Assistant: Waiting");

        receive_fixture_qa_reply(
            &mut runtime,
            Reply::Latest(Ok(Some(turn(QaTurnState::Running, 2)))),
        );
        runtime.frame(1.25);
        assert_label(&runtime, STATUS, "Assistant: Busy");
        press_disclosure(&mut runtime, ACTION, 1.5);
        assert_label(&runtime, SETTINGS_STATUS, "Busy");

        let mut failure = QaSettings::new(true, QaPhase::Unavailable, 2, 1, true);
        failure.availability_reason = Some(QaAvailabilityReason::ModelProvisionFailed);
        receive_fixture_qa_reply(&mut runtime, Reply::Settings(Ok(failure)));
        runtime.update(|state, tx| {
            state.close_workstation_settings();
            tx.scroll_into_view(STATUS);
        });
        runtime.frame(2.0);
        assert_label(&runtime, STATUS, "Assistant: Model setup failed");
        let status = runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("readiness-status-assistant"))
            .expect("Assistant status pill");
        assert!(
            status.visible[2] >= status.rect[2] - 0.5,
            "the compact failure status is clipped"
        );

        let mut missing_pack = QaSettings::new(true, QaPhase::Unavailable, 3, 1, false);
        missing_pack.availability_reason = Some(QaAvailabilityReason::PackMissing);
        receive_fixture_qa_reply(&mut runtime, Reply::Settings(Ok(missing_pack)));
        runtime.frame(2.125);
        assert_label(&runtime, STATUS, "Assistant: Files missing");
        assert_label(
            &runtime,
            crate::views::WORKSTATION_FOLDER_TOGGLE,
            "Workstation backend",
        );
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Embedded · Assistant pack missing"));
        runtime.update(|state, _| state.workspace_areas_open = false);
        runtime.frame(2.4);
        assert!(runtime.find(ACTION).is_none());

        runtime.update(|state, _| {
            state.open_inbox();
            state.inbox.tab = inbox::DrawerTab::Assistant;
        });
        receive_fixture_qa_reply(&mut runtime, Reply::Settings(Err(ClientError::Timeout)));
        runtime.frame(2.25);
        assert_label(&runtime, INBOX, "Assistant: Unreachable");
        receive_fixture_qa_reply(
            &mut runtime,
            Reply::Latest(Ok(Some(turn(QaTurnState::Answered, 3)))),
        );
        receive_fixture_qa_reply(
            &mut runtime,
            Reply::Settings(Ok(QaSettings::new(true, QaPhase::Ready, 4, 1, true))),
        );
        runtime.frame(2.5);
        assert_label(&runtime, INBOX, "Assistant: Ready");
        assert!(!runtime
            .accessibility_json()
            .to_string()
            .contains("The selected backend did not respond"));

        receive_fixture_qa_reply(
            &mut runtime,
            Reply::Settings(Ok(QaSettings::new(false, QaPhase::Off, 5, 2, true))),
        );
        runtime.frame(2.75);
        assert!(runtime.find(INBOX).is_none());
        assert!(runtime.find(STATUS).is_none());

        runtime.update(|state, _| {
            state.fixture = false;
            state.connection.origin = TextEdit::new("local://another-workstation");
            // Even with a cached enabled observation, another target has no Assistant status.
            state
                .inbox_qa
                .apply_settings(QaSettings::new(true, QaPhase::Ready, 6, 3, true), 3.0);
            assert!(state.assistant_health().is_none());
        });
    }

    #[test]
    fn qa_composer_preserves_shift_enter_and_ime_commit() {
        let mut runtime = active_drawer((640.0, 480.0));
        attach_ready_fixture_source(&mut runtime);
        runtime.update(|_, tx| tx.focus(COMPOSER, true));
        runtime.frame(0.75);
        assert!(runtime.state.inbox_qa.draft.focused);
        runtime.key(KeyEvent {
            key: Key::Text("Health".into()),
            mods: Mods::default(),
        });
        runtime.frame(0.875);
        assert_eq!(runtime.state.inbox_qa.draft.text, "Health");
        runtime.key(KeyEvent {
            key: Key::Enter,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        });
        runtime.frame(1.0);
        assert_eq!(runtime.state.inbox_qa.draft.text, "Health\n");

        runtime.ime(Ime::Preedit("確認".into(), None));
        runtime.frame(1.25);
        assert!(runtime.state.inbox_qa.draft.is_composing());
        runtime.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        runtime.frame(1.5);
        assert_eq!(runtime.state.inbox_qa.draft.text, "Health\n");
        assert!(runtime.state.inbox_qa.pending.is_none());

        runtime.ime(Ime::Commit("確認".into()));
        runtime.frame(1.75);
        assert_eq!(runtime.state.inbox_qa.draft.text, "Health\n確認");
        let (two_lines, _) = runtime.presented(COMPOSER).unwrap();
        for rows in [6, 10] {
            runtime
                .update(|state, _| state.inbox_qa.draft = TextEdit::new("detail\n".repeat(rows)));
            runtime.frame(2.0 + rows as f64);
            runtime.frame(2.5 + rows as f64);
            let (height, _) = runtime.presented(COMPOSER).unwrap();
            assert!(height[3] > two_lines[3]);
            if rows == 10 {
                assert!(height[3] <= two_lines[3] + 75.0);
                assert!((height[1] + height[3]) < 480.0);
            }
        }
    }

    #[test]
    fn definitive_rejection_restores_the_draft_and_previous_exchange() {
        let mut runtime = active_drawer((640.0, 480.0));
        let draft = "Is actor seeding complete?";
        runtime.update(|state, tx| {
            state.fixture = false;
            assert!(state.sync_inbox_qa_binding());
            state.fixture = true;
            let context = MutationContext::new(state.registration.context.as_ref().unwrap());
            let source =
                ChatSourceReference::new(ChatSourceKind::Readiness, "actor_search".into()).unwrap();
            state.inbox_qa.source = Some(SelectedSource {
                reference: source.clone(),
                title: "Actor search".into(),
                origin: SourceOrigin::Selection,
            });
            state.inbox_qa.adopt(Some(turn(QaTurnState::Answered, 3)));
            state.inbox_qa.draft = TextEdit::new(draft);
            state.inbox_qa.pending = Some(Pending::new(
                QaTurnRequest::new("new-request".into(), context, draft.into(), Some(source))
                    .unwrap(),
                SubmissionOrigin::Composer,
            ));
            tx.scroll_to_bottom_instant(crate::inbox::SCROLL);
        });
        runtime.frame(1.0);
        assert!(!runtime.accessibility_json().to_string().contains(FINDING));

        runtime.update(|state, tx| {
            let ticket = Ticket {
                epoch: state.connection.epoch,
                origin_revision: state.origin_revision,
                request_revision: state.inbox_qa.request_revision,
            };
            state.receive_inbox_qa(ticket, Reply::Submit(Err(ClientError::Status(429))), tx);
        });
        runtime.frame(1.5);
        assert_eq!(runtime.state.inbox_qa.draft.text, draft);
        assert!(runtime.state.inbox_qa.draft.focused);
        assert!(runtime.state.inbox_qa.pending.is_none());
        assert!(runtime.accessibility_json().to_string().contains(FINDING));
        assert!(runtime.find("inbox-qa-send").is_some());
    }

    #[test]
    fn expired_job_question_retries_twice_inline_after_worker_recovery() {
        const VERIFYING: &str = "Verifying Assistant files";
        const EXPIRED: &str = "Workstation data expired";
        const WORKER_FAILED: &str = "Embedded inference worker could not start";
        let assert_visible_exchange = |runtime: &Runtime<State>| {
            let scroll = runtime.presented(crate::inbox::SCROLL).unwrap().0;
            assert_eq!(runtime.state.workspace_route(), WorkspaceRoute::Assistant);
            assert!(runtime.find("inbox-layer").is_none());
            assert!(runtime.find(crate::inbox::NOTIFICATIONS_SCROLL).is_none());
            let question = runtime.presented(QUESTION_ROW).unwrap().0;
            let status = runtime.presented(execution::EXECUTION).unwrap().0;
            let footer = runtime.presented("inbox-qa-footer").unwrap().0;
            assert!(question[1] + question[3] <= status[1]);
            assert!(scroll[1] + scroll[3] <= footer[1] + 0.5);
            assert!(runtime.find(COMPOSER).is_none());
        };
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime = qa_drawer(size, Some(turn(QaTurnState::Answered, 3)));
            let ready = model_settings(QaGeneratorPreference::Gpt2Small, 2, 1);
            runtime.update(|state, _| {
                state.fixture = false;
                assert!(state.sync_inbox_qa_binding());
                state.fixture = true;
                state.inbox = crate::inbox::Inbox::default();
                state.fixture_show_triage_actor_seed_notice();
                state
                    .connection
                    .capabilities
                    .as_mut()
                    .unwrap()
                    .features
                    .extend([
                        QA_TRIAGE_FEATURE.into(),
                        QA_JOB_NOTIFICATION_LOGS_FEATURE.into(),
                    ]);
            });
            receive_fixture_qa_reply(&mut runtime, Reply::Settings(Ok(ready)));
            runtime.frame(0.75);
            press_disclosure(&mut runtime, "inbox-item-1-explain", 0.25);
            let submitted = runtime
                .state
                .inbox_qa
                .pending
                .as_ref()
                .expect("submitted notification question")
                .request
                .clone();
            let mut writing = QaTurn::queued(
                "fixture-expiring-turn".into(),
                submitted.request_id.clone(),
                submitted.question.clone(),
            );
            writing.cursor = 2;
            writing.accepted_at = Some(1_767_225_600);
            writing.state = QaTurnState::Running;
            writing.stage = Some(QaTurnStage::Writing);
            receive_fixture_qa_reply(&mut runtime, Reply::Submit(Ok(writing.clone())));
            runtime.frame(0.25);
            assert!(runtime.accessibility_json().to_string().contains("Writing"));
            assert!(runtime.state.inbox_qa.draft.text.is_empty());
            assert!(runtime.find(RETRY_QUESTION).is_none());

            let mut verifying = ready;
            verifying.revision += 1;
            verifying.phase = QaPhase::Starting;
            verifying.startup_stage = Some(QaStartupStage::VerifyingPack);
            receive_fixture_qa_reply(&mut runtime, Reply::Settings(Ok(verifying)));
            runtime.frame(0.25);
            assert!(runtime.accessibility_json().to_string().contains(VERIFYING));
            let mut expired = writing;
            expired.cursor = 3;
            expired.state = QaTurnState::InsufficientContext;
            expired.stage = None;
            expired.limitation = Some(QaTurnLimitation::ObservationExpired);
            expired.completed_at = Some(1_767_225_605);
            expired.response_time_ms = Some(5_000);
            receive_fixture_qa_reply(
                &mut runtime,
                Reply::Events(Ok(QaEventPage::new(expired.clone(), vec![], false))),
            );
            runtime.frame(0.25);
            let mut failed = verifying;
            failed.revision += 1;
            failed.generation += 1;
            failed.phase = QaPhase::Unavailable;
            failed.startup_stage = None;
            failed.availability_reason = Some(QaAvailabilityReason::WorkerStartFailed);
            receive_fixture_qa_reply(&mut runtime, Reply::Settings(Ok(failed)));
            receive_fixture_qa_reply(&mut runtime, Reply::Latest(Ok(Some(expired.clone()))));
            runtime.frame(0.25);
            let tree = runtime.accessibility_json();
            let text = tree.to_string();
            assert!(text.contains(EXPIRED));
            assert!(text.contains(WORKER_FAILED));
            assert!(text.contains("Writing, Last observed"));
            assert!(!text.contains(VERIFYING));
            assert!(!text.contains("Reply interrupted"));
            assert_eq!(accessibility_nodes_with_key(&tree, DETAILS_TOGGLE), 1);
            assert!(runtime.find(RETRY_QUESTION).is_none());
            assert!(runtime.find(SOURCES_TOGGLE).is_none());
            assert_visible_exchange(&runtime);

            let mut recovered = ready;
            recovered.revision = failed.revision + 1;
            recovered.generation = failed.generation + 1;
            receive_fixture_qa_reply(&mut runtime, Reply::Settings(Ok(recovered)));
            receive_fixture_qa_reply(&mut runtime, Reply::Latest(Ok(Some(expired))));
            runtime.frame(0.25);
            assert!(runtime.accessibility_json().to_string().contains(EXPIRED));
            assert!(runtime.find(RETRY_QUESTION).is_some());
            assert_visible_exchange(&runtime);
            let description = runtime
                .presented("inbox-qa-execution-issue-description")
                .unwrap()
                .0;
            let retry = runtime.presented(RETRY_QUESTION).unwrap().0;
            let scroll = runtime.presented(crate::inbox::SCROLL).unwrap().0;
            assert!(
                retry[1] >= scroll[1] && retry[1] + retry[3] <= scroll[1] + scroll[3] + 0.1,
                "Retry must fit the visible transcript: {retry:?} in {scroll:?}"
            );
            assert!(retry[1] >= description[1] + description[3]);
            assert!(
                (retry[0] + retry[2] * 0.5 - description[0] - description[2] * 0.5).abs() < 0.5
            );

            runtime.update(|state, tx| {
                state.inbox_qa.source = Some(SelectedSource {
                    reference: submitted.source.clone().unwrap(),
                    title: "Actor Seed".into(),
                    origin: SourceOrigin::Selection,
                });
                tx.focus(COMPOSER, true);
            });
            runtime.frame(0.25);
            runtime.key(KeyEvent {
                key: Key::Text("A new question".into()),
                mods: Mods::default(),
            });
            runtime.frame(0.25);
            assert_eq!(runtime.state.inbox_qa.draft.text, "A new question");
            press_disclosure(&mut runtime, RETRY_QUESTION, 0.25);
            let mut retry_at = runtime
                .state
                .inbox_qa
                .recovery
                .as_ref()
                .unwrap()
                .retry_at
                .unwrap();
            let mut previous_id = submitted.request_id.clone();
            for attempt in 1..=QUESTION_RETRY_LIMIT {
                assert!(runtime
                    .accessibility_json()
                    .to_string()
                    .contains(&format!("Retrying {attempt} of {QUESTION_RETRY_LIMIT}")));
                assert!(runtime.find(RETRY_QUESTION).is_none());
                runtime.update(|state, tx| {
                    assert!(!state.poll_inbox_qa(retry_at - 0.001, tx));
                    assert!(state.inbox_qa.pending.is_none());
                    assert!(state.poll_inbox_qa(retry_at, tx));
                });
                let retry = &runtime.state.inbox_qa.pending.as_ref().unwrap().request;
                assert_ne!(retry.request_id, previous_id);
                assert!(retry.request_id.starts_with(SHORTCUT_REQUEST_ID_PREFIX));
                previous_id = retry.request_id.clone();
                assert_eq!(retry.question, submitted.question);
                assert_eq!(retry.source, submitted.source);
                assert!(retry.job_notification && submitted.job_notification);
                assert!(retry.next_route.is_none());
                assert_eq!(runtime.state.inbox_qa.draft.text, "A new question");
                let mut failed_retry = QaTurn::queued(
                    format!("fixture-retry-{attempt}"),
                    retry.request_id.clone(),
                    retry.question.clone(),
                );
                failed_retry.state = QaTurnState::InsufficientContext;
                failed_retry.notice = Some(QaTurnNotice::ObservationUnavailable);
                receive_fixture_qa_reply(&mut runtime, Reply::Submit(Ok(failed_retry)));
                let failed_at = retry_at + 0.25;
                runtime.update(|state, tx| assert!(state.poll_inbox_qa(failed_at, tx)));
                runtime.frame(0.0);
                assert!(runtime.find(QUESTION_ROW).is_some());
                if attempt < QUESTION_RETRY_LIMIT {
                    retry_at += 0.25 + 2.0 * QUESTION_RETRY_DELAY;
                    assert_eq!(
                        runtime.state.inbox_qa.recovery.as_ref().unwrap().retry_at,
                        Some(retry_at)
                    );
                }
            }
            assert!(runtime.state.inbox_qa.recovery.is_none());
            assert!(runtime.state.inbox_qa.pending.is_none());
            assert!(runtime.find(RETRY_QUESTION).is_none());
            let tree = runtime.accessibility_json().to_string();
            assert!(tree.contains("Verified answer unavailable"));
            assert!(tree.contains("Retry limit reached"));
        }
    }

    #[test]
    fn saved_job_failure_retries_in_its_thread_and_stops_after_a_reply() {
        use fleetworks_contracts::chat::QaThread;

        let source = ChatSourceReference::new(ChatSourceKind::Job, "saved-job".into()).unwrap();
        let scope = QaThreadScope::Source {
            source: source.clone(),
        };
        let mut failed = QaTurn::queued(
            "saved-failure".into(),
            "saved-question".into(),
            "What happened?".into(),
        );
        failed.thread = Some(scope.clone());
        failed.state = QaTurnState::InsufficientContext;
        failed.notice = Some(QaTurnNotice::ObservationUnavailable);
        failed.completed_at = Some(1_767_225_600);
        let mut latest = turn(QaTurnState::Answered, 3);
        latest.thread = Some(scope.clone());
        latest.completed_at = Some(1_767_225_605);
        let mut runtime = qa_drawer((1280.0, 800.0), Some(latest.clone()));
        runtime.update(|state, _| {
            state.fixture = false;
            assert!(state.sync_inbox_qa_binding());
            state.fixture = true;
            state.seed_inbox_threads_fixture(
                vec![QaThread::new(
                    scope.clone(),
                    "Seed Actor Catalog".into(),
                    1_767_225_605_000,
                )],
                vec![latest, failed.clone()],
                scope.clone(),
            );
        });
        runtime.frame(0.25);
        press_disclosure(&mut runtime, HISTORY_PREVIOUS, 0.0);
        press_disclosure(&mut runtime, RETRY_QUESTION, 0.0);
        runtime.update(|state, tx| {
            let due = state.inbox_qa.recovery.as_ref().unwrap().retry_at.unwrap();
            state.inbox.open = false;
            assert!(state.poll_inbox_qa(due, tx));
            assert!(state.inbox_qa.pending.is_none());
            state.inbox.open = true;
        });
        runtime.frame(0.0);
        press_disclosure(&mut runtime, RETRY_QUESTION, 0.0);
        runtime.update(|state, tx| {
            let due = state.inbox_qa.recovery.as_ref().unwrap().retry_at.unwrap();
            assert!(state.poll_inbox_qa(due, tx));
        });
        let retry = &runtime.state.inbox_qa.pending.as_ref().unwrap().request;
        assert_ne!(retry.request_id, failed.request_id);
        assert_eq!(retry.question, failed.question);
        assert_eq!(retry.thread.as_ref(), Some(&scope));
        assert_eq!(retry.source.as_ref(), Some(&source));
        let mut answered = QaTurn::queued(
            "fixture-recovered".into(),
            retry.request_id.clone(),
            retry.question.clone(),
        );
        answered.thread = Some(scope);
        answered.state = QaTurnState::Answered;
        answered.reply = Some("The seed job paused at its recorded checkpoint.".into());
        answered.completed_at = Some(1_767_225_610);
        receive_fixture_qa_reply(&mut runtime, Reply::Submit(Ok(answered)));
        runtime.update(|state, tx| {
            assert!(state.poll_inbox_qa(tx.clock(), tx));
            assert!(!state.poll_inbox_qa(tx.clock() + 2.0, tx));
            assert!(state.inbox_qa.pending.is_none());
        });
        runtime.frame(0.0);
        assert!(runtime.find(RETRY_QUESTION).is_none());
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("The seed job paused at its recorded checkpoint."));
    }

    #[test]
    fn busy_attached_question_keeps_its_preview_and_can_be_sent_again() {
        const DRAFT: &str = "Is the selected job still running?";
        const BUSY: &str = "Backend inference is busy. Try again shortly.";
        const SEND: &str = "inbox-qa-send";
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime = qa_drawer(size, Some(turn(QaTurnState::Answered, 3)));
            runtime.update(|state, _| {
                state.fixture = false;
                assert!(state.sync_inbox_qa_binding());
                state.fixture = true;
                state.inbox = crate::inbox::Inbox::default();
                state.fixture_show_triage_job_notice();
                state
                    .connection
                    .capabilities
                    .as_mut()
                    .unwrap()
                    .features
                    .extend([
                        QA_TRIAGE_FEATURE.into(),
                        QA_JOB_NOTIFICATION_LOGS_FEATURE.into(),
                    ]);
            });
            runtime.frame(0.75);
            assert!(runtime.find(REPLY).is_some());
            runtime.update(|state, _| {
                state.fixture_submit_inbox_notification(1, "fixture-busy-request", DRAFT);
            });
            runtime.frame(0.25);
            assert!(runtime.find(EXPLAIN_PREVIEW).is_none());
            let first = runtime
                .state
                .inbox_qa
                .pending
                .as_ref()
                .unwrap()
                .request
                .clone();

            receive_fixture_qa_reply(&mut runtime, Reply::Submit(Err(ClientError::Status(429))));
            runtime.frame(1.5);
            assert_eq!(runtime.state.inbox_qa.draft.text, DRAFT);
            assert!(runtime.state.inbox_qa.pending.is_none());
            assert!(runtime.find(EXPLAIN_PREVIEW).is_some());
            let tree = runtime.accessibility_json().to_string();
            assert!(tree.contains(BUSY));
            assert!(tree.contains("Attached evidence: Job · Fixture job"));

            press_disclosure(&mut runtime, SEND, 1.75);
            let retry = &runtime.state.inbox_qa.pending.as_ref().unwrap().request;
            assert_ne!(first.request_id, retry.request_id);
            assert_eq!(first.question, DRAFT.trim());
            assert_eq!(first.question, retry.question);
            assert_eq!(first.source, retry.source);
            assert!(first.job_notification && retry.job_notification);

            receive_fixture_qa_reply(&mut runtime, Reply::Submit(Err(ClientError::Status(429))));
            runtime.update(|state, tx| {
                state.inbox.close();
                state.open_computer_settings();
                tx.scroll_into_view(SETTINGS_CONTROL);
            });
            runtime.frame(2.0);
            runtime.frame(0.25);
            let tree = runtime.accessibility_json().to_string();
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(SETTINGS_STATUS)
                    && element.label.as_deref() == Some("Ready")
            }));
            assert!(!tree.contains(BUSY));
        }
    }

    #[test]
    fn busy_rejection_preserves_new_composer_edits_and_attachments() {
        let state = crate::tests::registered_fixture();
        let context = MutationContext::new(state.registration.context.as_ref().unwrap());
        let source = ChatSourceReference::new(ChatSourceKind::Job, "fixture-job".into()).unwrap();
        let newer =
            ChatSourceReference::new(ChatSourceKind::Readiness, "actor_search".into()).unwrap();
        const QUESTION: &str = "What happened to this job?";
        for (draft, new_attachment) in [("A new question", None), (QUESTION, Some(newer))] {
            let mut qa = InboxQa {
                draft: TextEdit::new(QUESTION),
                source: Some(SelectedSource {
                    reference: source.clone(),
                    title: "Fixture job".into(),
                    origin: SourceOrigin::Explain(ExplainOrigin::Job),
                }),
                ..InboxQa::default()
            };
            let request = QaTurnRequest::new(
                "fixture-busy-request".into(),
                context.clone(),
                QUESTION.into(),
                Some(source.clone()),
            )
            .unwrap();
            qa.begin_submission(request, SubmissionOrigin::Composer);
            qa.draft = TextEdit::new(draft);
            qa.source = new_attachment.clone().map(|reference| SelectedSource {
                reference,
                title: "Actor search".into(),
                origin: SourceOrigin::Selection,
            });

            let _ = qa.reject_submission(ClientError::Status(429), 1.0);
            assert_eq!(qa.draft.text, draft);
            assert_eq!(
                qa.source.as_ref().map(|attachment| &attachment.reference),
                new_attachment.as_ref()
            );
        }
    }

    #[test]
    fn inbox_thread_list_slides_and_conversation_views_fade_in_place() {
        use fleetworks_contracts::chat::QaThread;

        let job = QaThreadScope::Source {
            source: ChatSourceReference::new(ChatSourceKind::Job, "fixture-job".into()).unwrap(),
        };
        let readiness = QaThreadScope::Source {
            source: ChatSourceReference::new(ChatSourceKind::Readiness, "actor_search".into())
                .unwrap(),
        };
        let mut answer = turn(QaTurnState::Answered, 2);
        answer.thread = Some(job.clone());
        let press = |runtime: &mut Runtime<State>, key: &str| {
            runtime.update(|_, tx| {
                tx.scroll_into_view(key);
                tx.focus(key, true);
            });
            runtime.frame(0.0);
            runtime.key(KeyEvent {
                key: Key::Text(" ".into()),
                mods: Mods::default(),
            });
            runtime.frame(0.0);
        };
        for reduced_motion in [false, true] {
            let mut runtime = qa_drawer((1280.0, 800.0), Some(answer.clone()));
            runtime.update(|state, _| {
                state
                    .accessibility
                    .fixture_override
                    .as_mut()
                    .unwrap()
                    .reduced_motion = reduced_motion;
                state.seed_inbox_threads_fixture(
                    vec![
                        QaThread::new(job.clone(), "Index Job".into(), 2),
                        QaThread::new(readiness.clone(), "Actor Search".into(), 1),
                    ],
                    vec![answer.clone()],
                    QaThreadScope::General,
                );
            });
            runtime.frame(0.75);

            for (thread, view) in [
                ("inbox-qa-thread-job-fixture-job", ANSWER_ROW),
                ("inbox-qa-thread-general", STARTER_QUESTIONS),
                ("inbox-qa-thread-readiness-actor_search", EXPLAIN_PREVIEW),
            ] {
                press(&mut runtime, threads::THREAD_TOGGLE);
                let entering = runtime.presented("inbox-qa-threads").unwrap();
                runtime.frame(0.5);
                let settled = runtime.presented("inbox-qa-threads").unwrap();
                assert_eq!(entering.0[1..], settled.0[1..]);
                if reduced_motion {
                    assert_eq!(entering, settled);
                } else {
                    assert!(entering.0[0] + 1.0 < settled.0[0]);
                }

                press(&mut runtime, thread);
                assert!(!runtime.state.inbox_threads_open());
                let entering = runtime.presented(view).unwrap();
                runtime.frame(0.5);
                let settled = runtime.presented(view).unwrap();
                assert_eq!(entering.0, settled.0, "{view} must fade in place");
                assert_eq!(settled.1, 1.0, "{view} must settle fully opaque");
                if reduced_motion {
                    assert_eq!(entering.1, settled.1);
                } else {
                    assert!(entering.1 < settled.1, "{view} must fade in");
                }
            }
        }
    }

    #[test]
    fn inbox_threads_open_sources_and_keep_live_work_in_its_original_thread() {
        use fleetworks_contracts::chat::QaThread;

        const ASK: &str = "inbox-item-1-explain";
        const GENERAL: &str = "inbox-qa-thread-general";
        const JOB: &str = "inbox-qa-thread-job-fixture-actor-seed-progress";
        const READINESS: &str = "inbox-qa-thread-readiness-actor_search";
        const STOP: &str = "inbox-qa-stop";
        const REPLY_TEXT: &str = "This Actor Seed thread has its own reply.";
        let accessible_title = |runtime: &Runtime<State>| {
            runtime
                .elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some(threads::THREAD_TITLE))
                .and_then(|element| element.label)
                .expect("thread heading")
        };
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let source =
                ChatSourceReference::new(ChatSourceKind::Job, "fixture-actor-seed-progress".into())
                    .unwrap();
            let scope = QaThreadScope::Source {
                source: source.clone(),
            };
            let readiness = QaThreadScope::Source {
                source: ChatSourceReference::new(ChatSourceKind::Readiness, "actor_search".into())
                    .unwrap(),
            };
            let title =
                fleetworks_contracts::job_display_name("actor_seed", "Actor catalog seed job");
            let job_heading = format!("{title}: {}", source.id);
            let mut runtime = qa_drawer(size, None);
            runtime.update(|state, _| {
                state.fixture = false;
                assert!(state.sync_inbox_qa_binding());
                state.fixture = true;
                state.inbox = crate::inbox::Inbox::default();
                state.fixture_show_triage_actor_seed_notice();
                state
                    .connection
                    .capabilities
                    .as_mut()
                    .unwrap()
                    .features
                    .extend([
                        QA_TRIAGE_FEATURE.into(),
                        QA_JOB_NOTIFICATION_LOGS_FEATURE.into(),
                    ]);
                state.seed_inbox_threads_fixture(
                    vec![
                        QaThread::new(scope.clone(), title.clone(), 1_767_225_630_000),
                        QaThread::new(readiness, "Actor Search".into(), 1_767_225_600_000),
                    ],
                    vec![],
                    QaThreadScope::General,
                );
                state.inbox_qa.draft = TextEdit::new("A draft from General");
            });
            runtime.frame(0.25);
            assert_eq!(accessible_title(&runtime), "General");
            press_disclosure(&mut runtime, ASK, 0.25);
            assert!(runtime.state.inbox_qa.draft.text.is_empty());
            assert_eq!(accessible_title(&runtime), job_heading);
            let request = runtime
                .state
                .inbox_qa
                .pending
                .as_ref()
                .unwrap()
                .request
                .clone();
            assert_eq!(request.thread.as_ref(), Some(&scope));
            assert_eq!(request.source.as_ref(), Some(&source));
            assert_eq!(request.question, "What happened with this job?");
            assert!(request.job_notification);
            assert!(runtime.find(EXPLAIN_PREVIEW).is_none());
            assert!(runtime.find("inbox-qa-attached-source").is_none());
            assert!(runtime.find("assistant-start").is_some());
            assert!(runtime.find(ASK).is_none());
            runtime.update(|state, tx| {
                assert!(!state.open_activity_assistant_route(
                    &source,
                    &title,
                    ExplainOrigin::Notification,
                    tx
                ));
            });
            assert_eq!(
                runtime.state.inbox_qa.pending.as_ref().unwrap().request,
                request
            );
            assert!(runtime.state.inbox_qa.queued_explanation.is_none());

            press_disclosure(&mut runtime, threads::THREAD_TOGGLE, 0.25);
            assert!(runtime.find("inbox-qa-threads").is_some());
            assert!(runtime.find(COMPOSER).is_none());
            press_disclosure(&mut runtime, GENERAL, 0.25);
            assert!(runtime.find(QUESTION_ROW).is_none());
            runtime.key(KeyEvent {
                key: Key::Text("A separate General question".into()),
                mods: Mods::default(),
            });
            runtime.frame(0.25);

            let mut writing = QaTurn::queued(
                "fixture-job-thread-turn".into(),
                request.request_id.clone(),
                request.question.clone(),
            );
            writing.thread = Some(scope.clone());
            writing.state = QaTurnState::Running;
            writing.stage = Some(QaTurnStage::Writing);
            writing.cursor = 2;
            receive_fixture_qa_reply(&mut runtime, Reply::Submit(Ok(writing.clone())));
            runtime.frame(0.25);
            assert!(runtime.state.inbox_qa.draft.text.is_empty());
            assert!(runtime.find(COMPOSER).is_none());
            assert!(runtime.find(STOP).is_none());
            assert!(!runtime.state.can_send_inbox_qa());
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains("another thread"));

            press_disclosure(&mut runtime, threads::THREAD_TOGGLE, 0.25);
            press_disclosure(&mut runtime, JOB, 0.25);
            assert!(runtime.find(STOP).is_some());
            assert!(runtime.find(EXPLAIN_PREVIEW).is_none());
            assert_eq!(
                runtime
                    .state
                    .inbox_qa
                    .source
                    .as_ref()
                    .map(|source| &source.reference),
                Some(&source)
            );
            let mut answered = writing;
            answered.state = QaTurnState::Answered;
            answered.stage = None;
            answered.cursor = 3;
            answered.reply = Some(REPLY_TEXT.into());
            answered.context = Some(QaContextUsage::new(480, 168, 1));
            receive_fixture_qa_reply(
                &mut runtime,
                Reply::Events(Ok(QaEventPage::new(answered, vec![], false))),
            );
            runtime.frame(0.25);
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains(REPLY_TEXT));
            assert_eq!(accessible_title(&runtime), job_heading);
            assert!(runtime.find("inbox-qa-attached-source").is_none());
            assert!(runtime.find("inbox-qa-clear-source").is_none());
            let header = runtime.presented(TRANSCRIPT_HEADER).unwrap().0;
            let toggle = runtime.presented(threads::THREAD_TOGGLE).unwrap().0;
            let heading = runtime.presented(threads::THREAD_TITLE).unwrap().0;
            let collapse = runtime.presented(TRANSCRIPT_TOGGLE).unwrap().0;
            let footer = runtime.presented(TRANSCRIPT_FOOTER).unwrap().0;
            let context = runtime.presented(CONTEXT_DIAL).unwrap().0;
            assert!((heading[0] - toggle[0] - toggle[2] - 6.0).abs() < 0.5);
            assert!(heading[0] + heading[2] <= collapse[0] + 0.5);
            assert!((collapse[0] + collapse[2] - header[0] - header[2] + 12.0).abs() < 0.5);
            assert!((context[0] + context[2] - footer[0] - footer[2] + 12.0).abs() < 0.5);
            press_disclosure(&mut runtime, threads::THREAD_TOGGLE, 0.25);
            runtime.key(KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            });
            runtime.frame(0.25);
            assert!(runtime.state.inbox.open);
            assert!(!runtime.state.inbox_threads_open());
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains(REPLY_TEXT));

            press_disclosure(&mut runtime, threads::THREAD_TOGGLE, 0.25);
            press_disclosure(&mut runtime, GENERAL, 0.25);
            assert_eq!(accessible_title(&runtime), "General");
            assert!(!runtime
                .accessibility_json()
                .to_string()
                .contains(REPLY_TEXT));
            let question = "What is the difference between cats and dogs?";
            let general = runtime
                .state
                .inbox_question_request(
                    "fixture-general-thread-request".into(),
                    runtime.state.registration.context.as_ref().unwrap(),
                    question,
                )
                .unwrap();
            assert_eq!(general.thread, Some(QaThreadScope::General));
            assert!(general.source.is_none());
            assert!(!general.job_notification);
            press_disclosure(&mut runtime, threads::THREAD_TOGGLE, 0.25);
            press_disclosure(&mut runtime, READINESS, 0.25);
            assert_eq!(accessible_title(&runtime), "Actor Search: actor_search");
        }
    }

    #[test]
    fn inbox_thread_reply_opens_its_citations_and_returns_to_the_same_reply() {
        const JOB_ID: &str = "fixture-actor-seed-progress";
        const TURN_ID: &str = "fixture-cited-thread-turn";
        const QUESTION: &str = "What happened with this job?";
        const REPLY_TEXT: &str = "Actor seed is running. 250 of 1,000 actor rows processed.";
        const OBSERVATION: &str = "250 of 1,000 actor rows processed.";
        const OBSERVED_AT: &str = "2026-01-01T00:00:28Z";
        let title = fleetworks_contracts::job_display_name("actor_seed", "Actor catalog seed job");
        let heading = format!("{title}: {JOB_ID}");
        let source = ChatSourceReference::new(ChatSourceKind::Job, JOB_ID.into()).unwrap();
        let scope = QaThreadScope::Source {
            source: source.clone(),
        };
        let heading_is_visible = |runtime: &Runtime<State>| {
            runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(threads::THREAD_TITLE)
                    && element.label.as_deref() == Some(heading.as_str())
                    && element.visible == element.rect
            })
        };
        let focused = |runtime: &Runtime<State>, key: &str| {
            runtime
                .elements()
                .iter()
                .any(|element| element.key.as_deref() == Some(key) && element.focused)
        };

        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime = qa_drawer(size, None);
            runtime.update(|state, _| {
                state.fixture = false;
                assert!(state.sync_inbox_qa_binding());
                state.fixture = true;
                state.inbox = crate::inbox::Inbox::default();
                state.fixture_show_triage_actor_seed_notice();
                state
                    .connection
                    .capabilities
                    .as_mut()
                    .unwrap()
                    .features
                    .extend([
                        QA_TRIAGE_FEATURE.into(),
                        QA_JOB_NOTIFICATION_LOGS_FEATURE.into(),
                    ]);
                state.seed_inbox_threads_fixture(vec![], vec![], QaThreadScope::General);
            });
            runtime.frame(0.25);
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some("inbox-item-1-explain")
                    && element.help.as_deref() == Some("goto thread")
            }));

            press_disclosure(&mut runtime, "inbox-item-1-explain", 0.25);
            assert!(heading_is_visible(&runtime));
            assert!(runtime.state.inbox_qa.draft.text.is_empty());
            let request = &runtime.state.inbox_qa.pending.as_ref().unwrap().request;
            assert_eq!(request.question, QUESTION);
            assert_eq!(request.thread.as_ref(), Some(&scope));
            assert_eq!(request.source.as_ref(), Some(&source));
            assert!(request.job_notification);
            assert!(runtime.find(EXPLAIN_PREVIEW).is_none());

            let mut answer =
                QaTurn::queued(TURN_ID.into(), request.request_id.clone(), QUESTION.into());
            answer.thread = Some(scope.clone());
            answer.state = QaTurnState::Answered;
            answer.cursor = 4;
            answer.reply = Some(REPLY_TEXT.into());
            answer.findings.push(QaFinding::new(
                source.clone(),
                title.clone(),
                OBSERVATION.into(),
                (REPLY_TEXT.len() - OBSERVATION.len()) as u32,
                REPLY_TEXT.len() as u32,
                OBSERVED_AT.into(),
            ));
            receive_fixture_qa_reply(&mut runtime, Reply::Submit(Ok(answer)));
            runtime.frame(0.25);
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains(REPLY_TEXT));
            assert!(runtime.find("inbox-qa-attached-source").is_none());
            assert!(runtime.find("inbox-qa-clear-source").is_none());
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(SOURCES_CAPTION)
                    && element.text.as_deref() == Some("Sources")
                    && element.visible == element.rect
            }));

            press_disclosure(&mut runtime, SOURCES_TOGGLE, 0.25);
            assert!(runtime.find(SOURCES_CONTENT).is_some());
            assert!(runtime.find(REPLY).is_none());
            assert!(focused(&runtime, SOURCES_BACK));
            let finding_key = format!("inbox-qa-source-finding-{TURN_ID}-0");
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(finding_key.as_str())
                    && element.text.as_deref() == Some(OBSERVATION)
                    && element.visible == element.rect
            }));
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains(OBSERVED_AT));
            assert!(heading_is_visible(&runtime));

            press_disclosure(&mut runtime, SOURCES_BACK, 0.25);
            assert!(runtime.find(SOURCES_CONTENT).is_none());
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains(REPLY_TEXT));
            assert!(focused(&runtime, SOURCES_TOGGLE));
            assert!(heading_is_visible(&runtime));
            assert_eq!(runtime.state.inbox_qa.threads.scope, scope);
            assert_eq!(
                runtime.state.displayed_inbox_qa_turn().unwrap().turn_id,
                TURN_ID
            );
        }
    }

    #[test]
    fn scoped_archive_refresh_keeps_sources_bound_to_the_selected_turn() {
        const BEFORE: &str = "Actor seed was queued at 100 of 1,000 rows.";
        const AFTER: &str = "Actor seed is running with 450 of 1,000 rows processed.";
        const FIRST: &str = "fixture-saved-seed-before";
        const SECOND: &str = "fixture-saved-seed-after";
        const COMPLETED_AT: i64 = 1_767_225_600;
        let source = ChatSourceReference::new(ChatSourceKind::Job, "fixture-seed".into()).unwrap();
        let scope = QaThreadScope::Source {
            source: source.clone(),
        };
        let answered = |turn_id: &str, finding: &str, completed_at| {
            let mut turn = QaTurn::queued(
                turn_id.into(),
                format!("{turn_id}-request"),
                "How far along is the seed?".into(),
            );
            turn.thread = Some(scope.clone());
            turn.state = QaTurnState::Answered;
            turn.completed_at = Some(completed_at);
            turn.reply = Some(finding.into());
            turn.findings.push(QaFinding::new(
                source.clone(),
                "Seed Actor Catalog".into(),
                finding.into(),
                0,
                finding.len() as u32,
                "2026-01-01T00:00:00Z".into(),
            ));
            turn
        };
        let assert_source = |runtime: &Runtime<State>, turn_id, expected, excluded| {
            assert!(runtime.find(SOURCES_CONTENT).is_some());
            let key = format!("inbox-qa-source-finding-{turn_id}-0");
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(key.as_str())
                    && element.text.as_deref() == Some(expected)
            }));
            assert!(!runtime.accessibility_json().to_string().contains(excluded));
        };
        for (size, recent_at) in [
            ((640.0, 480.0), COMPLETED_AT),
            ((1280.0, 800.0), COMPLETED_AT + 1),
        ] {
            let older = answered(FIRST, BEFORE, COMPLETED_AT);
            let newer = answered(SECOND, AFTER, recent_at);
            let mut runtime = qa_drawer(size, Some(older.clone()));
            runtime.update(|state, _| {
                state.seed_inbox_threads_fixture(
                    vec![fleetworks_contracts::chat::QaThread::new(
                        scope.clone(),
                        "Seed Actor Catalog".into(),
                        COMPLETED_AT * 1_000,
                    )],
                    vec![older.clone()],
                    scope.clone(),
                );
            });
            runtime.frame(0.75);
            press_disclosure(&mut runtime, SOURCES_TOGGLE, 1.0);
            assert_source(&runtime, FIRST, BEFORE, AFTER);

            runtime.update(|state, _| state.seed_inbox_qa_history_fixture(vec![newer.clone()]));
            runtime.frame(1.25);
            if recent_at == COMPLETED_AT {
                assert_source(&runtime, FIRST, BEFORE, AFTER);
            } else {
                assert!(runtime.find(SOURCES_CONTENT).is_none());
                assert_eq!(
                    runtime.state.displayed_inbox_qa_turn().unwrap().turn_id,
                    SECOND
                );
            }
            runtime.update(|state, _| state.seed_inbox_qa_history_fixture(vec![newer, older]));
            runtime.frame(1.5);
            assert!(runtime.find(SOURCES_CONTENT).is_none());
            assert_eq!(
                runtime.state.displayed_inbox_qa_turn().unwrap().turn_id,
                SECOND
            );
            press_disclosure(&mut runtime, SOURCES_TOGGLE, 1.75);
            assert_source(&runtime, SECOND, AFTER, BEFORE);

            press_disclosure(&mut runtime, SOURCES_BACK, 2.0);
            press_disclosure(&mut runtime, HISTORY_PREVIOUS, 2.25);
            assert_eq!(
                runtime.state.displayed_inbox_qa_turn().unwrap().turn_id,
                FIRST
            );
            press_disclosure(&mut runtime, SOURCES_TOGGLE, 2.5);
            assert_source(&runtime, FIRST, BEFORE, AFTER);
        }
    }

    #[test]
    fn jobs_detail_reopens_the_saved_job_from_its_notification() {
        use fleetworks_contracts::chat::QaThread;

        use crate::activity_triage::JOB_EXPLAIN;
        use crate::app::Page;

        const JOB_ID: &str = "fixture-actor-seed-progress";
        const ARCHIVED_REPLY: &str = "The previous check recorded 125 processed rows.";
        const NOTICE_REPLY: &str = "The selected job has now processed 250 actor rows.";
        let source = ChatSourceReference::new(ChatSourceKind::Job, JOB_ID.into()).unwrap();
        let scope = QaThreadScope::Source {
            source: source.clone(),
        };
        let title = fleetworks_contracts::job_display_name("actor_seed", "Actor catalog seed job");
        let heading = format!("{title}: {JOB_ID}");
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime =
                threaded_notice_drawer(size, State::fixture_show_triage_actor_seed_notice);
            runtime.update(|state, _| {
                state.page = Page::Jobs;
                state.sync_jobs_binding();
                state.select_activity_tab(crate::logs::ActivityTab::Jobs);
                state.backend.selected_job = Some(JOB_ID.into());
                state.backend.detail = crate::app::Load::Ready(
                    serde_json::from_value(serde_json::json!({
                        "job": {
                            "id": JOB_ID,
                            "app": "Workstation",
                            "title": "Actor catalog seed job",
                            "operation": "actor_seed",
                            "state": "running",
                            "phase": "seeding",
                            "error_summary": "",
                            "private_details_available": true,
                            "activity_actions_available": false,
                            "status_only": false,
                        },
                        "stages": [],
                        "private_details_available": true,
                        "activity_actions_available": false,
                    }))
                    .expect("fixture actor seed job detail"),
                );
                let mut retained = QaTurn::queued(
                    "fixture-retained-job-turn".into(),
                    "fixture-retained-job-request".into(),
                    "How far along is it?".into(),
                );
                retained.thread = Some(scope.clone());
                retained.state = QaTurnState::Answered;
                retained.reply = Some(ARCHIVED_REPLY.into());
                state.seed_inbox_threads_fixture(
                    vec![QaThread::new(
                        scope.clone(),
                        title.clone(),
                        1_767_225_600_000,
                    )],
                    vec![retained],
                    QaThreadScope::General,
                );
            });
            runtime.frame(0.25);
            let detail = runtime.state.backend.detail.clone();
            press_disclosure(&mut runtime, "inbox-item-1-explain", 0.25);
            assert!(runtime.find(EXPLAIN_PREVIEW).is_none());
            let from_notice = runtime
                .state
                .inbox_qa
                .pending
                .as_ref()
                .unwrap()
                .request
                .clone();
            assert_eq!(from_notice.question, "What happened with this job?");
            assert_eq!(from_notice.thread.as_ref(), Some(&scope));
            assert_eq!(from_notice.source.as_ref(), Some(&source));
            assert!(from_notice.job_notification);

            let mut accepted = QaTurn::queued(
                "fixture-job-notice-turn".into(),
                from_notice.request_id,
                from_notice.question,
            );
            accepted.thread = Some(scope.clone());
            accepted.state = QaTurnState::Answered;
            accepted.cursor = 3;
            accepted.reply = Some(NOTICE_REPLY.into());
            receive_fixture_qa_reply(&mut runtime, Reply::Submit(Ok(accepted.clone())));
            runtime.update(|state, tx| {
                state.inbox_qa.adopt(None);
                state.inbox_qa.replace_history(vec![accepted], tx.clock());
            });
            runtime.frame(0.25);
            assert!(runtime.find(QUESTION_ROW).is_none());
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains(NOTICE_REPLY));
            press_disclosure(&mut runtime, "workspace-route-return", 0.25);
            assert!(!runtime.state.inbox.open);
            runtime.update(|state, _| {
                state.select_activity_tab(crate::logs::ActivityTab::Jobs);
                state.backend.selected_job = Some(JOB_ID.into());
                state.backend.detail = detail;
            });
            runtime.frame(0.25);

            press_disclosure(&mut runtime, JOB_EXPLAIN, 0.25);
            let tree = runtime.accessibility_json().to_string();
            assert!(tree.contains(&heading));
            assert!(tree.contains("How far along is it?"));
            assert!(tree.contains("Waiting for the backend to accept this question."));
            assert!(runtime.find(QUESTION_ROW).is_some());
            assert!(runtime.find(ANSWER_ROW).is_some());
            assert!(runtime.find(EXPLAIN_PREVIEW).is_none());
            press_disclosure(&mut runtime, HISTORY_PREVIOUS, 0.25);
            assert!(runtime.find(QUESTION_ROW).is_some());
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains(ARCHIVED_REPLY));
            press_disclosure(&mut runtime, HISTORY_NEXT, 0.25);
            let from_jobs = &runtime.state.inbox_qa.pending.as_ref().unwrap().request;
            assert_eq!(from_jobs.question, "How far along is it?");
            assert_eq!(from_jobs.thread.as_ref(), Some(&scope));
            assert_eq!(from_jobs.source.as_ref(), Some(&source));
            assert!(!from_jobs.job_notification);

            press_disclosure(&mut runtime, "workspace-route-return", 0.25);
            assert!(!runtime.state.inbox.open);
            assert_eq!(runtime.state.workspace_route(), WorkspaceRoute::Jobs);
        }
    }

    #[test]
    fn readiness_shortcut_submits_to_its_thread_unless_the_source_is_removed() {
        const READINESS_ASK: &str = "inbox-item-1-explain";
        const QUESTION: &str = "What is the actor search status?";
        const GENERAL_REPLY: &str = "A separate reply in General.";
        let source =
            ChatSourceReference::new(ChatSourceKind::Readiness, "actor_search".into()).unwrap();
        let scope = QaThreadScope::Source {
            source: source.clone(),
        };
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime = threaded_notice_drawer(size, State::fixture_show_triage_notice);
            runtime.update(|state, _| state.inbox_qa.resume = true);
            press_disclosure(&mut runtime, READINESS_ASK, 0.25);
            assert!(runtime.find(EXPLAIN_PREVIEW).is_some());
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains("Actor search was unavailable: actor_search"));

            runtime.key(KeyEvent {
                key: Key::Text(QUESTION.into()),
                mods: Mods::default(),
            });
            runtime.frame(0.25);
            press_disclosure(&mut runtime, "inbox-qa-clear-source", 0.25);
            assert!(runtime.find(EXPLAIN_PREVIEW).is_none());
            assert!(runtime.state.inbox_qa.queued_explanation.is_none());
            assert_eq!(runtime.state.inbox_qa.draft.text, QUESTION);
            assert_eq!(runtime.state.inbox_qa.threads.scope, QaThreadScope::General);
            runtime.update(|state, _| state.inbox_qa.resume = false);
            assert!(runtime.find(COMPOSER).is_none());
            let (key, prompt) = runtime.state.inbox_starter_questions().next().unwrap();
            press_question_link(&mut runtime, &format!("inbox-qa-starter-{key}"), 0.25);
            let general = runtime
                .state
                .inbox_qa
                .pending
                .as_ref()
                .unwrap()
                .request
                .clone();
            assert_eq!(general.question, prompt);
            assert_eq!(general.thread, Some(QaThreadScope::General));
            assert!(general.source.is_none());
            assert!(!general.job_notification);

            let mut answer = QaTurn::queued(
                "fixture-general-turn".into(),
                general.request_id,
                general.question,
            );
            answer.thread = general.thread;
            answer.state = QaTurnState::Answered;
            answer.reply = Some(GENERAL_REPLY.into());
            receive_fixture_qa_reply(&mut runtime, Reply::Submit(Ok(answer)));
            runtime.frame(0.25);
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains(GENERAL_REPLY));

            runtime.update(|state, tx| {
                state.explain_inbox_source(
                    &source,
                    "Actor search was unavailable",
                    ExplainOrigin::Notification,
                    tx,
                );
            });
            runtime.frame(0.25);
            assert!(runtime.state.inbox_qa.draft.text.is_empty());
            assert!(runtime.find(EXPLAIN_PREVIEW).is_none());
            assert!(!runtime
                .accessibility_json()
                .to_string()
                .contains(GENERAL_REPLY));
            let scoped = &runtime.state.inbox_qa.pending.as_ref().unwrap().request;
            assert_eq!(scoped.question, "What happened with this readiness check?");
            assert_eq!(scoped.thread.as_ref(), Some(&scope));
            assert_eq!(scoped.source.as_ref(), Some(&source));
            assert!(!scoped.job_notification);
            assert!(runtime.find(QUESTION_ROW).is_some());
        }
    }

    fn threaded_notice_drawer(size: (f32, f32), show_notice: fn(&mut State)) -> Runtime<State> {
        let mut runtime = qa_drawer(size, None);
        runtime.update(|state, _| {
            state.fixture = false;
            assert!(state.sync_inbox_qa_binding());
            state.fixture = true;
            state.inbox = crate::inbox::Inbox::default();
            show_notice(state);
            state
                .connection
                .capabilities
                .as_mut()
                .unwrap()
                .features
                .extend([
                    QA_TRIAGE_FEATURE.into(),
                    QA_JOB_NOTIFICATION_LOGS_FEATURE.into(),
                ]);
            state.seed_inbox_threads_fixture(vec![], vec![], QaThreadScope::General);
        });
        runtime.frame(0.25);
        runtime
    }

    #[test]
    fn target_switch_retires_the_draft_and_stale_replay_cannot_replace_a_turn() {
        let mut state = crate::tests::registered_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        state.seed_inbox_qa_fixture(
            QaSettings::new(true, QaPhase::Ready, 1, 1, true),
            Some(turn(QaTurnState::Answered, 3)),
        );
        state.inbox_qa.adopt(Some(turn(QaTurnState::Running, 1)));
        assert_eq!(
            state.inbox_qa.latest.as_ref().unwrap().state,
            QaTurnState::Answered
        );
        state.fixture = false;
        assert!(state.sync_inbox_qa_binding());
        state.inbox_qa.draft = TextEdit::new("Discard this draft on target switch");
        state.inbox_qa.detach();
        assert!(!state.inbox_qa.draft.text.is_empty());

        state.connection.origin = TextEdit::new("https://other.example.test");
        assert!(state.sync_inbox_qa_binding());
        assert!(state.inbox_qa.draft.text.is_empty());
        assert!(state.inbox_qa.latest.is_none());
        assert!(!state.inbox_qa_visible());
    }

    fn replace_registration(state: &mut State, revoked: bool) {
        use fleetworks_contracts::connect::RegistrationReceipt;

        let previous = state.registration.context.as_ref().unwrap();
        let registration = if revoked {
            Err("Workstation registration was revoked".to_owned())
        } else {
            let receipt = RegistrationReceipt::new(
                previous.deployment_id.clone(),
                "replacement-workstation".to_owned(),
                "replacement-registration".to_owned(),
                None,
                1,
            );
            let context = RegisteredContext::new(
                receipt.clone(),
                1,
                1,
                previous.configuration_epoch.clone(),
                previous.access_epoch.clone(),
            )
            .expect("replacement registered context");
            Ok(crate::registration::Registered { receipt, context })
        };
        state.complete_registration(None, registration);
    }

    #[test]
    fn product_inspector_and_assistant_retire_together_on_authority_change() {
        use crate::app::Load;
        use fleetworks_contracts::analysis::AnalysisRow;

        const ROW: &str = "Private source row";
        const DRAFT: &str = "Previous owner follow-up";
        for (size, revoked) in [
            ((640.0, 480.0), true),
            ((640.0, 480.0), false),
            ((1280.0, 800.0), true),
            ((1280.0, 800.0), false),
        ] {
            let (mut view, scope) = leave_running_publication(size, true);
            view.update(|state, tx| {
                state.fixture = false;
                state.sync_inbox_qa_binding();
                state.fixture = true;
                assert!(state.inbox_qa.binding.as_ref().unwrap().matches(state));
                state.select_analysis_product_view(crate::analysis::ProductView::Evidence, tx);
                let modal = state.analysis.product_modal.as_mut().unwrap();
                modal.finding = Some(0);
                modal.mark = None;
                let Load::Ready(run) = &mut modal.run else {
                    panic!("published run");
                };
                let row = "csv-7".to_owned();
                run.findings[0].evidence = vec![row.clone()];
                state.analysis.evidence.insert(
                    row.clone(),
                    Load::Ready(AnalysisRow::new(row, vec![Some(ROW.into())])),
                );
                state.inbox_qa.draft = TextEdit::new(DRAFT);
                state
                    .inbox_qa
                    .scoped_drafts
                    .insert(scope.clone(), TextEdit::new(DRAFT));
            });
            view.frame(2.0);
            assert!(view.accessibility_json().to_string().contains(ROW));
            assert_eq!(
                view.state.inbox_qa.latest.as_ref().unwrap().thread.as_ref(),
                Some(&scope)
            );
            view.update(|state, tx| {
                let stale = Ticket {
                    epoch: state.connection.epoch,
                    origin_revision: state.origin_revision,
                    request_revision: state.inbox_qa.request_revision,
                };
                let mut late = turn(QaTurnState::Answered, 3);
                late.thread = Some(scope.clone());
                replace_registration(state, revoked);
                assert_ne!(state.inbox_qa.request_revision, stale.request_revision);
                state.receive_inbox_qa(stale, Reply::Latest(Ok(Some(late))), tx);
            });
            view.frame(2.5);
            assert!(view.state.analysis.product_modal.is_none());
            assert!(view.state.analysis.evidence.is_empty());
            let qa = &view.state.inbox_qa;
            assert!(qa.latest.is_none() && qa.source.is_none());
            assert!(qa.draft.text.is_empty() && qa.scoped_drafts.is_empty());
            let visible = view.accessibility_json().to_string();
            for private in [ROW, DRAFT, FINDING, "First revision draft", FIRST_FINDING] {
                assert!(!visible.contains(private));
            }
        }
    }

    #[test]
    fn product_inspector_and_assistant_retire_evidence_together_on_revision_change() {
        use crate::app::Load;
        use fleetworks_contracts::analysis::{AnalysisRow, DatasetKey};

        const ROW_ID: &str = "actor-7";
        const ROW_KEY: &str = "analysis-finding-0-evidence-0-row";
        const ROW: &str = "Previous revision actor source row";
        const CITATION: &str = "Previous revision assistant citation";
        const DRAFT: &str = "Previous revision unsent follow-up";
        const UNRELATED_DRAFT: &str = "Independent general draft";

        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let (mut view, scope) =
                leave_running_publication_for(size, true, Some(DatasetKey::Actors));
            press_disclosure(&mut view, crate::analysis::ASK_PRODUCT, 2.0);

            let mut answered = turn(QaTurnState::Answered, 3);
            answered.thread = Some(scope.clone());
            answered.reply = Some("Previous revision answer".to_owned());
            answered.findings = vec![QaFinding::new(
                scope.source().unwrap().clone(),
                CITATION.into(),
                ROW.into(),
                0,
                ROW.len() as u32,
                "2026-01-01T00:00:00Z".into(),
            )];
            view.update(|state, _| {
                state.fixture = false;
                state.sync_inbox_qa_binding();
                state.fixture = true;
                assert!(state.inbox_qa.binding.as_ref().unwrap().matches(state));
                state.inbox_qa.adopt(Some(answered.clone()));
                state.inbox_qa.draft = TextEdit::new(DRAFT);
                state
                    .inbox_qa
                    .scoped_drafts
                    .insert(QaThreadScope::General, TextEdit::new(UNRELATED_DRAFT));
            });
            view.frame(2.5);
            assert_eq!(view.state.inbox_qa.draft.text, DRAFT);
            press_disclosure(&mut view, SOURCES_TOGGLE, 2.75);
            assert!(view.find(FIXTURE_CITATION).is_some());
            assert!(view.accessibility_json().to_string().contains(CITATION));
            press_disclosure(&mut view, "workspace-route-return", 3.25);

            view.update(|state, tx| {
                state.select_analysis_product_evidence(0, tx);
                let modal = state.analysis.product_modal.as_mut().unwrap();
                let Load::Ready(run) = &mut modal.run else {
                    panic!("expected the old published run");
                };
                run.findings[0].evidence = vec![ROW_ID.into()];
                state.analysis.evidence.insert(
                    ROW_ID.into(),
                    Load::Ready(AnalysisRow::new(ROW_ID.into(), vec![Some(ROW.into())])),
                );
            });
            view.frame(3.75);
            assert!(view.find(ROW_KEY).is_some());
            assert!(view.accessibility_json().to_string().contains(ROW));
            assert_eq!(
                view.state.inbox_qa.latest.as_ref().unwrap().thread.as_ref(),
                Some(&scope)
            );

            view.update(|state, tx| {
                let stale = Ticket {
                    epoch: state.connection.epoch,
                    origin_revision: state.origin_revision,
                    request_revision: state.inbox_qa.request_revision,
                };
                let Load::Ready(datasets) = &state.analysis.datasets else {
                    panic!("expected the fixture catalog");
                };
                let mut datasets = datasets.clone();
                datasets
                    .iter_mut()
                    .find(|dataset| dataset.key == DatasetKey::Actors)
                    .unwrap()
                    .revision = "replacement-actor-revision".to_owned();
                state.accept_analysis_catalog(datasets);
                state.receive_inbox_qa(stale, Reply::Latest(Ok(Some(answered.clone()))), tx);
            });
            view.frame(4.0);
            assert!(view.find("evidence-inspector").is_some());
            assert!(view
                .find("analysis-finding-0-evidence-unavailable")
                .is_some());
            assert!(view.find(ROW_KEY).is_none());
            assert!(!view.accessibility_json().to_string().contains(ROW));

            let qa = &view.state.inbox_qa;
            assert!(qa.latest.is_none());
            assert_eq!(qa.draft.text, UNRELATED_DRAFT);
            assert!(!qa.scoped_drafts.contains_key(&scope));
            view.update(|state, tx| {
                state.open_workspace_route(WorkspaceRoute::Assistant, tx);
            });
            view.frame(4.25);
            assert!(view.find(FIXTURE_CITATION).is_none());
            let visible = view.accessibility_json().to_string();
            for retired in [CITATION, ROW, DRAFT, "Previous revision answer"] {
                assert!(!visible.contains(retired));
            }
        }
    }

    #[test]
    fn registration_change_retires_open_citations_and_drafts() {
        const PRIVATE_DRAFT: &str = "Unsent follow-up from the previous owner";
        for revoked in [false, true] {
            let answered = turn(QaTurnState::Answered, 3);
            let mut view = qa_drawer((640.0, 480.0), Some(answered.clone()));
            view.update(|state, _| {
                state.fixture = false;
                assert!(state.sync_inbox_qa_binding());
                state.fixture = true;
                state.inbox_qa.draft = TextEdit::new(PRIVATE_DRAFT);
                state
                    .inbox_qa
                    .scoped_drafts
                    .insert(QaThreadScope::General, TextEdit::new(PRIVATE_DRAFT));
            });
            view.frame(0.6);
            press_disclosure(&mut view, SOURCES_TOGGLE, 0.7);
            assert!(view.find(FIXTURE_CITATION).is_some());

            view.update(|state, tx| {
                let old_ticket = Ticket {
                    epoch: state.connection.epoch,
                    origin_revision: state.origin_revision,
                    request_revision: state.inbox_qa.request_revision,
                };
                replace_registration(state, revoked);
                state.receive_inbox_qa(old_ticket, Reply::Latest(Ok(Some(answered))), tx);
                assert!(state.inbox_qa.latest.is_none());
                assert!(state.inbox_qa.draft.text.is_empty());
                assert!(state.inbox_qa.scoped_drafts.is_empty());
            });
            view.frame(0.9);
            assert!(view.find(FIXTURE_CITATION).is_none());
            let visible = view.accessibility_json().to_string();
            assert!(!visible.contains(FINDING));
            assert!(!visible.contains(PRIVATE_DRAFT));
        }
    }

    #[test]
    fn shared_chat_ui_inbox_answer_helper_builds_without_panicking() {
        let kit = theme::kit();
        let message = chat_ui::ChatMessage {
            id: "inbox-qa-answer".into(),
            role: chat_ui::Role::Assistant,
            timestamp: Some("10:00 AM".into()),
            state: chat_ui::TurnState::Final,
            text: "Ready".into(),
            citations: Vec::new(),
        };
        let _ = chat_ui::inbox_answer(&message, None, None, None, &kit);
    }

    fn popout_key(runtime: &mut Runtime<State>, key: Key, now: f64) {
        runtime.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        runtime.frame(now);
    }

    fn assert_popout_focus(runtime: &Runtime<State>, key: &str) {
        assert!(
            runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(key) && element.focused && !element.exiting
            }),
            "expected keyboard focus on {key}"
        );
    }

    #[test]
    fn wide_assistant_tab_restores_focus_after_keyboard_close_and_escape() {
        const OPENER: &str = "inbox-qa-thread-job-fixture-popout-job";
        const SERVICES_TAB: &str = "inbox-tab-services";
        let mut runtime = qa_drawer((1440.0, 800.0), Some(turn(QaTurnState::Answered, 2)));
        runtime.on_key = crate::app::spec().on_key;
        let source = ChatSourceReference::new(ChatSourceKind::Job, "fixture-popout-job".into())
            .expect("fixture job");
        let scope = QaThreadScope::Source { source };
        let mut thread_turn = turn(QaTurnState::Answered, 2);
        thread_turn.thread = Some(scope.clone());
        thread_turn.reply = Some(
            "The actor catalog seed job is running. It has processed 250 of 1,000 actor rows."
                .into(),
        );
        thread_turn.response_time_ms = Some(1_625);
        runtime.update(|state, _| {
            state.seed_inbox_threads_fixture(
                vec![fleetworks_contracts::chat::QaThread::new(
                    scope.clone(),
                    "Seed Ingestion".into(),
                    1,
                )],
                vec![thread_turn],
                QaThreadScope::General,
            );
        });
        runtime.frame(0.75);

        press_disclosure(&mut runtime, "inbox-tab-assistant", 1.0);
        assert!(runtime.find("inbox-assistant-tab").is_some());
        assert!(runtime.find("inbox-qa-threads").is_some());

        press_disclosure(&mut runtime, OPENER, 1.5);
        assert!(runtime.find("inbox-scrim").is_none());
        assert_popout_focus(&runtime, inbox::CHAT_POPOUT_CLOSE);
        let (popout, _) = runtime
            .presented("inbox-chat-popout")
            .expect("side-docked chat popout should mount");
        assert!((popout[2] - 400.0).abs() < 0.5, "{popout:?}");
        let (scroll, _) = runtime
            .presented(crate::inbox::SCROLL)
            .expect("transcript scroll should mount inside popout");
        let (composer, _) = runtime
            .presented(COMPOSER)
            .expect("composer should mount inside popout");
        let scroll_count = runtime
            .elements()
            .iter()
            .filter(|element| element.key.as_deref() == Some(crate::inbox::SCROLL))
            .count();
        let composer_count = runtime
            .elements()
            .iter()
            .filter(|element| element.key.as_deref() == Some(COMPOSER))
            .count();
        assert_eq!(scroll_count, 1);
        assert_eq!(composer_count, 1);
        let inside = |child: [f32; 4], parent: [f32; 4]| {
            child[0] >= parent[0] - 1.0
                && child[1] >= parent[1] - 1.0
                && child[0] + child[2] <= parent[0] + parent[2] + 1.0
                && child[1] + child[3] <= parent[1] + parent[3] + 1.0
        };
        assert!(inside(scroll, popout));
        assert!(inside(composer, popout));
        let (answer, _) = runtime
            .presented("chat-message-inbox-qa-answer")
            .expect("answer bubble should mount inside popout");
        assert!(
            inside(answer, scroll),
            "the reply exceeds the side transcript: {answer:?} vs {scroll:?}",
        );

        popout_key(&mut runtime, Key::Text(" ".into()), 2.0);
        assert!(runtime.find("inbox-chat-popout").is_none());
        assert!(runtime.state.inbox.open);
        assert_popout_focus(&runtime, OPENER);

        popout_key(&mut runtime, Key::Text(" ".into()), 2.25);
        assert_popout_focus(&runtime, inbox::CHAT_POPOUT_CLOSE);
        popout_key(&mut runtime, Key::Escape, 2.5);
        assert!(runtime.find("inbox-chat-popout").is_none());
        assert_popout_focus(&runtime, OPENER);

        popout_key(&mut runtime, Key::Text(" ".into()), 2.75);
        press_disclosure(&mut runtime, SERVICES_TAB, 3.0);
        assert!(runtime.find("inbox-chat-popout").is_some());
        popout_key(&mut runtime, Key::Escape, 3.5);
        assert!(runtime.find("inbox-chat-popout").is_none());
        assert!(runtime.state.inbox.open);
        assert_popout_focus(&runtime, SERVICES_TAB);
    }

    #[test]
    fn compact_resize_keeps_inline_chat_and_retires_the_popout() {
        const WIDE: (f32, f32) = (900.0, 800.0);
        const COMPACT: (f32, f32) = (640.0, 480.0);
        const DRAFT: &str = "Retain this follow-up across resize";
        let mut runtime = qa_drawer(WIDE, Some(turn(QaTurnState::Answered, 2)));
        attach_ready_fixture_source(&mut runtime);
        runtime.on_key = crate::app::spec().on_key;
        press_disclosure(&mut runtime, "inbox-tab-assistant", 1.0);
        press_disclosure(&mut runtime, inbox::WORKSTATION_QA_TRIGGER, 1.5);
        assert_popout_focus(&runtime, inbox::CHAT_POPOUT_CLOSE);
        popout_key(&mut runtime, Key::Escape, 2.0);
        assert_popout_focus(&runtime, inbox::WORKSTATION_QA_TRIGGER);
        popout_key(&mut runtime, Key::Text(" ".into()), 2.25);
        assert!(runtime.find("inbox-chat-popout").is_some());
        runtime.update(|_, tx| tx.focus(COMPOSER, true));
        runtime.frame(2.5);
        popout_key(&mut runtime, Key::Text(DRAFT.into()), 2.75);
        assert_eq!(runtime.state.inbox_qa.draft.text, DRAFT);

        for size in [(850.0, 800.0), COMPACT] {
            runtime.set_viewport(size, 1.0);
            runtime.frame(3.0);
            runtime.frame(3.25);
            assert!(runtime.find("inbox-chat-popout").is_none(), "{size:?}");
            assert!(runtime.find(COMPOSER).is_some(), "{size:?}");
            assert_eq!(runtime.state.inbox_qa.draft.text, DRAFT);
        }

        runtime.set_viewport(WIDE, 1.0);
        runtime.frame(3.5);
        runtime.frame(3.75);
        assert!(runtime.find("inbox-chat-popout").is_none());
        assert!(runtime.find(inbox::WORKSTATION_QA_TRIGGER).is_some());
        press_disclosure(&mut runtime, inbox::WORKSTATION_QA_TRIGGER, 4.0);
        assert!(runtime.find("inbox-chat-popout").is_some());
        assert_eq!(runtime.state.inbox_qa.draft.text, DRAFT);

        runtime.set_viewport(COMPACT, 1.0);
        runtime.frame(4.5);
        runtime.frame(4.75);
        popout_key(&mut runtime, Key::Escape, 5.0);
        assert!(!runtime.state.inbox.open);
        assert_popout_focus(&runtime, "inbox-toggle");
        assert_eq!(runtime.state.inbox_qa.draft.text, DRAFT);
    }
}
