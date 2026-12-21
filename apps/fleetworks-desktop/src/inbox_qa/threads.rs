//! The threaded Inbox view and its scoped metadata requests.

use std::cell::Cell;
use std::rc::Rc;

use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::chat::QaDeleteThreadRequest;
use fleetworks_contracts::chat::QaOpenThreadRequest;
use fleetworks_contracts::chat::QaThread;
use fleetworks_contracts::chat::QaThreadScope;
use fleetworks_contracts::chat::QaTurn;
use fleetworks_contracts::chat::QA_MAX_THREADS;
use fleetworks_contracts::context::MutationContext;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::Client;
use fleetworks_contracts::ClientError;
use rune::El;
use rune::LiveRegion;
use rune::Tx;
use rune_kit::ControlSize;
use rune_kit::IconButton;
use rune_kit::IconButtonVariant;
use rune_kit::Kit;

use super::denied;
use super::hint;
use super::status_message;
use super::transcript_slide;
use super::Kind;
use super::QaStatus;
use super::SelectedSource;
use super::SourceOrigin;
use super::Ticket;
use super::TranscriptHistory;
use super::COMPOSER;
use crate::accessibility::ViewPreferences;
use crate::connection::GatewayEffects;
use crate::connection::RequestTask;
use crate::icons;
use crate::inbox;
use crate::material;
use crate::material::MetalFinish;
use crate::theme;
use crate::theme::StatusTone;
use crate::ui_components::ActionButton;
use crate::State;

pub(super) const THREAD_TOGGLE: &str = "inbox-qa-threads-toggle";
const THREAD_RETRY: &str = "inbox-qa-thread-retry";
pub(super) const COLLAPSED_THREADS: &str = "inbox-qa-collapsed-threads";
pub(super) const THREAD_TITLE: &str = "inbox-qa-thread-title";
pub(super) const THREADS_SCROLL: &str = "inbox-qa-threads-scroll";
const ASSISTANT_THREADS_SCROLL: &str = "inbox-assistant-threads-scroll";
const GENERAL_TITLE: &str = "General";
const GENERAL_ROW: &str = "inbox-qa-thread-general";

#[derive(Clone, Copy, Eq, PartialEq)]
enum ReadState {
    Needed,
    Ready,
    Failed,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Preview {
    Closed,
    Initial,
    Retry,
}

#[derive(Clone, Eq, PartialEq)]
struct DeleteTarget {
    scope: QaThreadScope,
    updated_at: i64,
}

impl DeleteTarget {
    fn from_thread(thread: &QaThread) -> Self {
        Self {
            scope: thread.scope.clone(),
            updated_at: thread.updated_at,
        }
    }

    fn matches(&self, thread: &QaThread) -> bool {
        self.scope == thread.scope && self.updated_at == thread.updated_at
    }
}

struct DeletingThread {
    target: DeleteTarget,
    _task: Option<RequestTask>,
}

pub(super) struct Threads {
    pub(super) scope: QaThreadScope,
    pub(super) title: String,
    pub(super) list_open: bool,
    /// The conversation entrance follows a return from the thread list.
    pub(super) returning: bool,
    pub(super) preview: Preview,
    saved_reply_offset: f32,
    assistant_list_scroll: Rc<Cell<f32>>,
    entries: Vec<QaThread>,
    fixture_turns: Vec<QaTurn>,
    inventory_loaded: bool,
    open_general_if_empty: bool,
    list_read: ReadState,
    history_read: ReadState,
    source_admitted: bool,
    opening: Option<QaOpenThreadRequest>,
    open_failed: bool,
    task: Option<RequestTask>,
    revision: u64,
    confirming_delete: Option<DeleteTarget>,
    deleting: Option<DeletingThread>,
    delete_error: Option<&'static str>,
    delete_revision: u64,
}

impl Default for Threads {
    fn default() -> Self {
        Self {
            scope: QaThreadScope::General,
            title: GENERAL_TITLE.into(),
            list_open: false,
            returning: false,
            preview: Preview::Closed,
            saved_reply_offset: 0.0,
            assistant_list_scroll: Rc::default(),
            entries: Vec::new(),
            fixture_turns: Vec::new(),
            inventory_loaded: false,
            open_general_if_empty: false,
            list_read: ReadState::Needed,
            history_read: ReadState::Needed,
            source_admitted: false,
            opening: None,
            open_failed: false,
            task: None,
            revision: 0,
            confirming_delete: None,
            deleting: None,
            delete_error: None,
            delete_revision: 0,
        }
    }
}

impl Threads {
    fn invalidate_request(&mut self) {
        self.task = None;
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) fn retire(&mut self) {
        self.invalidate_request();
        *self = Self {
            revision: self.revision,
            delete_revision: self.delete_revision.wrapping_add(1),
            ..Self::default()
        };
    }

    pub(super) fn retire_sources(&mut self, retired: impl Fn(&QaThreadScope) -> bool) {
        self.entries.retain(|entry| !retired(&entry.scope));
        self.fixture_turns
            .retain(|turn| !turn.thread.as_ref().is_some_and(&retired));
    }

    pub(super) fn detach(&mut self) {
        self.invalidate_request();
        self.entries.clear();
        self.inventory_loaded = false;
        self.list_read = ReadState::Needed;
        self.history_read = ReadState::Needed;
        self.source_admitted = false;
        self.open_failed = false;
        self.deleting = None;
        self.delete_revision = self.delete_revision.wrapping_add(1);
        self.close_list();
    }

    pub(super) fn close_list(&mut self) {
        self.list_open = false;
        self.returning = false;
        self.open_general_if_empty = false;
        self.confirming_delete = None;
        self.delete_error = None;
    }

    pub(super) fn can_submit(&self) -> bool {
        self.opening.is_none()
            && !self.awaiting_source_admission()
            && !self.is_deleting(&self.scope)
    }

    pub(super) fn awaiting_source_admission(&self) -> bool {
        self.scope.source().is_some() && !self.source_admitted
    }

    fn is_deleting(&self, scope: &QaThreadScope) -> bool {
        self.deleting
            .as_ref()
            .is_some_and(|deleting| &deleting.target.scope == scope)
    }

    fn refresh_entry(&mut self, thread: QaThread) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.scope == thread.scope)
        {
            *entry = thread;
        } else {
            self.entries.insert(0, thread);
            self.entries.truncate(QA_MAX_THREADS);
        }
        self.list_read = ReadState::Needed;
    }

    fn source_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.scope.source().is_some())
            .count()
    }
}

enum Request {
    List,
    Open(QaThreadScope, QaOpenThreadRequest),
    History(QaThreadScope),
    Delete(QaDeleteThreadRequest),
}

enum Reply {
    List(Result<Vec<QaThread>, ClientError>),
    Open(QaThreadScope, Result<QaThread, ClientError>),
    History(QaThreadScope, Result<Vec<QaTurn>, ClientError>),
    Delete(Result<(), ClientError>),
}

impl State {
    pub(super) fn supports_inbox_threads(&self) -> bool {
        self.permission(Permission::ReadWorkstationActivity)
            && self.assistant_settings_visible()
            && self
                .inbox_qa_settings()
                .is_some_and(|settings| settings.supports_threads)
    }

    pub(crate) fn inbox_threads_open(&self) -> bool {
        self.supports_inbox_threads() && self.inbox_qa.threads.list_open
    }

    pub(crate) fn visible_inbox_chat_opener(
        &self,
        opener: &inbox::ChatPopoutOpener,
    ) -> Option<String> {
        if !self.inbox_qa_visible() {
            return None;
        }
        match opener {
            inbox::ChatPopoutOpener::WorkstationQa if !self.supports_inbox_threads() => {
                Some(inbox::WORKSTATION_QA_TRIGGER.to_owned())
            }
            inbox::ChatPopoutOpener::Thread(scope) if self.supports_inbox_threads() => {
                let visible = *scope == QaThreadScope::General
                    || self
                        .inbox_qa
                        .threads
                        .entries
                        .iter()
                        .any(|entry| &entry.scope == scope);
                visible.then(|| thread_row_key(scope)).flatten()
            }
            _ => None,
        }
    }

    pub(crate) fn restore_inbox_assistant_list_scroll(&self, tx: &mut Tx) {
        tx.scroll_to_y(
            ASSISTANT_THREADS_SCROLL,
            self.inbox_qa.threads.assistant_list_scroll.get(),
        );
    }

    pub(crate) fn dismiss_inbox_threads(&mut self, tx: &mut Tx) -> bool {
        if !self.inbox_threads_open() {
            return false;
        }
        let threads = &mut self.inbox_qa.threads;
        threads.list_open = false;
        threads.returning = true;
        threads.open_general_if_empty = false;
        threads.confirming_delete = None;
        threads.delete_error = None;
        tx.scroll_to_y(inbox::SCROLL, threads.saved_reply_offset);
        tx.focus(THREAD_TOGGLE, tx.focus_visible());
        true
    }

    fn toggle_inbox_threads(&mut self, tx: &mut Tx) {
        if !self.inbox.open || !self.supports_inbox_threads() || self.dismiss_inbox_threads(tx) {
            return;
        }
        self.open_inbox_thread_library(false, tx);
    }

    fn open_inbox_thread_library(&mut self, open_general_if_empty: bool, tx: &mut Tx) {
        let qa = &mut self.inbox_qa;
        qa.cancel_queued_explanation();
        qa.threads.saved_reply_offset = qa.reply_scroll_offset.get();
        qa.threads.list_open = true;
        qa.threads.returning = false;
        qa.threads.open_general_if_empty = open_general_if_empty;
        qa.threads.list_read = ReadState::Needed;
        tx.focus(THREAD_TOGGLE, tx.focus_visible());
        self.poll_inbox_threads(tx.clock(), tx);
    }

    pub(crate) fn refresh_inbox_thread_list(&mut self, tx: &mut Tx) {
        if self.supports_inbox_threads() {
            self.inbox_qa.threads.list_read = ReadState::Needed;
            self.poll_inbox_threads(tx.clock(), tx);
        }
    }

    fn open_collapsed_inbox_threads(&mut self, tx: &mut Tx) {
        if !self.inbox.open || !self.inbox.transcript_collapsed || !self.supports_inbox_threads() {
            return;
        }
        let no_source_threads = self.inbox_qa.threads.source_count() == 0;
        let inventory_loaded = self.inbox_qa.threads.inventory_loaded;
        if no_source_threads && inventory_loaded {
            self.toggle_inbox_transcript(tx);
            self.open_general_from_shortcut(tx);
        } else if self.inbox_threads_open() {
            self.inbox_qa.threads.open_general_if_empty = !inventory_loaded;
            self.toggle_inbox_transcript(tx);
            tx.focus(THREAD_TOGGLE, tx.focus_visible());
        } else {
            self.inbox.transcript_collapsed = false;
            self.open_inbox_thread_library(!inventory_loaded, tx);
        }
    }

    fn open_general_from_shortcut(&mut self, tx: &mut Tx) {
        if self.inbox_qa.threads.scope != QaThreadScope::General {
            self.select_general_inbox_thread(tx);
        } else if !self.dismiss_inbox_threads(tx) {
            tx.focus(THREAD_TOGGLE, tx.focus_visible());
        }
    }

    pub(super) fn open_inbox_source_thread(
        &mut self,
        source: SelectedSource,
        finding_id: Option<&str>,
        tx: &mut Tx,
    ) -> bool {
        if self.inbox_qa.excluded_source(&source.reference) {
            return false;
        }
        let request = QaOpenThreadRequest::new(source.reference.clone()).ok();
        let request = if let Some(finding_id) = finding_id {
            request.and_then(|request| request.with_analysis_finding(finding_id).ok())
        } else if self.guided_inbox() {
            if self.inbox_qa.threads.opening.is_some() && !self.inbox_qa.threads.open_failed {
                return false;
            }
            let Ok(launch_id) = crate::platform::request_id() else {
                return false;
            };
            request.and_then(|request| request.with_launch_id(launch_id).ok())
        } else {
            request
        };
        let Some(request) = request else {
            return false;
        };
        let scope = request.scope();
        if self.inbox_qa.threads.is_deleting(&scope) {
            return false;
        }
        self.inbox.transcript_collapsed = false;
        self.select_inbox_thread(scope, Some(source), Some(request), tx);
        true
    }

    pub(super) fn select_general_inbox_thread(&mut self, tx: &mut Tx) {
        self.select_inbox_thread(QaThreadScope::General, None, None, tx);
    }

    fn select_listed_inbox_thread(&mut self, scope: &QaThreadScope, tx: &mut Tx) {
        if !self.inbox_threads_open() || self.inbox_qa.threads.is_deleting(scope) {
            return;
        }
        if scope == &self.inbox_qa.threads.scope {
            self.dismiss_inbox_threads(tx);
            return;
        }
        let source = self.listed_inbox_thread_source(scope);
        if scope != &QaThreadScope::General && source.is_none() {
            return;
        }
        self.select_inbox_thread(scope.clone(), source, None, tx);
    }

    fn select_tab_inbox_thread(&mut self, scope: &QaThreadScope, open_popout: bool, tx: &mut Tx) {
        if !self.supports_inbox_threads() || self.inbox_qa.threads.is_deleting(scope) {
            return;
        }
        if scope == &self.inbox_qa.threads.scope {
            if open_popout {
                self.inbox_qa.threads.close_list();
                self.inbox.transcript_collapsed = false;
                self.open_inbox_chat_popout(inbox::ChatPopoutOpener::Thread(scope.clone()), tx);
                self.restore_inbox_transcript_scroll(tx);
            } else {
                self.dismiss_inbox_threads(tx);
            }
            return;
        }
        let source = self.listed_inbox_thread_source(scope);
        if scope != &QaThreadScope::General && source.is_none() {
            return;
        }
        if open_popout {
            self.inbox.transcript_collapsed = false;
        }
        self.select_inbox_thread(scope.clone(), source, None, tx);
        if open_popout {
            self.open_inbox_chat_popout(inbox::ChatPopoutOpener::Thread(scope.clone()), tx);
        }
    }

    fn listed_inbox_thread_source(&self, scope: &QaThreadScope) -> Option<SelectedSource> {
        let source = scope.source()?;
        let entry = self
            .inbox_qa
            .threads
            .entries
            .iter()
            .find(|entry| &entry.scope == scope)?;
        Some(SelectedSource {
            reference: source.clone(),
            title: entry.title.clone(),
            origin: SourceOrigin::Selection,
        })
    }

    fn select_inbox_thread(
        &mut self,
        scope: QaThreadScope,
        source: Option<SelectedSource>,
        opening: Option<QaOpenThreadRequest>,
        tx: &mut Tx,
    ) {
        self.set_inbox_thread(scope, source, opening, tx.clock());
        if !self.inbox.transcript_collapsed {
            tx.scroll_to_y(inbox::SCROLL, 0.0);
            let focus = if self.permission(Permission::SubmitInteractive)
                && self.inbox_generator_ready()
                && self.can_type_inbox_question()
            {
                COMPOSER
            } else {
                THREAD_TOGGLE
            };
            tx.focus(focus, tx.focus_visible());
        }
        self.poll_inbox_threads(tx.clock(), tx);
    }

    pub(super) fn set_inbox_thread(
        &mut self,
        scope: QaThreadScope,
        source: Option<SelectedSource>,
        opening: Option<QaOpenThreadRequest>,
        now: f64,
    ) {
        let guided = self.guided_inbox();
        let qa = &mut self.inbox_qa;
        qa.cancel_queued_explanation();
        let same_scope = scope == qa.threads.scope;
        let preview = if source.is_some() && (!same_scope || qa.primary_turn().is_none()) {
            Preview::Initial
        } else {
            Preview::Closed
        };
        if !same_scope {
            qa.history = TranscriptHistory::default();
            let restored = qa
                .scoped_drafts
                .remove(&scope)
                .unwrap_or_else(|| rune::TextEdit::new(""));
            let mut previous = std::mem::replace(&mut qa.draft, restored);
            if guided
                && qa.threads.scope.source().is_some()
                && !previous.text.trim().is_empty()
                && qa.scoped_drafts.len() < QA_MAX_THREADS
            {
                // The active editor may hold a platform composition. Save only committed text.
                qa.scoped_drafts.insert(
                    qa.threads.scope.clone(),
                    rune::TextEdit::new(std::mem::take(&mut previous.text)),
                );
            }
        } else {
            qa.history.select(None);
        }
        qa.reset_transcript_view();
        qa.threads.invalidate_request();
        qa.threads.returning = qa.threads.list_open;
        qa.threads.list_open = false;
        qa.threads.open_general_if_empty = false;
        qa.threads.confirming_delete = None;
        qa.threads.delete_error = None;
        qa.threads.scope = scope;
        qa.threads.title = source
            .as_ref()
            .map_or(GENERAL_TITLE, |source| &source.title)
            .to_owned();
        qa.threads.preview = preview;
        // A saved row identifies the source. The companion still has to authorize its transcript.
        qa.threads.source_admitted = false;
        qa.threads.opening = opening;
        qa.threads.open_failed = false;
        qa.threads.history_read = ReadState::Needed;
        qa.source = source;
        qa.status = None;
        if self.fixture {
            let turns = qa.threads.fixture_turns.clone();
            let scope = qa.threads.scope.clone();
            qa.threads.opening = None;
            qa.apply_thread_history(&scope, turns, now);
        }
    }

    /// Install synthetic thread metadata and archived turns for production-view review.
    #[doc(hidden)]
    pub fn seed_inbox_threads_fixture(
        &mut self,
        entries: Vec<QaThread>,
        turns: Vec<QaTurn>,
        selected: QaThreadScope,
    ) {
        if !self.fixture {
            return;
        }
        let Some(settings) = &mut self.inbox_qa.settings else {
            return;
        };
        settings.supports_threads = true;
        self.inbox_qa.threads.entries = entries;
        self.inbox_qa.threads.fixture_turns = turns;
        self.inbox_qa.threads.inventory_loaded = true;
        self.inbox_qa.threads.list_read = ReadState::Ready;
        let source = self.listed_inbox_thread_source(&selected);
        self.set_inbox_thread(selected, source, None, self.clock);
    }

    /// Show the synthetic thread inventory without launching a companion request.
    #[doc(hidden)]
    pub fn fixture_show_inbox_threads(&mut self) {
        if self.fixture {
            self.inbox_qa.threads.list_open = true;
        }
    }

    fn retry_inbox_thread_history(&mut self, tx: &mut Tx) {
        let threads = &mut self.inbox_qa.threads;
        threads.open_failed = false;
        threads.history_read = ReadState::Needed;
        if tx.focused() == Some(THREAD_RETRY) && !self.inbox_contextual_surface() {
            tx.focus(THREAD_TOGGLE, tx.by_keys() || tx.focus_visible());
        }
        self.poll_inbox_threads(tx.clock(), tx);
    }

    fn can_delete_inbox_thread(&self, scope: &QaThreadScope) -> bool {
        self.supports_inbox_threads()
            && self.permission(Permission::SubmitInteractive)
            && self
                .inbox_qa_settings()
                .is_some_and(|settings| settings.supports_thread_deletion)
            && scope
                .source()
                .is_some_and(|source| self.permits_chat_source(source))
    }

    pub(crate) fn dismiss_inbox_thread_delete_confirmation(&mut self, tx: &mut Tx) -> bool {
        if !self.supports_inbox_threads() {
            return false;
        }
        let Some(target) = self.inbox_qa.threads.confirming_delete.take() else {
            return false;
        };
        self.inbox_qa.threads.delete_error = None;
        if let Some(row) = thread_row_key(&target.scope) {
            let trigger = format!("{row}-delete");
            tx.scroll_into_view(trigger.clone());
            tx.focus(trigger, tx.by_keys() || tx.focus_visible());
        }
        true
    }

    fn inbox_thread_delete_available(&self, target: &DeleteTarget) -> bool {
        let threads = &self.inbox_qa.threads;
        self.inbox.open
            && self.can_delete_inbox_thread(&target.scope)
            && threads.deleting.is_none()
            && threads.entries.iter().any(|entry| target.matches(entry))
    }

    fn request_inbox_thread_delete(&mut self, target: DeleteTarget, tx: &mut Tx) {
        if !self.inbox_thread_delete_available(&target) {
            return;
        }
        if let Some(row) = thread_row_key(&target.scope) {
            let cancel = format!("{row}-delete-cancel");
            tx.scroll_into_view(cancel.clone());
            tx.focus(cancel, tx.by_keys() || tx.focus_visible());
        }
        self.inbox_qa.threads.delete_error = None;
        self.inbox_qa.threads.confirming_delete = Some(target);
    }

    fn confirm_inbox_thread_delete(&mut self, target: DeleteTarget, tx: &mut Tx) {
        if !self.inbox_thread_delete_available(&target)
            || self.inbox_qa.threads.confirming_delete.as_ref() != Some(&target)
        {
            return;
        }
        let qa = &mut self.inbox_qa;
        if qa
            .active()
            .is_some_and(|turn| turn.thread.as_ref() == Some(&target.scope))
            || qa
                .pending
                .as_ref()
                .is_some_and(|pending| pending.request.thread.as_ref() == Some(&target.scope))
        {
            self.dismiss_inbox_thread_delete_confirmation(tx);
            self.inbox_qa.threads.delete_error =
                Some("Stop the answer in this thread before deleting it.");
            return;
        }
        let Some(context) = self.registration.context.as_ref() else {
            return;
        };
        let Ok(request) = QaDeleteThreadRequest::new(
            MutationContext::new(context),
            target.scope.clone(),
            target.updated_at,
        ) else {
            return;
        };
        let ticket = Ticket {
            epoch: self.connection.epoch,
            origin_revision: self.origin_revision,
            request_revision: qa.threads.delete_revision.wrapping_add(1),
        };
        let task = if self.fixture {
            None
        } else {
            self.services
                .as_ref()
                .zip(self.client.as_ref())
                .and_then(|(services, client)| {
                    if !client.is_local_ipc() {
                        return None;
                    }
                    let client = client.with_registered_context(context).ok()?;
                    services.inbox_threads(client, Request::Delete(request), ticket)
                })
        };
        if task.is_none() && !(cfg!(test) && self.fixture) {
            self.dismiss_inbox_thread_delete_confirmation(tx);
            self.inbox_qa.threads.delete_error =
                Some("Could not delete this chat thread. Try again.");
            return;
        }
        if let Some(row) = thread_row_key(&target.scope) {
            tx.focus(row, tx.focus_visible());
        }
        qa.threads.confirming_delete = None;
        qa.threads.delete_revision = ticket.request_revision;
        qa.threads.deleting = Some(DeletingThread {
            target,
            _task: task,
        });
    }

    fn receive_inbox_thread_delete(&mut self, result: Result<(), ClientError>, tx: &mut Tx) {
        let qa = &mut self.inbox_qa;
        let Some(deleting) = qa.threads.deleting.take() else {
            return;
        };
        // The mutation is bound to the listed version. Keep a newly opened version of the scope.
        let target = deleting.target;
        let current_version = qa
            .threads
            .entries
            .iter()
            .find(|entry| entry.scope == target.scope);
        let remove = result.is_ok() && current_version.is_none_or(|entry| target.matches(entry));
        if remove {
            qa.threads
                .entries
                .retain(|entry| entry.scope != target.scope);
        }
        if result.is_ok() {
            qa.threads
                .fixture_turns
                .retain(|turn| turn.thread.as_ref() != Some(&target.scope));
            if qa
                .latest
                .as_ref()
                .is_some_and(|turn| turn.thread.as_ref() == Some(&target.scope))
            {
                qa.adopt(None);
                if qa.request.as_ref().is_some_and(|request| {
                    matches!(request.kind, Kind::Latest | Kind::Events | Kind::Cancel)
                }) {
                    qa.request = None;
                    qa.request_revision = qa.request_revision.wrapping_add(1);
                }
                qa.request_resume();
            }
        }
        let focus_on_target =
            thread_row_key(&target.scope).is_some_and(|row| tx.focused() == Some(row.as_str()));
        let keep_list = qa.threads.list_open;
        if result.is_ok() && qa.threads.scope == target.scope {
            qa.history = TranscriptHistory::default();
            let scope = if remove {
                QaThreadScope::General
            } else {
                target.scope.clone()
            };
            let source = self.listed_inbox_thread_source(&scope);
            self.set_inbox_thread(scope, source, None, tx.clock());
            self.inbox_qa.threads.list_open = keep_list;
        }
        let threads = &mut self.inbox_qa.threads;
        threads.invalidate_request();
        threads.list_read = ReadState::Needed;
        threads.delete_error = result.err().map(|error| match error {
            ClientError::Status(409) => {
                "This chat thread changed. Review the refreshed list before trying again."
            }
            ClientError::Status(429) => "Stop the answer in this thread before deleting it.",
            _ if denied(error) => {
                "This registration is no longer authorized to delete this chat thread."
            }
            _ => "Could not delete this chat thread. Try again.",
        });
        let visible_list = self.shows_assistant_thread_list()
            || (self.inline_inbox_transcript_visible() && keep_list);
        if self.inbox.open && visible_list && focus_on_target {
            if remove {
                tx.focus(GENERAL_ROW, tx.focus_visible());
                tx.keep_on_screen(GENERAL_ROW);
            } else if let Some(row) = thread_row_key(&target.scope) {
                tx.focus(format!("{row}-delete"), tx.focus_visible());
            }
        }
        self.poll_inbox_threads(tx.clock(), tx);
    }

    pub(super) fn poll_inbox_threads(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.fixture || !self.supports_inbox_threads() || self.inbox_qa.threads.task.is_some() {
            return false;
        }
        let qa = &self.inbox_qa;
        let threads = &qa.threads;
        let transcript_list_open = threads.list_open || self.inbox.transcript_collapsed;
        let request = if let Some(opening) =
            threads.opening.as_ref().filter(|_| !threads.open_failed)
        {
            Request::Open(threads.scope.clone(), opening.clone())
        } else if !self.inbox.open {
            return false;
        } else if (transcript_list_open || self.shows_assistant_thread_list())
            && threads.list_read == ReadState::Needed
        {
            Request::List
        } else if transcript_list_open {
            return false;
        } else if threads.opening.is_none()
            && (threads.history_read == ReadState::Needed
                || (threads.history_read == ReadState::Ready && now >= qa.history.next_refresh_at))
        {
            Request::History(threads.scope.clone())
        } else {
            if threads.history_read == ReadState::Ready && qa.history.next_refresh_at > now {
                tx.wake_after(std::time::Duration::from_secs_f64(
                    qa.history.next_refresh_at - now,
                ));
            }
            return false;
        };
        self.dispatch_inbox_threads(request)
    }

    fn dispatch_inbox_threads(&mut self, request: Request) -> bool {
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
        let threads = &mut self.inbox_qa.threads;
        threads.revision = threads.revision.wrapping_add(1);
        let ticket = Ticket {
            epoch: self.connection.epoch,
            origin_revision: self.origin_revision,
            request_revision: threads.revision,
        };
        let Some(task) = services.inbox_threads(client, request, ticket) else {
            return false;
        };
        threads.task = Some(task);
        true
    }

    fn receive_inbox_threads(&mut self, ticket: Ticket, reply: Reply, tx: &mut Tx) {
        if ticket.epoch != self.connection.epoch
            || ticket.origin_revision != self.origin_revision
            || !self
                .inbox_qa
                .binding
                .as_ref()
                .is_some_and(|binding| binding.matches(self))
        {
            return;
        }
        let reply = match reply {
            Reply::Delete(result) => {
                if ticket.request_revision == self.inbox_qa.threads.delete_revision {
                    self.receive_inbox_thread_delete(result, tx);
                }
                return;
            }
            other => other,
        };
        if ticket.request_revision != self.inbox_qa.threads.revision {
            return;
        }
        self.inbox_qa.threads.task = None;
        if !self.supports_inbox_threads() {
            return;
        }
        let qa = &mut self.inbox_qa;
        match reply {
            Reply::List(Ok(mut entries)) => {
                entries.retain(|entry| {
                    !entry
                        .scope
                        .source()
                        .is_some_and(|source| qa.excluded_source(source))
                });
                qa.threads.entries = entries;
                if qa.threads.confirming_delete.as_ref().is_some_and(|target| {
                    !qa.threads.entries.iter().any(|entry| target.matches(entry))
                }) {
                    qa.threads.confirming_delete = None;
                }
                qa.threads.inventory_loaded = true;
                qa.threads.list_read = ReadState::Ready;
                if std::mem::take(&mut qa.threads.open_general_if_empty)
                    && qa.threads.source_count() == 0
                    && qa.threads.list_open
                    && self.inbox.open
                    && !self.inbox.transcript_collapsed
                {
                    self.open_general_from_shortcut(tx);
                }
            }
            Reply::List(Err(error)) if denied(error) => {
                self.retire_inbox_access(Some(tx));
                self.inbox_qa.status = Some(QaStatus::Conversation(status_message(error)));
            }
            Reply::List(Err(_)) => qa.threads.list_read = ReadState::Failed,
            Reply::Open(scope, result) if scope == qa.threads.scope => match result {
                Ok(thread) if scope == thread.scope => {
                    qa.threads.title.clone_from(&thread.title);
                    if let Some(source) = &mut qa.source {
                        source.title.clone_from(&thread.title);
                    }
                    qa.threads.refresh_entry(thread);
                    qa.threads.opening = None;
                    qa.threads.source_admitted = scope.source().is_some();
                    if self.inbox_contextual_surface()
                        && self.can_type_inbox_question()
                        && tx.focused() == Some(inbox::CLOSE_TOGGLE)
                    {
                        tx.focus(COMPOSER, tx.focus_visible());
                    }
                }
                Err(error) if unavailable(error) => self.drop_unavailable_thread(&scope, tx),
                _ => qa.threads.open_failed = true,
            },
            Reply::History(scope, result) if scope == qa.threads.scope => match result {
                Ok(turns) => qa.apply_thread_history(&scope, turns, tx.clock()),
                Err(error) if scope != QaThreadScope::General && unavailable(error) => {
                    self.drop_unavailable_thread(&scope, tx);
                }
                Err(error) if denied(error) => {
                    self.retire_inbox_access(Some(tx));
                    self.inbox_qa.status = Some(QaStatus::Conversation(status_message(error)));
                }
                Err(ClientError::Status(503)) if scope.source().is_some() => {
                    // This includes inference being off while our settings are still stale.
                    qa.threads.invalidate_request();
                    qa.threads.source_admitted = false;
                    qa.threads.history_read = ReadState::Failed;
                    qa.history = TranscriptHistory::default();
                    qa.reset_transcript_view();
                    if qa.latest.as_ref().and_then(|turn| turn.thread.as_ref()) == Some(&scope) {
                        qa.adopt(None);
                    }
                    qa.settings_refresh_required = true;
                    qa.next_settings_at = tx.clock();
                    tx.wake_after(std::time::Duration::ZERO);
                }
                Err(_) => qa.threads.history_read = ReadState::Failed,
            },
            _ => {}
        }
    }

    fn drop_unavailable_thread(&mut self, scope: &QaThreadScope, tx: &mut Tx) {
        let keep_list = self.inbox_qa.threads.list_open;
        self.inbox_qa
            .threads
            .entries
            .retain(|entry| &entry.scope != scope);
        // The thread and generation requests have independent tickets. Losing
        // permission must also invalidate a late answer from the generation slot.
        self.inbox_qa.revoke_thread_turn(scope);
        self.select_general_inbox_thread(tx);
        self.inbox_qa.scoped_drafts.remove(scope);
        if keep_list {
            self.inbox_qa.threads.list_open = true;
            if !self.inbox.transcript_collapsed {
                tx.focus(THREAD_TOGGLE, tx.focus_visible());
            }
        }
        self.inbox_qa.status = Some(QaStatus::Conversation(
            "This chat thread is no longer available.",
        ));
    }
}

fn unavailable(error: ClientError) -> bool {
    denied(error) || matches!(error, ClientError::Status(404 | 410))
}

impl super::InboxQa {
    fn revoke_thread_turn(&mut self, scope: &QaThreadScope) {
        let revoked = |thread: Option<&QaThreadScope>| thread == Some(scope);
        let active = self
            .latest
            .as_ref()
            .is_some_and(|turn| revoked(turn.thread.as_ref()));
        let pending = self
            .pending
            .as_ref()
            .is_some_and(|p| revoked(p.request.thread.as_ref()));
        if active {
            self.adopt(None);
        }
        if pending {
            self.pending = None;
        }
        if self
            .recovery
            .as_ref()
            .is_some_and(|r| revoked(r.request.thread.as_ref()))
        {
            self.recovery = None;
        }
        // A global latest read can return the revoked turn even before admission.
        // Keep settings mutations and work on other threads intact.
        let fence = self
            .request
            .as_ref()
            .map_or(active || pending, |request| match request.kind {
                Kind::Latest => true,
                Kind::Events | Kind::Cancel => active,
                Kind::Submit => pending,
                Kind::Settings | Kind::Update | Kind::History => false,
            });
        if fence {
            self.request = None;
            self.request_revision = self.request_revision.wrapping_add(1);
            self.request_resume();
        }
    }

    fn apply_thread_history(&mut self, scope: &QaThreadScope, turns: Vec<QaTurn>, now: f64) {
        let turns = turns
            .into_iter()
            .filter(|turn| turn.thread.as_ref() == Some(scope))
            .collect::<Vec<_>>();
        if (!turns.is_empty() || self.primary_turn().is_some())
            && self.threads.preview == Preview::Initial
        {
            self.threads.preview = Preview::Closed;
        }
        self.replace_history(turns, now);
        self.threads.history_read = ReadState::Ready;
        self.threads.source_admitted = scope.source().is_some();
    }
}

impl GatewayEffects {
    fn inbox_threads(
        &self,
        client: Client,
        request: Request,
        ticket: Ticket,
    ) -> Option<RequestTask> {
        let ui = self.ui.get()?.clone();
        let task = self.runtime.spawn(async move {
            let reply = match request {
                Request::List => Reply::List(client.qa_threads().await),
                Request::Open(scope, request) => {
                    Reply::Open(scope, client.open_qa_thread(&request).await)
                }
                Request::History(scope) => {
                    let result = client.qa_thread_history(&scope).await;
                    Reply::History(scope, result)
                }
                Request::Delete(request) => Reply::Delete(client.delete_qa_thread(&request).await),
            };
            ui.update(move |state, tx| state.receive_inbox_threads(ticket, reply, tx));
        });
        Some(RequestTask(task.abort_handle()))
    }
}

pub(super) fn toggle_button(state: &State, kit: &Kit) -> El {
    let list_open = state.inbox_threads_open();
    let (glyph, label) = if list_open {
        (&icons::CHEVRON_LEFT, "Back to conversation")
    } else {
        (&icons::CHAT_THREADS, "Chat threads")
    };
    IconButton::new(glyph)
        .variant(IconButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .label(label)
        .on_press_tx(State::toggle_inbox_threads)
        .build(kit)
        .key(THREAD_TOGGLE)
}

pub(super) fn collapsed_button(state: &State, kit: &Kit) -> El {
    let threads = &state.inbox_qa.threads;
    let label = if threads.inventory_loaded {
        match threads.source_count() {
            0 => "General Chat".to_owned(),
            count => format!("Threads: {count}"),
        }
    } else {
        "Threads".to_owned()
    };
    rune_kit::Button::new(label)
        .variant(rune_kit::ButtonVariant::Ghost)
        .control_size(ControlSize::Regular)
        .icon(&icons::CHAT_THREADS)
        .on_press_tx(State::open_collapsed_inbox_threads)
        .build(kit)
        .key(COLLAPSED_THREADS)
}

pub(super) fn tab_thread_list(
    state: &State,
    kit: &Kit,
    preferences: ViewPreferences,
    open_popout_on_select: bool,
) -> El {
    let (key, offset) = if open_popout_on_select {
        (
            ASSISTANT_THREADS_SCROLL,
            Rc::clone(&state.inbox_qa.threads.assistant_list_scroll),
        )
    } else {
        (
            THREADS_SCROLL,
            Rc::clone(&state.inbox_qa.disclosure_scroll_offset),
        )
    };
    rune::col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .on_scroll_offset(move |position| offset.set(position.offset[1]))
        .child(
            thread_list_content(state, kit, preferences, Some(open_popout_on_select)).padding(12.0),
        )
}

pub(super) fn library(state: &State, kit: &Kit, preferences: ViewPreferences) -> El {
    transcript_slide(
        thread_list_content(state, kit, preferences, None),
        -24.0,
        preferences,
    )
}

fn thread_list_content(
    state: &State,
    kit: &Kit,
    preferences: ViewPreferences,
    open_popout_on_select: Option<bool>,
) -> El {
    let threads = &state.inbox_qa.threads;
    let general = QaThreadScope::General;
    rune::col()
        .key("inbox-qa-threads")
        .role("region")
        .label("Chat threads")
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .children(threads.delete_error.map(|message| {
            hint(message, kit)
                .key("inbox-qa-thread-delete-error")
                .role("alert")
                .live_region(LiveRegion::Polite)
        }))
        .child(thread_row(
            &general,
            GENERAL_TITLE,
            None,
            state,
            kit,
            preferences,
            open_popout_on_select,
        ))
        .children(
            threads
                .entries
                .iter()
                .filter(|entry| entry.scope != general)
                .map(|entry| {
                    thread_row(
                        &entry.scope,
                        &entry.title,
                        Some(entry),
                        state,
                        kit,
                        preferences,
                        open_popout_on_select,
                    )
                }),
        )
        .children((threads.list_read == ReadState::Failed).then(|| {
            retry_notice(
                "Could not load chat threads.",
                "inbox-qa-thread-list-retry",
                State::refresh_inbox_thread_list,
                kit,
            )
        }))
        .children(
            (threads.list_read == ReadState::Needed && threads.entries.is_empty()).then(|| {
                hint("Loading chat threads", kit)
                    .role("status")
                    .live_region(LiveRegion::Polite)
            }),
        )
}

fn thread_row_key(scope: &QaThreadScope) -> Option<String> {
    match scope {
        QaThreadScope::General => Some(GENERAL_ROW.to_owned()),
        QaThreadScope::SourceInstance { instance_id, .. } => {
            Some(format!("inbox-qa-thread-instance-{instance_id}"))
        }
        QaThreadScope::Source { source, .. } => {
            let prefix = match source.kind {
                ChatSourceKind::Job => "job",
                ChatSourceKind::VigilObservation => return None,
                _ => "readiness",
            };
            Some(format!("inbox-qa-thread-{prefix}-{}", source.id))
        }
        _ => None,
    }
}

fn thread_row(
    scope: &QaThreadScope,
    title: &str,
    entry: Option<&QaThread>,
    state: &State,
    kit: &Kit,
    preferences: ViewPreferences,
    open_popout_on_select: Option<bool>,
) -> El {
    let Some(key) = thread_row_key(scope) else {
        return rune::row().a11y_hidden();
    };
    let threads = &state.inbox_qa.threads;
    let glyph = match scope {
        QaThreadScope::General => &icons::CHAT_THREADS,
        QaThreadScope::Source { source, .. } | QaThreadScope::SourceInstance { source, .. }
            if source.kind == ChatSourceKind::Job =>
        {
            &icons::JOBS
        }
        QaThreadScope::Source { .. } | QaThreadScope::SourceInstance { .. } => &icons::INBOX,
        _ => return rune::row().a11y_hidden(),
    };
    let selected = *scope == threads.scope;
    let leading = if selected {
        rune::icon(&icons::ARROW_LEFT, 14.0)
            .key(format!("{key}-current-arrow"))
            .rotate(std::f32::consts::PI)
            .color(theme::hex(theme::ACCENT))
    } else {
        rune::icon(glyph, 14.0).color(kit.c.icon_muted)
    };
    let active_pill = selected.then(|| {
        rune::row()
            .px(6.0)
            .py(2.0)
            .radius(999.0)
            .fill(StatusTone::Accent.bg())
            .border(1.0, StatusTone::Accent.border())
            .a11y_hidden()
            .child(
                rune::text("Active")
                    .font(kit.ty.text_xsmall_medium)
                    .color(StatusTone::Accent.fg()),
            )
    });
    let target = scope.clone();
    let selection = rune::row()
        .key(key.clone())
        .role("button")
        .label(title.to_owned())
        .description(if selected { "Current thread" } else { "" })
        .focusable(true)
        .focus_ring(2.0, 2.0, theme::hex(theme::ACCENT_HIGHLIGHT))
        .hover(theme::hex(theme::SURFACE_ELEVATED))
        .min_h(38.0)
        .grow(1.0)
        .min_w(0.0)
        .center_y()
        .px(10.0)
        .gap(8.0)
        .radius(10.0)
        .on_press_tx(move |state: &mut State, tx| {
            if let Some(open_popout) = open_popout_on_select {
                state.select_tab_inbox_thread(&target, open_popout, tx);
            } else {
                state.select_listed_inbox_thread(&target, tx);
            }
        })
        .child(leading.a11y_hidden())
        .child(
            rune::text(title)
                .font(kit.ty.small_medium)
                .color(kit.c.std_text)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .a11y_hidden(),
        )
        .children(active_pill);
    let selection = if selected {
        let (fill, border) = if preferences.matte() {
            (
                theme::hex(theme::SELECTION_SURFACE),
                theme::hex(theme::ACCENT_DEEP),
            )
        } else {
            (
                theme::hex(theme::SELECTION_SURFACE).alpha(0.84),
                theme::hex(theme::ACCENT).alpha(0.42),
            )
        };
        selection.fill(fill).border(1.0, border)
    } else {
        material::glass_panel(selection, preferences)
    };
    let delete_target = entry
        .filter(|entry| entry.updated_at > 0 && state.can_delete_inbox_thread(scope))
        .map(DeleteTarget::from_thread);
    let confirming = delete_target
        .as_ref()
        .is_some_and(|target| threads.confirming_delete.as_ref() == Some(target));
    let deleting = delete_target
        .as_ref()
        .is_some_and(|target| threads.is_deleting(&target.scope));
    let row = rune::row()
        .key(format!("{key}-row"))
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(6.0)
        .child(selection)
        .children(
            delete_target
                .as_ref()
                .filter(|_| !confirming || deleting)
                .map(|target| delete_thread_button(&key, title, target.clone(), threads, kit)),
        );
    if confirming && !deleting {
        if let Some(target) = delete_target {
            return rune::col().w_full().min_w(0.0).gap(6.0).child(row).child(
                delete_confirmation_card(&key, title, target, threads, kit, preferences),
            );
        }
    }
    row
}

fn delete_confirmation_card(
    row: &str,
    title: &str,
    target: DeleteTarget,
    threads: &Threads,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let disabled = threads.deleting.is_some();
    let delete_key = format!("{row}-delete");
    let confirm_key = format!("{delete_key}-confirm");
    let (fill, border) = if preferences.matte() {
        (
            theme::hex(theme::STATUS_ERR_BG),
            theme::hex(theme::STATUS_ERR_BORDER),
        )
    } else {
        (
            theme::hex(theme::STATUS_ERR_BG).alpha(0.86),
            theme::hex(theme::STATUS_ERR).alpha(0.38),
        )
    };
    let cancel = ActionButton::new("Cancel")
        .key(format!("{delete_key}-cancel"))
        .finish(MetalFinish::Gunmetal)
        .disabled(disabled)
        .on_press_tx(|state: &mut State, tx| {
            state.dismiss_inbox_thread_delete_confirmation(tx);
        })
        .build(kit, preferences, None);
    let ink = if disabled {
        theme::hex(theme::TEXT_DISABLED)
    } else {
        material::finish_ink(MetalFinish::FracturedDanger)
    };
    let confirm_content = rune::row()
        .role("button")
        .label(format!("Confirm delete thread: {title}"))
        .h(32.0)
        .px(14.0)
        .gap(6.0)
        .center()
        .focusable(!disabled)
        .disabled(disabled)
        .focus_ring(2.0, 2.0, theme::hex(theme::ACCENT_HIGHLIGHT))
        .child(rune::text("delete").font(kit.ty.ui_medium).color(ink));
    let tiles = material::texture_tiles(Some(&delete_key));
    let mut confirm = material::apply_liquid_metal(
        confirm_content,
        MetalFinish::FracturedDanger,
        disabled,
        false,
        preferences,
        None,
        tiles,
    )
    .key(confirm_key);
    if !disabled {
        confirm = confirm.on_press_tx(move |state: &mut State, tx| {
            state.confirm_inbox_thread_delete(target.clone(), tx)
        });
    }
    rune::col()
        .key(format!("{row}-delete-card"))
        .w_full()
        .min_w(0.0)
        .padding(10.0)
        .gap(8.0)
        .radius(12.0)
        .fill(fill)
        .border(1.0, border)
        .child(
            rune::text(format!("Delete \"{title}\" and its conversation?"))
                .font(kit.ty.small.lh(16.0))
                .color(theme::hex(theme::TEXT_PRIMARY))
                .wrap(),
        )
        .child(
            rune::row()
                .w_full()
                .justify_end()
                .center_y()
                .gap(8.0)
                .child(cancel)
                .child(confirm),
        )
}

fn delete_thread_button(
    row: &str,
    title: &str,
    target: DeleteTarget,
    threads: &Threads,
    kit: &Kit,
) -> El {
    let deleting = threads.is_deleting(&target.scope);
    let disabled = threads.deleting.is_some();
    let key = format!("{row}-delete");
    if deleting {
        rune_kit::Button::new(format!("Deleting thread: {title}"))
            .variant(rune_kit::ButtonVariant::Danger)
            .control_size(ControlSize::Regular)
            .label_with(move |font, ink| rune::text("Deleting…").font(font).color(ink))
            .disabled(disabled)
            .build(kit)
            .key(key)
    } else {
        IconButton::new(kit.glyph.close)
            .variant(IconButtonVariant::Ghost)
            .control_size(ControlSize::Regular)
            .label(format!("Delete thread: {title}"))
            .help("Delete chat thread")
            .disabled(disabled)
            .on_press_tx(move |state: &mut State, tx| {
                state.request_inbox_thread_delete(target.clone(), tx)
            })
            .build(kit)
            .key(key)
    }
}

fn conversation_problem(state: &State) -> Option<&'static str> {
    if !state.supports_inbox_threads() {
        return None;
    }
    let threads = &state.inbox_qa.threads;
    if threads.open_failed {
        Some("Could not open this chat thread.")
    } else if threads.history_read == ReadState::Failed {
        Some("Could not load this conversation.")
    } else {
        None
    }
}

pub(super) fn has_conversation_status(state: &State) -> bool {
    conversation_problem(state).is_some() || loading_conversation(state).is_some()
}

fn loading_conversation(state: &State) -> Option<&'static str> {
    if !state.supports_inbox_threads() {
        return None;
    }
    let threads = &state.inbox_qa.threads;
    if threads.opening.is_some() {
        Some("Opening chat thread")
    } else if threads.awaiting_source_admission() {
        Some("Checking access to this chat thread")
    } else {
        None
    }
}

pub(super) fn conversation_status(state: &State, kit: &Kit) -> Option<El> {
    if let Some(message) = conversation_problem(state) {
        let retry = rune_kit::Button::new("Retry")
            .variant(rune_kit::ButtonVariant::Ghost)
            .on_press_tx(State::retry_inbox_thread_history)
            .build(kit)
            .key(THREAD_RETRY);
        Some(
            super::execution::inline_issue(
                "Conversation unavailable",
                message,
                StatusTone::Warn,
                vec![retry],
                kit,
            )
            .key("inbox-qa-thread-load-status"),
        )
    } else {
        loading_conversation(state).map(|label| {
            hint(label, kit)
                .align(rune::Align::Center)
                .role("status")
                .live_region(LiveRegion::Polite)
        })
    }
}

fn retry_notice(message: &str, key: &'static str, retry: fn(&mut State, &mut Tx), kit: &Kit) -> El {
    rune::row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(6.0)
        .child(
            hint(message, kit)
                .grow(1.0)
                .role("status")
                .live_region(LiveRegion::Polite),
        )
        .child(
            rune_kit::Button::new("Retry")
                .variant(rune_kit::ButtonVariant::Ghost)
                .on_press_tx(retry)
                .build(kit)
                .key(key),
        )
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::chat::ChatSourceReference;
    use fleetworks_contracts::chat::QaPhase;
    use fleetworks_contracts::chat::QaSettings;
    use fleetworks_contracts::chat::QaTurnState;
    use fleetworks_workstation::native::BackendKind;
    use rune::Env;
    use rune::Runtime;
    use rune::TextEdit;

    use super::*;

    #[test]
    fn saved_source_requires_current_admission_and_revocation_fences_late_history() {
        const ANSWER: &str = "The saved job waited for an indexing worker.";
        let scope = QaThreadScope::Source {
            source: ChatSourceReference::new(ChatSourceKind::Job, "fixture-saved-job".into())
                .unwrap(),
        };
        let mut answer = QaTurn::queued(
            "fixture-saved-turn".into(),
            "fixture-saved-request".into(),
            "Why did the job wait?".into(),
        );
        answer.thread = Some(scope.clone());
        answer.state = QaTurnState::Answered;
        answer.reply = Some(ANSWER.into());

        let mut state = crate::tests::registered_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        state
            .connection
            .capabilities
            .as_mut()
            .unwrap()
            .permissions
            .push(Permission::SubmitInteractive);
        state.seed_inbox_qa_drawer_fixture();
        state.seed_inbox_qa_fixture(
            QaSettings::new(true, QaPhase::Ready, 1, 1, true),
            Some(answer.clone()),
        );
        state.seed_inbox_threads_fixture(
            vec![QaThread::new(scope.clone(), "Saved indexing job".into(), 1)],
            Vec::new(),
            QaThreadScope::General,
        );
        state.fixture = false;
        assert!(state.sync_inbox_qa_binding());
        state.fixture = true;
        state.fixture_show_inbox_threads();
        let mut runtime = Runtime::new(
            state,
            crate::app::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        runtime.update(|state, tx| {
            // Let the real list selection wait for a companion response.
            state.fixture = false;
            state.select_listed_inbox_thread(&scope, tx);
            state.fixture = true;
            state.inbox_qa.draft = TextEdit::new("When did it start?");
            state.send_inbox_question(tx);
        });
        runtime.frame(0.25);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Checking access to this chat thread"));
        assert!(!tree.contains(ANSWER));
        assert!(!runtime.state.can_send_inbox_qa());
        assert!(runtime.find(COMPOSER).is_none());
        assert!(runtime.state.inbox_qa.pending.is_none());
        assert_eq!(runtime.state.inbox_qa.threads.scope, scope);

        let ticket = Ticket {
            epoch: runtime.state.connection.epoch,
            origin_revision: runtime.state.origin_revision,
            request_revision: runtime.state.inbox_qa.threads.revision,
        };
        runtime.update(|state, tx| {
            state.receive_inbox_threads(
                ticket,
                Reply::History(scope.clone(), Ok(vec![answer.clone()])),
                tx,
            );
        });
        runtime.frame(0.5);
        assert!(runtime.state.can_send_inbox_qa());
        assert!(runtime.find(COMPOSER).is_some());
        assert!(runtime.accessibility_json().to_string().contains(ANSWER));

        runtime.update(|state, tx| {
            state.receive_inbox_threads(
                ticket,
                Reply::History(scope.clone(), Err(ClientError::Status(503))),
                tx,
            );
            state.receive_inbox_threads(
                ticket,
                Reply::History(scope.clone(), Ok(vec![answer.clone()])),
                tx,
            );
            state.send_inbox_question(tx);
        });
        runtime.frame(0.75);
        assert!(runtime.state.inbox_qa.settings.unwrap().enabled);
        assert!(runtime.state.inbox_qa.settings_refresh_required);
        assert!(!runtime.state.can_send_inbox_qa());
        assert!(runtime.find(COMPOSER).is_none());
        assert!(runtime.state.inbox_qa.pending.is_none());
        assert!(!runtime.accessibility_json().to_string().contains(ANSWER));

        let ticket = Ticket {
            request_revision: runtime.state.inbox_qa.threads.revision,
            ..ticket
        };
        runtime.update(|state, tx| {
            state.receive_inbox_threads(
                ticket,
                Reply::History(scope.clone(), Err(ClientError::Status(403))),
                tx,
            );
            state.receive_inbox_threads(
                ticket,
                Reply::History(scope.clone(), Ok(vec![answer])),
                tx,
            );
            state.send_inbox_question(tx);
        });
        runtime.frame(1.0);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("This chat thread is no longer available."));
        assert!(!tree.contains(ANSWER));
        assert!(runtime.find(COMPOSER).is_none());
        assert!(runtime.state.inbox_qa.pending.is_none());
        assert!(!runtime.state.inbox_qa.scoped_drafts.contains_key(&scope));
    }

    #[test]
    fn legacy_vigil_threads_and_replies_stay_out_of_workstation_assistant() {
        let mut state = crate::tests::registered_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        state.seed_inbox_qa_drawer_fixture();
        state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 1, 1, true), None);
        state.seed_inbox_threads_fixture(vec![], vec![], QaThreadScope::General);
        state.fixture = false;
        assert!(state.sync_inbox_qa_binding());
        state.fixture = true;
        let source =
            ChatSourceReference::new(ChatSourceKind::VigilObservation, "21".into()).unwrap();
        assert!(!state.can_ask_about_inbox_source(&source));
        let scope = QaThreadScope::Source { source };
        let ticket = Ticket {
            epoch: state.connection.epoch,
            origin_revision: state.origin_revision,
            request_revision: state.inbox_qa.threads.revision,
        };
        let saved = QaThread::new(QaThreadScope::General, "General".into(), 1);
        let hidden = QaThread::new(scope.clone(), "Vigil observation #21".into(), 2);
        state.receive_inbox_threads(
            ticket,
            Reply::List(Ok(vec![hidden, saved])),
            &mut Tx::default(),
        );
        let qa = &mut state.inbox_qa;
        assert_eq!(qa.threads.entries.len(), 1);
        assert_eq!(qa.threads.entries[0].scope, QaThreadScope::General);
        let mut turn = QaTurn::queued("saved-turn".into(), "saved-query".into(), "Status?".into());
        turn.thread = Some(scope);
        turn.state = QaTurnState::Answered;
        turn.reply = Some("Retained observation".into());
        qa.adopt(Some(turn.clone()));
        qa.replace_history(vec![turn], 0.0);
        assert!(qa.latest.is_none() && qa.history.turns.is_empty());
    }

    #[test]
    fn thread_inventory_denial_removes_saved_metadata_and_fences_an_inflight_reply() {
        const JOB_TITLE: &str = "Saved private job";
        const JOB_ID: &str = "fixture-private-job";
        const REPLY: &str = "Retained private answer";
        let mut state = crate::tests::registered_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        state.seed_inbox_qa_drawer_fixture();
        state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 1, 1, true), None);
        let scope = QaThreadScope::Source {
            source: ChatSourceReference::new(ChatSourceKind::Job, JOB_ID.into()).unwrap(),
        };
        let mut turn = QaTurn::queued("saved-turn".into(), "saved-query".into(), "Status?".into());
        turn.thread = Some(scope.clone());
        turn.state = QaTurnState::Answered;
        turn.reply = Some(REPLY.into());
        state.seed_inbox_threads_fixture(
            vec![QaThread::new(scope.clone(), JOB_TITLE.into(), 1)],
            vec![turn.clone()],
            scope,
        );
        state.fixture_show_inbox_threads();
        state.fixture = false;
        assert!(state.sync_inbox_qa_binding());
        state.fixture = true;
        let mut runtime = Runtime::new(
            state,
            crate::app::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        assert!(runtime.accessibility_json().to_string().contains(JOB_TITLE));

        runtime.update(move |state, tx| {
            let threads = Ticket {
                epoch: state.connection.epoch,
                origin_revision: state.origin_revision,
                request_revision: state.inbox_qa.threads.revision,
            };
            let latest = Ticket {
                request_revision: state.inbox_qa.request_revision,
                ..threads
            };
            state.receive_inbox_threads(threads, Reply::List(Err(ClientError::Status(403))), tx);
            state.receive_inbox_qa(latest, super::super::Reply::Latest(Ok(Some(turn))), tx);
        });
        runtime.frame(0.25);
        let qa = &runtime.state.inbox_qa;
        assert!(qa.threads.entries.is_empty() && qa.history.turns.is_empty());
        assert_eq!(qa.threads.scope, QaThreadScope::General);
        assert!(qa.source.is_none() && qa.latest.is_none());
        assert!(qa.settings_refresh_required && !qa.settings_loaded);
        let tree = runtime.accessibility_json().to_string();
        assert!(!tree.contains(JOB_TITLE) && !tree.contains(JOB_ID) && !tree.contains(REPLY));
    }

    #[tokio::test]
    async fn revocation_aborts_only_the_matching_generation_stream() {
        let source = |id: &str| QaThreadScope::Source {
            source: ChatSourceReference::new(ChatSourceKind::Job, id.into()).unwrap(),
        };
        let mut qa = super::super::InboxQa::default();
        let mut turn = QaTurn::queued("turn".into(), "request".into(), "Job status?".into());
        turn.thread = Some(source("active-job"));
        turn.state = QaTurnState::Running;
        qa.adopt(Some(turn));
        let stream = tokio::spawn(std::future::pending::<()>());
        qa.request = Some(super::super::InFlight {
            kind: Kind::Events,
            _task: RequestTask(stream.abort_handle()),
        });
        let revision = qa.request_revision;
        qa.revoke_thread_turn(&source("other-job"));
        assert!(qa.latest.is_some() && qa.request.is_some());
        assert_eq!(qa.request_revision, revision);
        qa.revoke_thread_turn(&source("active-job"));
        assert!(qa.latest.is_none() && qa.request.is_none());
        assert_ne!(qa.request_revision, revision);
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(2), stream)
                .await
                .expect("revoked stream did not stop")
                .unwrap_err()
                .is_cancelled()
        );
    }

    #[test]
    fn thread_history_retry_recovers_and_revoked_source_disappears() {
        const JOB_ID: &str = "fixture-thread-job";
        const TITLE: &str = "Index Job";
        const SAVED_REPLY: &str = "The job was waiting for an indexing worker.";
        const RECOVERED_REPLY: &str = "The job is now running.";
        let source = ChatSourceReference::new(ChatSourceKind::Job, JOB_ID.into()).unwrap();
        let scope = QaThreadScope::Source { source };
        let history = |turn_id: &str, reply: &str| {
            let mut turn = QaTurn::queued(
                turn_id.into(),
                format!("{turn_id}-request"),
                "Job status?".into(),
            );
            turn.thread = Some(scope.clone());
            turn.state = QaTurnState::Answered;
            turn.reply = Some(reply.into());
            turn
        };
        let receive = |runtime: &mut Runtime<State>, reply| {
            runtime.update(move |state, tx| {
                let ticket = Ticket {
                    epoch: state.connection.epoch,
                    origin_revision: state.origin_revision,
                    request_revision: state.inbox_qa.threads.revision,
                };
                state.receive_inbox_threads(ticket, reply, tx);
            });
            runtime.frame(0.25);
        };
        let press = |runtime: &mut Runtime<State>, key: &'static str| {
            runtime.update(|_, tx| {
                tx.scroll_into_view(key);
                tx.focus(key, true);
            });
            runtime.frame(0.25);
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(key)
                    && element.focused
                    && element.visible == element.rect
            }));
            runtime.key(rune::KeyEvent {
                key: rune::Key::Text(" ".into()),
                mods: rune::Mods::default(),
            });
            runtime.frame(0.25);
        };

        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = crate::tests::registered_fixture();
            state.backend_kind = BackendKind::Local;
            state.connection.origin = TextEdit::new("local://embedded");
            state.accessibility.fixture_override =
                Some(crate::accessibility::FixtureAccessibility {
                    reduced_motion: true,
                    ..Default::default()
                });
            state.seed_inbox_qa_drawer_fixture();
            state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 1, 1, true), None);
            state.seed_inbox_threads_fixture(
                vec![QaThread::new(scope.clone(), TITLE.into(), 1)],
                vec![history("fixture-saved-turn", SAVED_REPLY)],
                scope.clone(),
            );
            state.fixture = false;
            assert!(state.sync_inbox_qa_binding());
            state.fixture = true;
            let mut runtime = Runtime::new(
                state,
                crate::app::view,
                size,
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.frame(0.25);

            receive(
                &mut runtime,
                Reply::History(scope.clone(), Err(ClientError::Timeout)),
            );
            let tree = runtime.accessibility_json().to_string();
            assert!(tree.contains("Could not load this conversation."));
            assert!(tree.contains(SAVED_REPLY));
            press(&mut runtime, THREAD_RETRY);
            assert!(runtime.state.inbox_qa.threads.history_read == ReadState::Needed);
            assert_eq!(runtime.state.inbox_qa.threads.scope, scope);
            assert!(runtime.state.inbox_qa.pending.is_none());
            assert!(runtime.find(THREAD_RETRY).is_none());
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(THREAD_TOGGLE) && element.focused
            }));

            receive(
                &mut runtime,
                Reply::History(
                    scope.clone(),
                    Ok(vec![history("fixture-recovered-turn", RECOVERED_REPLY)]),
                ),
            );
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains(RECOVERED_REPLY));
            assert_eq!(runtime.state.inbox_qa.threads.scope, scope);

            let mut active = history("fixture-live-turn", "Late answer");
            active.state = QaTurnState::Running;
            active.reply = None;
            active.provisional_reply = Some("Private draft".into());
            runtime.update(move |state, _| state.inbox_qa.adopt(Some(active)));
            let stale = Ticket {
                epoch: runtime.state.connection.epoch,
                origin_revision: runtime.state.origin_revision,
                request_revision: runtime.state.inbox_qa.request_revision,
            };
            receive(
                &mut runtime,
                Reply::History(scope.clone(), Err(ClientError::Status(403))),
            );
            assert!(runtime.state.inbox_qa.latest.is_none());
            let late = history("fixture-live-turn", "Late answer");
            runtime.update(move |state, tx| {
                state.receive_inbox_qa(stale, super::super::Reply::Latest(Ok(Some(late))), tx);
            });
            runtime.frame(0.25);
            assert!(runtime.state.inbox_qa.latest.is_none());
            let tree = runtime.accessibility_json().to_string();
            assert!(tree.contains("This chat thread is no longer available."));
            assert!(!tree.contains(TITLE));
            assert!(!tree.contains(RECOVERED_REPLY));
            assert_eq!(runtime.state.inbox_qa.threads.scope, QaThreadScope::General);
            assert!(runtime.state.inbox_qa.source.is_none());
            press(&mut runtime, THREAD_TOGGLE);
            assert!(runtime.find("inbox-qa-threads").is_some());
            assert!(runtime
                .find("inbox-qa-thread-job-fixture-thread-job")
                .is_none());
        }
    }

    #[test]
    fn thread_delete_requires_distinct_confirmation_and_reconciles_the_selected_thread() {
        const JOB: &str = "inbox-qa-thread-job-fixture-deletion-job";
        const JOB_ARROW: &str = "inbox-qa-thread-job-fixture-deletion-job-current-arrow";
        const JOB_DELETE: &str = "inbox-qa-thread-job-fixture-deletion-job-delete";
        const CANCEL: &str = "inbox-qa-thread-job-fixture-deletion-job-delete-cancel";
        const CONFIRM: &str = "inbox-qa-thread-job-fixture-deletion-job-delete-confirm";
        const ERROR: &str = "inbox-qa-thread-delete-error";
        const READINESS: &str = "inbox-qa-thread-readiness-actor_search";
        let job = QaThreadScope::Source {
            source: ChatSourceReference::new(ChatSourceKind::Job, "fixture-deletion-job".into())
                .unwrap(),
        };
        let readiness = QaThreadScope::Source {
            source: ChatSourceReference::new(ChatSourceKind::Readiness, "actor_search".into())
                .unwrap(),
        };
        let assert_focused = |runtime: &Runtime<State>, key: &str| {
            assert!(
                runtime.elements().iter().any(|element| {
                    element.key.as_deref() == Some(key)
                        && element.focused
                        && element.visible == element.rect
                }),
                "expected visible focus on {key}"
            );
        };
        let press = |runtime: &mut Runtime<State>, key| {
            runtime.key(rune::KeyEvent {
                key,
                mods: rune::Mods::default(),
            });
            runtime.frame(0.25);
        };
        let space = || rune::Key::Text(" ".into());
        let receive_delete = |runtime: &mut Runtime<State>, revision, result| {
            runtime.update(|state, tx| {
                let ticket = Ticket {
                    epoch: state.connection.epoch,
                    origin_revision: state.origin_revision,
                    request_revision: revision,
                };
                state.receive_inbox_threads(ticket, Reply::Delete(result), tx);
            });
            runtime.frame(0.25);
        };
        for (size, assistant_tab) in [
            ((640.0, 480.0), false),
            ((1440.0, 800.0), false),
            ((1440.0, 800.0), true),
        ] {
            let mut state = crate::tests::registered_fixture();
            state.backend_kind = BackendKind::Local;
            state.connection.origin = TextEdit::new("local://embedded");
            state
                .connection
                .capabilities
                .as_mut()
                .unwrap()
                .permissions
                .push(Permission::SubmitInteractive);
            state.seed_inbox_qa_drawer_fixture();
            let mut settings = QaSettings::new(true, QaPhase::Ready, 1, 1, true);
            settings.supports_thread_deletion = true;
            let mut old = QaTurn::queued(
                "fixture-old-turn".into(),
                "fixture-old-request".into(),
                "How far along?".into(),
            );
            old.thread = Some(job.clone());
            old.state = QaTurnState::Answered;
            old.reply = Some("The job recorded twenty rows.".into());
            state.seed_inbox_qa_fixture(settings, Some(old.clone()));
            let other = QaThread::new(readiness.clone(), "Actor Search".into(), 1_767_225_600_000);
            state.seed_inbox_threads_fixture(
                vec![
                    QaThread::new(job.clone(), "Index Job".into(), 1_767_225_601_000),
                    other.clone(),
                ],
                vec![old],
                job.clone(),
            );
            state.fixture_show_inbox_threads();
            if assistant_tab {
                state.inbox_qa.close_thread_list();
                state.inbox.tab = inbox::DrawerTab::Assistant;
            }
            state.fixture = false;
            assert!(state.sync_inbox_qa_binding());
            state.fixture = true;
            let mut runtime = Runtime::new(
                state,
                crate::app::view,
                size,
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.on_key = crate::app::spec().on_key;
            runtime.reduced_motion = true;
            runtime.frame(0.0);
            runtime.frame(0.25);

            assert!(runtime.find(JOB_ARROW).is_some());
            assert!(runtime.find(&format!("{GENERAL_ROW}-delete")).is_none());
            assert!(runtime.find(&format!("{READINESS}-delete")).is_some());
            runtime.update(|_, tx| {
                tx.focus(JOB_DELETE, true);
                tx.scroll_into_view(JOB_DELETE);
            });
            runtime.frame(0.25);
            assert_focused(&runtime, JOB_DELETE);
            press(&mut runtime, space());
            assert_focused(&runtime, CANCEL);
            assert_eq!(runtime.state.inbox_threads_open(), !assistant_tab);
            assert!(runtime.state.inbox_qa.threads.deleting.is_none());
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(CONFIRM)
                    && element.label.as_deref() == Some("Confirm delete thread: Index Job")
            }));
            runtime.repeat_key(rune::KeyEvent {
                key: space(),
                mods: rune::Mods::default(),
            });
            runtime.frame(0.25);
            assert_focused(&runtime, CANCEL);
            assert!(runtime.state.inbox_qa.threads.deleting.is_none());
            press(&mut runtime, space());
            assert!(runtime.find(CONFIRM).is_none());
            assert_focused(&runtime, JOB_DELETE);

            press(&mut runtime, space());
            assert_focused(&runtime, CANCEL);
            press(&mut runtime, rune::Key::Escape);
            assert!(runtime.find(CONFIRM).is_none());
            assert_focused(&runtime, JOB_DELETE);
            assert_eq!(runtime.state.inbox_threads_open(), !assistant_tab);

            press(&mut runtime, space());
            assert_focused(&runtime, CANCEL);
            press(&mut runtime, rune::Key::Tab);
            assert_focused(&runtime, CONFIRM);
            press(&mut runtime, space());
            let old_revision = runtime.state.inbox_qa.threads.delete_revision;
            let pending = runtime.state.inbox_qa.threads.deleting.as_ref().unwrap();
            assert_eq!(pending.target.scope, job);
            assert_eq!(pending.target.updated_at, 1_767_225_601_000);
            assert!(runtime.find(JOB).is_some());
            receive_delete(&mut runtime, old_revision, Err(ClientError::Status(409)));
            assert!(runtime.find(ERROR).is_some());
            assert!(runtime.state.inbox_qa.threads.list_read == ReadState::Needed);
            assert!(runtime.find(JOB).is_some());
            assert_eq!(runtime.state.inbox_qa.threads.scope, job);
            assert_focused(&runtime, JOB_DELETE);

            runtime.update(|state, tx| {
                let ticket = Ticket {
                    epoch: state.connection.epoch,
                    origin_revision: state.origin_revision,
                    request_revision: state.inbox_qa.threads.revision,
                };
                let updated = QaThread::new(job.clone(), "Index Job".into(), 1_767_225_602_000);
                state.receive_inbox_threads(ticket, Reply::List(Ok(vec![updated, other])), tx);
            });
            runtime.frame(0.25);
            press(&mut runtime, space());
            assert_focused(&runtime, CANCEL);
            press(&mut runtime, rune::Key::Tab);
            assert_focused(&runtime, CONFIRM);
            press(&mut runtime, space());
            let revision = runtime.state.inbox_qa.threads.delete_revision;
            let pending = runtime.state.inbox_qa.threads.deleting.as_ref().unwrap();
            assert_eq!(pending.target.updated_at, 1_767_225_602_000);
            receive_delete(&mut runtime, old_revision, Ok(()));
            assert!(runtime.state.inbox_qa.threads.deleting.is_some());
            assert!(runtime.find(JOB).is_some());
            receive_delete(&mut runtime, revision, Ok(()));
            assert_eq!(runtime.state.inbox_threads_open(), !assistant_tab);
            assert!(runtime.find(JOB).is_none());
            assert!(runtime.find(READINESS).is_some());
            assert!(runtime
                .find("inbox-qa-thread-general-current-arrow")
                .is_some());
            assert!(runtime.state.inbox_qa.latest.is_none());
            assert!(runtime.state.inbox_qa.source.is_none());
            assert!(runtime
                .elements()
                .iter()
                .any(|element| { element.key.as_deref() == Some(GENERAL_ROW) && element.focused }));
        }
    }

    #[test]
    fn shortcut_waits_for_the_matching_thread_and_ready_worker() {
        use fleetworks_contracts::chat::QA_TRIAGE_FEATURE;

        use crate::inbox_qa::ExplainOrigin;

        let mut state = crate::tests::registered_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        state.seed_inbox_qa_drawer_fixture();
        let capabilities = state.connection.capabilities.as_mut().unwrap();
        capabilities.features.push(QA_TRIAGE_FEATURE.into());
        capabilities.permissions.push(Permission::SubmitInteractive);
        state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Starting, 1, 1, true), None);
        state.seed_inbox_threads_fixture(vec![], vec![], QaThreadScope::General);
        state.fixture = false;
        assert!(state.sync_inbox_qa_binding());
        state.fixture = true;
        let source = ChatSourceReference::new(ChatSourceKind::Readiness, "actor_search".into())
            .expect("fixture readiness");
        let scope = QaThreadScope::Source {
            source: source.clone(),
        };
        let mut runtime = Runtime::new(
            state,
            crate::app::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.update(|state, tx| {
            // Retain the real opening fence while injecting the companion's reply below.
            state.fixture = false;
            state.explain_inbox_source(&source, "Actor search", ExplainOrigin::Notification, tx);
            state.fixture = true;
            assert!(state.inbox_qa.threads.opening.is_some());
            assert!(state.inbox_qa.pending.is_none());
            let ticket = Ticket {
                epoch: state.connection.epoch,
                origin_revision: state.origin_revision,
                request_revision: state.inbox_qa.threads.revision,
            };
            state.explain_inbox_source(&source, "Actor search", ExplainOrigin::Notification, tx);
            assert_eq!(state.inbox_qa.threads.revision, ticket.request_revision);
            let mut ready = QaSettings::new(true, QaPhase::Ready, 2, 1, true);
            ready.supports_threads = true;
            state.inbox_qa.apply_settings(ready, tx.clock());
            assert!(!state.submit_queued_inbox_explanation(tx));
            assert!(state.inbox_qa.pending.is_none());

            let mut starting = ready;
            starting.phase = QaPhase::Starting;
            state.inbox_qa.apply_settings(starting, tx.clock());
            let thread = QaThread::new(scope.clone(), "Actor Search".into(), 1);
            state.receive_inbox_threads(ticket, Reply::Open(scope.clone(), Ok(thread)), tx);
            assert!(state.inbox_qa.threads.opening.is_none());
            assert!(!state.submit_queued_inbox_explanation(tx));
            assert!(state.inbox_qa.pending.is_none());

            state.inbox_qa.apply_settings(ready, tx.clock());
            assert!(state.submit_queued_inbox_explanation(tx));
            let pending = &state.inbox_qa.pending.as_ref().unwrap().request;
            assert_eq!(pending.thread.as_ref(), Some(&scope));
            assert_eq!(pending.source.as_ref(), Some(&source));
            assert_eq!(pending.question, "What happened with this readiness check?");
            assert!(!state.submit_queued_inbox_explanation(tx));
        });
    }

    #[test]
    fn a_failed_guided_open_does_not_block_a_new_source_action() {
        use fleetworks_contracts::chat::QA_TRIAGE_FEATURE;

        use crate::inbox_qa::ExplainOrigin;

        let mut state = crate::tests::registered_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        let capabilities = state.connection.capabilities.as_mut().unwrap();
        capabilities.features.push(QA_TRIAGE_FEATURE.into());
        capabilities.permissions.push(Permission::SubmitInteractive);
        state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 1, 1, true), None);
        state.seed_inbox_threads_fixture(vec![], vec![], QaThreadScope::General);
        state.fixture_enable_guided_inbox();
        state.fixture = false;
        assert!(state.sync_inbox_qa_binding());
        state.fixture = true;
        let mut runtime = Runtime::new(
            state,
            crate::app::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        let former =
            ChatSourceReference::new(ChatSourceKind::Job, "fixture-job-one".into()).unwrap();
        let next = ChatSourceReference::new(ChatSourceKind::Job, "fixture-job-two".into()).unwrap();
        runtime.update(|state, tx| {
            state.fixture = false;
            state.explain_inbox_source(&former, "First job", ExplainOrigin::Job, tx);
            state.fixture = true;
            let scope = state.inbox_qa.threads.opening.as_ref().unwrap().scope();
            assert_eq!(scope.source(), Some(&former));
            let ticket = Ticket {
                epoch: state.connection.epoch,
                origin_revision: state.origin_revision,
                request_revision: state.inbox_qa.threads.revision,
            };
            state.receive_inbox_threads(ticket, Reply::Open(scope, Err(ClientError::Timeout)), tx);
        });
        runtime.frame(1.0);
        assert!(runtime.find("inbox-qa-thread-retry").is_some());
        runtime.update(|state, tx| {
            state.close_inbox(tx);
            state.fixture = false;
            state.explain_inbox_source(&next, "Second job", ExplainOrigin::Job, tx);
            state.fixture = true;
        });
        runtime.frame(1.25);

        let threads = &runtime.state.inbox_qa.threads;
        let scope = threads.opening.as_ref().unwrap().scope();
        assert_eq!(scope.source(), Some(&next));
        assert!(!threads.open_failed);
        assert!(runtime.find("inbox-contextual-header").is_some());
        assert!(runtime.find("inbox-qa-thread-retry").is_none());
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Opening chat thread"));
        assert!(!tree.contains("This source is unavailable."));
    }

    #[test]
    fn stale_history_reply_cannot_replace_a_reopened_thread() {
        let mut state = crate::tests::registered_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        state.seed_inbox_qa_drawer_fixture();
        state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 1, 1, true), None);
        let source = ChatSourceReference::new(ChatSourceKind::Job, "fixture-thread-job".into())
            .expect("fixture job");
        let scope = QaThreadScope::Source { source };
        state.seed_inbox_threads_fixture(
            vec![QaThread::new(scope.clone(), "Index Job".into(), 1)],
            vec![],
            scope.clone(),
        );
        state.fixture = false;
        assert!(state.sync_inbox_qa_binding());
        state.fixture = true;
        let mut runtime = Runtime::new(
            state,
            crate::app::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.update(move |state, tx| {
            let ticket = Ticket {
                epoch: state.connection.epoch,
                origin_revision: state.origin_revision,
                request_revision: state.inbox_qa.threads.revision,
            };
            state.set_inbox_thread(QaThreadScope::General, None, None, tx.clock());
            let source = state.listed_inbox_thread_source(&scope);
            state.set_inbox_thread(scope.clone(), source, None, tx.clock());

            let mut turn =
                QaTurn::queued("late-turn".into(), "late-request".into(), "Late?".into());
            turn.thread = Some(scope.clone());
            turn.state = QaTurnState::Answered;
            turn.reply = Some("Late reply".into());
            state.receive_inbox_threads(ticket, Reply::History(scope, Ok(vec![turn])), tx);
            assert!(state.inbox_qa.history.turns.is_empty());
            assert_eq!(state.inbox_qa.threads.title, "Index Job");
        });
        runtime.frame(0.25);
        assert!(!runtime
            .accessibility_json()
            .to_string()
            .contains("Late reply"));
    }

    #[test]
    fn latest_turn_denial_while_threads_are_active_fences_both_slots_and_clears_cached_threads() {
        const JOB_TITLE: &str = "Saved private job";
        const JOB_ID: &str = "fixture-private-job";
        const REPLY_TEXT: &str = "Retained private answer";
        const LATE_TITLE: &str = "Stale thread title";
        let mut state = crate::tests::registered_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin = TextEdit::new("local://embedded");
        state.seed_inbox_qa_drawer_fixture();
        state.seed_inbox_qa_fixture(QaSettings::new(true, QaPhase::Ready, 1, 1, true), None);
        let scope = QaThreadScope::Source {
            source: ChatSourceReference::new(ChatSourceKind::Job, JOB_ID.into()).unwrap(),
        };
        let mut turn = QaTurn::queued("saved-turn".into(), "saved-query".into(), "Status?".into());
        turn.thread = Some(scope.clone());
        turn.state = QaTurnState::Answered;
        turn.reply = Some(REPLY_TEXT.into());
        state.seed_inbox_threads_fixture(
            vec![QaThread::new(scope.clone(), JOB_TITLE.into(), 1)],
            vec![turn.clone()],
            scope.clone(),
        );
        state.inbox_qa.adopt(Some(turn.clone()));
        state.fixture_show_inbox_threads();
        state.fixture = false;
        assert!(state.sync_inbox_qa_binding());
        state.fixture = true;
        let mut runtime = Runtime::new(
            state,
            crate::app::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        assert!(runtime.accessibility_json().to_string().contains(JOB_TITLE));

        runtime.update(move |state, tx| {
            let qa_ticket = Ticket {
                epoch: state.connection.epoch,
                origin_revision: state.origin_revision,
                request_revision: state.inbox_qa.request_revision,
            };
            let thread_ticket = Ticket {
                request_revision: state.inbox_qa.threads.revision,
                ..qa_ticket
            };
            state.receive_inbox_qa(
                qa_ticket,
                super::super::Reply::Latest(Err(ClientError::Status(403))),
                tx,
            );
            assert_ne!(state.inbox_qa.request_revision, qa_ticket.request_revision);
            assert_ne!(
                state.inbox_qa.threads.revision,
                thread_ticket.request_revision
            );
            state.receive_inbox_qa(
                qa_ticket,
                super::super::Reply::Latest(Ok(Some(turn.clone()))),
                tx,
            );
            state.receive_inbox_threads(
                thread_ticket,
                Reply::List(Ok(vec![QaThread::new(scope.clone(), LATE_TITLE.into(), 2)])),
                tx,
            );
            state.receive_inbox_threads(thread_ticket, Reply::History(scope, Ok(vec![turn])), tx);
        });
        runtime.frame(0.25);
        let qa = &runtime.state.inbox_qa;
        assert!(qa.threads.entries.is_empty() && qa.history.turns.is_empty());
        assert_eq!(qa.threads.scope, QaThreadScope::General);
        assert_eq!(qa.threads.title, GENERAL_TITLE);
        assert!(!qa.threads.list_open);
        assert!(qa.source.is_none() && qa.latest.is_none());
        assert!(qa.settings_refresh_required && !qa.settings_loaded);
        let tree = runtime.accessibility_json().to_string();
        assert!(
            !tree.contains(JOB_TITLE)
                && !tree.contains(LATE_TITLE)
                && !tree.contains(JOB_ID)
                && !tree.contains(REPLY_TEXT)
        );
    }
}
