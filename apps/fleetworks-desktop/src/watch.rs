//! Registered Embedded Vigil client. Monitoring is owned by the companion.
//! Navigation and poll reads never start collectors or authorize internet requests.

mod bridge;
mod current;
mod fixtures;
mod guide;
mod guide_charts;
mod inline;
mod panels;
mod presentation;
mod replay;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use fleetworks_contracts::context::Permission;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::watch::Access;
use fleetworks_contracts::watch::Command;
use fleetworks_contracts::watch::Observation;
use fleetworks_contracts::watch::Snapshot;
use rune::TextEdit;
use rune::Tx;

use crate::app::Page;
use crate::app::State;
use crate::connection::RequestTask;
use crate::data_catalog::VIGIL_COLLECTION;
use crate::workspace_navigation::WorkspaceRoute;

pub(crate) use presentation::collection;
pub(crate) use presentation::tools_entry;
pub(crate) use presentation::view;

pub(crate) const ASK_VIGIL: &str = "watch-ask-assistant";

#[derive(Clone, Debug, Eq, PartialEq)]
enum InspectorTarget {
    Observation(u64),
    Interval { start_ms: u64, interface: String },
}

const SCROLL: &str = "watch-scroll";
const REFRESH_SECONDS: f64 = 5.0;
const BACKGROUND_REFRESH_SECONDS: f64 = 15.0;
const STALE_SECONDS: f64 = 2.0 * REFRESH_SECONDS;
const MAX_RETURN_DEPTH: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    Warnings,
    Files,
    Network,
    Investigation,
    Graph,
    Studio,
    Replay,
    Tools,
    Settings,
}

impl Screen {
    fn page(self) -> Page {
        match self {
            Self::Studio | Self::Replay => Page::Brain,
            Self::Tools => Page::Tools,
            _ => Page::Watch,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Confirmation {
    Start,
    Refresh,
    Lookup { id: u64, sha256: String },
}

impl Confirmation {
    fn opener(&self) -> &'static str {
        match self {
            Self::Start => "watch-start",
            Self::Refresh => "watch-refresh",
            Self::Lookup { .. } => "watch-lookup",
        }
    }
}

struct ReturnPoint {
    screen: Screen,
    selected: Option<u64>,
    offset: usize,
    scroll: f32,
    opener: String,
}

struct LaunchPoint {
    page: Page,
    opener: String,
    warning: Option<u64>,
}

#[derive(Default)]
pub(crate) struct WatchState {
    bridge: Option<bridge::Broker>,
    proposed_scope: Option<inline::Scope>,
    inline_session: Option<tokio::sync::oneshot::Sender<()>>,
    handoff: Option<RequestTask>,
    pub(crate) guide: crate::guided::review::Selection,
    screen: Option<Screen>,
    selected: Option<u64>,
    workspace: bool,
    search: TextEdit,
    warnings_only: bool,
    replay: replay::ReplayState,
    inspector: Option<InspectorTarget>,
    graph_origin: Option<u64>,
    graph_field: Option<&'static str>,
    inspector_opener: Option<String>,
    exact_observation: Option<Observation>,
    exact_request: Option<RequestTask>,
    exact_revision: u64,
    exact_unavailable: bool,
    offset: usize,
    scroll: Rc<Cell<f32>>,
    return_path: Vec<ReturnPoint>,
    launch_point: Option<LaunchPoint>,
    interface: Option<String>,
    // Pin the exact record revision while the user considers sharing a digest.
    confirm: Option<Confirmation>,
    confirmation_scroll: f32,
    snapshot: Option<Snapshot>,
    scope: Option<RegisteredContext>,
    received_at: Option<f64>,
    error: Option<String>,
    result: Option<String>,
    refresh_at: f64,
    revision: u64,
    request: Option<RequestTask>,
    pending: Option<Command>,
}

impl WatchState {
    pub(crate) fn visible(&self) -> bool {
        self.screen.is_some()
    }

    pub(crate) fn confirming(&self) -> bool {
        self.confirm.is_some()
    }

    pub(crate) fn leave(&mut self) {
        self.inline_session = None;
        self.proposed_scope = None;
        self.screen = None;
        self.guide = Default::default();
        self.workspace = false;
        self.selected = None;
        self.search = TextEdit::new("");
        self.warnings_only = false;
        self.replay = replay::ReplayState::default();
        self.inspector = None;
        self.graph_origin = None;
        self.graph_field = None;
        self.reset_exact();
        self.offset = 0;
        self.scroll.set(0.0);
        self.return_path.clear();
        self.launch_point = None;
        self.interface = None;
        self.confirm = None;
        self.result = None;
    }

    fn reset_exact(&mut self) {
        self.exact_observation = None;
        self.exact_request = None;
        self.exact_revision = self.exact_revision.wrapping_add(1);
        self.exact_unavailable = false;
    }

    fn writing(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|command| !matches!(command, Command::Status))
    }

    fn retained(&self, current: Option<&RegisteredContext>) -> bool {
        self.scope.as_ref().is_none_or(|scope| {
            current.is_some_and(|current| {
                current.same_request_context(scope)
                    && current.workstation_id == scope.workstation_id
            })
        })
    }

    fn stale(&self, now: f64, focused: bool) -> bool {
        self.error.is_some()
            || !focused
            || self
                .received_at
                .is_none_or(|read| now - read >= STALE_SECONDS)
    }

    fn finding_return(&self) -> Option<usize> {
        if !matches!(
            self.screen,
            Some(Screen::Studio | Screen::Replay | Screen::Tools)
        ) {
            return None;
        }
        self.return_path.iter().rposition(|point| {
            matches!(point.screen, Screen::Investigation | Screen::Graph)
                && point.selected.is_some()
                && point.selected == self.selected
        })
    }

    fn record(&self, id: u64) -> Option<&Observation> {
        self.snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.observations.iter().find(|item| item.id == id))
            .or_else(|| self.exact_observation.as_ref().filter(|item| item.id == id))
    }

    fn valid_confirmation(&self, intent: &Confirmation) -> bool {
        let Some(s) = self.snapshot.as_ref() else {
            return false;
        };
        match intent {
            Confirmation::Start => !s.enabled,
            Confirmation::Refresh => s.access != Access::Offline,
            Confirmation::Lookup { id, sha256 } => {
                s.access == Access::Review
                    && self.record(*id).is_some_and(|item| {
                        item.kind == fleetworks_contracts::watch::Kind::File
                            && item.sha256.as_ref() == Some(sha256)
                    })
            }
        }
    }

    fn receive(&mut self, response: Result<Snapshot, String>, now: f64) {
        self.request = None;
        let write = match self.pending.as_ref() {
            Some(Command::Run { id, .. } | Command::Lookup { id, .. }) => {
                self.selected == Some(*id)
            }
            _ => self.writing(),
        };
        self.pending = None;
        match response {
            Ok(mut snapshot) => {
                self.error = None;
                self.received_at = Some(now);
                if write {
                    self.result = snapshot.result.take();
                }
                self.snapshot = Some(snapshot);
                self.preview_latest_decision();
                if self
                    .confirm
                    .as_ref()
                    .is_some_and(|pending| !self.valid_confirmation(pending))
                {
                    self.confirm = None;
                    self.result =
                        Some("The source or permission changed. Review the record again.".into());
                }
            }
            Err(error) => self.error = Some(error),
        }
    }
}

impl State {
    pub(crate) fn watch_supported(&self) -> bool {
        self.apps_supported()
            && self.connection.capabilities.as_ref().is_some_and(|caps| {
                caps.features
                    .iter()
                    .any(|feature| feature == fleetworks_contracts::watch::WATCH_FEATURE)
            })
    }

    fn watch_can_write(&self) -> bool {
        self.watch_supported() && self.permission(Permission::MaintainBackend)
    }

    fn watch_permitted(&self, command: &Command) -> bool {
        match command {
            Command::Status | Command::Run { .. } => self.watch_supported(),
            _ => self.watch_can_write(),
        }
    }

    fn watch_scope_matches(&self) -> bool {
        self.watch.retained(self.registration.context.as_ref())
    }

    pub(crate) fn watch_snapshot(&self) -> Option<&Snapshot> {
        if self.watch_supported() && self.watch_scope_matches() {
            self.watch.snapshot.as_ref()
        } else {
            None
        }
    }

    pub(crate) fn unreviewed_watch_warnings(&self) -> impl Iterator<Item = &Observation> {
        self.watch_snapshot()
            .map_or(&[][..], |snapshot| snapshot.observations.as_slice())
            .iter()
            .rev()
            .filter(|record| record.warning.is_some() && !record.reviewed)
    }

    pub(crate) fn retained_watch_observation(&self, id: u64) -> Option<&Observation> {
        (self.watch_supported() && self.watch_scope_matches())
            .then(|| self.watch.record(id))
            .flatten()
    }

    pub(crate) fn reviewed_watch_warnings(&self) -> impl Iterator<Item = &Observation> {
        self.watch_snapshot()
            .map_or(&[][..], |snapshot| snapshot.observations.as_slice())
            .iter()
            .rev()
            .filter(|record| record.warning.is_some() && record.reviewed)
    }

    pub(crate) fn can_review_triage_watch(&self, id: u64) -> bool {
        self.watch_can_write()
            && self.vigil_source_ready(id)
            && !self.watch.writing()
            && !self.has_active_confirmation()
            && self
                .unreviewed_watch_warnings()
                .any(|warning| warning.id == id)
    }

    pub(crate) fn review_triage_watch(&mut self, id: u64) -> bool {
        if !self.can_review_triage_watch(id) {
            return false;
        }
        self.watch_command(Command::Review { id, reviewed: true });
        self.fixture || self.watch.writing()
    }

    pub(crate) fn open_vigil_destination(&mut self, tx: &mut Tx) {
        if !self.watch_supported() || !self.watch_scope_matches() {
            return;
        }
        if !self.watch.workspace || self.watch.screen.is_none() {
            self.watch.leave();
            self.watch.workspace = true;
            self.watch.screen = Some(Screen::Warnings);
        }
        self.watch_command(Command::Status);
        tx.focus("watch-current-view", tx.focus_visible());
    }

    pub(crate) fn open_retained_watch_observation(
        &mut self,
        id: u64,
        opener: &str,
        tx: &mut Tx,
    ) -> bool {
        if id == 0 || !self.watch_supported() || !self.watch_scope_matches() {
            return false;
        }
        if self.handoff_app(WorkspaceRoute::Vigil, Some(id.to_string())) {
            return true;
        }
        let origin = self.workspace_route();
        if self.page != Page::Watch {
            self.open_workspace_route(crate::workspace_navigation::WorkspaceRoute::Vigil, tx);
            self.set_workspace_return(origin, opener.to_owned());
        }
        self.watch.workspace = true;
        self.watch.screen = Some(Screen::Warnings);
        let inspector_opener = if opener.starts_with("inbox-item-") {
            opener
        } else {
            "toolbar-inspector"
        };
        self.select_vigil_observation(id, inspector_opener, tx);
        true
    }

    pub(crate) fn vigil_inspector_available(&self) -> bool {
        self.watch.visible()
            && self.watch_supported()
            && self.watch_scope_matches()
            && !self.watch.confirming()
            && (self.watch.inspector.is_some() || self.watch.selected.is_some())
    }

    pub(crate) fn vigil_inspector_open(&self) -> bool {
        self.vigil_inspector_available() && self.watch.inspector.is_some()
    }

    pub(crate) fn toggle_vigil_inspector(&mut self, tx: &mut Tx) {
        if !self.vigil_inspector_available() {
            return;
        }
        if self.vigil_inspector_open() {
            self.return_from_vigil_inspector(tx);
        } else if let Some(id) = self.watch.selected {
            self.select_vigil_observation(id, "toolbar-inspector", tx);
        }
    }

    fn close_vigil_inspector(&mut self, tx: &mut Tx) {
        self.watch.inspector = None;
        self.close_vigil_assistant(tx);
        if let Some(key) = self.watch.inspector_opener.take() {
            tx.focus(key, tx.focus_visible());
        }
    }

    fn vigil_inspector_returns_to_inbox(&self) -> bool {
        self.watch
            .inspector_opener
            .as_ref()
            .is_some_and(|opener| opener.starts_with("inbox-item-"))
    }

    fn return_from_vigil_inspector(&mut self, tx: &mut Tx) {
        let return_to_inbox = self.vigil_inspector_returns_to_inbox();
        let return_route = self
            .workspace_return
            .as_ref()
            .is_some_and(|point| self.watch.inspector_opener.as_ref() == Some(&point.focus));
        self.close_vigil_inspector(tx);
        if return_to_inbox {
            if return_route {
                self.return_to_workspace_route(tx);
            }
            self.restore_suspended_inbox(tx);
        }
    }

    fn focus_vigil_record(&mut self, id: u64, tx: &mut Tx) -> bool {
        if !self.watch_supported() || !self.watch_scope_matches() || self.watch.confirming() {
            return false;
        }
        if self.watch.selected != Some(id) {
            self.close_vigil_assistant(tx);
            self.watch.reset_exact();
            self.watch.result = None;
        }
        self.watch.selected = Some(id);
        self.watch.graph_field = None;
        true
    }

    fn select_vigil_observation(&mut self, id: u64, key: &str, tx: &mut Tx) {
        if !self.focus_vigil_record(id, tx) {
            return;
        }
        self.watch.inspector = Some(InspectorTarget::Observation(id));
        self.watch.inspector_opener = Some(key.to_owned());
        if !self
            .watch_snapshot()
            .is_some_and(|snapshot| snapshot.observations.iter().any(|record| record.id == id))
        {
            self.read_exact_vigil_observation(id, tx);
        }
        tx.focus(crate::evidence_inspector::RETURN_KEY, tx.focus_visible());
        tx.scroll_into_view(crate::evidence_inspector::RETURN_KEY);
    }

    fn select_vigil_interval(&mut self, start_ms: u64, interface: &str, key: &str, tx: &mut Tx) {
        if !self.watch_snapshot().is_some_and(|snapshot| {
            snapshot
                .hours
                .iter()
                .any(|hour| hour.start_ms == start_ms && hour.subject == interface)
        }) {
            return;
        }
        self.close_vigil_assistant(tx);
        self.watch.selected = None;
        self.watch.reset_exact();
        self.watch.result = None;
        self.watch.inspector = Some(InspectorTarget::Interval {
            start_ms,
            interface: interface.to_owned(),
        });
        self.watch.inspector_opener = Some(key.to_owned());
        tx.focus(crate::evidence_inspector::RETURN_KEY, tx.focus_visible());
        tx.scroll_into_view(crate::evidence_inspector::RETURN_KEY);
    }

    fn invalidate_vigil_observation(&mut self, tx: &mut Tx) {
        self.watch.reset_exact();
        self.watch.exact_unavailable = true;
        self.close_vigil_assistant(tx);
    }

    fn read_exact_vigil_observation(&mut self, id: u64, tx: &mut Tx) {
        if self.watch.exact_request.is_some() {
            return;
        }
        let capable = self.connection.capabilities.as_ref().is_some_and(|caps| {
            caps.features
                .iter()
                .any(|feature| feature == fleetworks_contracts::watch::WATCH_OBSERVATION_FEATURE)
        });
        let Some(context) = self.registration.context.clone().filter(|_| capable) else {
            self.invalidate_vigil_observation(tx);
            return;
        };
        let (Some(client), Some(services)) = (self.client.as_ref(), self.services.as_ref()) else {
            self.invalidate_vigil_observation(tx);
            return;
        };
        let Ok(client) = client.with_registered_context(&context) else {
            self.invalidate_vigil_observation(tx);
            return;
        };
        let Some(ui) = services.ui.get().cloned() else {
            self.invalidate_vigil_observation(tx);
            return;
        };
        self.watch.exact_unavailable = false;
        self.watch.exact_revision = self.watch.exact_revision.wrapping_add(1);
        let revision = self.watch.exact_revision;
        let origin = self.origin_revision();
        let epoch = self.connection.epoch;
        let task = services.runtime.spawn(async move {
            let result = client.watch_observation(id).await;
            ui.update(move |state, tx| {
                let watch = &state.watch;
                if state.origin_revision() != origin
                    || state.connection.epoch != epoch
                    || watch.exact_revision != revision
                    || watch.selected != Some(id)
                    || state.registration.context.as_ref() != Some(&context)
                    || !state.watch_supported()
                {
                    return;
                }
                state.watch.exact_request = None;
                if let Some(record) = result.ok().filter(|record| record.id == id) {
                    state.watch.exact_observation = Some(record);
                } else {
                    state.invalidate_vigil_observation(tx);
                }
            });
        });
        self.watch.exact_request = Some(RequestTask(task.abort_handle()));
    }

    pub(crate) fn vigil_source_ready(&self, id: u64) -> bool {
        self.retained_watch_observation(id).is_some()
            && !self
                .watch
                .stale(self.clock, self.fixture || self.scoped_logs.window_focused)
            && (self.watch.selected != Some(id)
                || (!self.watch.exact_unavailable && self.watch.exact_request.is_none()))
    }

    pub(crate) fn activate_vigil_assistant(&mut self, id: u64, tx: &mut Tx) {
        if self.watch.inspector != Some(InspectorTarget::Observation(id))
            || !self.vigil_source_ready(id)
            || !self.supports_vigil_assistant()
            || !self.can_start_inbox_explanation()
            || self.has_active_confirmation()
        {
            return;
        }
        let opener = self
            .watch
            .inspector_opener
            .as_deref()
            .filter(|key| key.starts_with("watch-"))
            .unwrap_or("watch-current-view")
            .to_owned();
        // The exact read may be outside the bounded Vigil snapshot. Retain just
        // that authorized record while opening its Assistant conversation.
        let exact = self
            .watch
            .exact_observation
            .take()
            .filter(|record| record.id == id);
        self.preserve_suspended_inbox(|state| {
            state.open_workspace_route(WorkspaceRoute::Assistant, tx);
            state.watch.exact_observation = exact;
            if state.ask_vigil_assistant(id, tx) {
                state.set_workspace_return(WorkspaceRoute::Vigil, opener);
                state.focus_assistant_handoff(tx);
            }
        });
    }

    pub(crate) fn investigate_watch_warning(&mut self, id: u64, opener: &str, tx: &mut Tx) -> bool {
        if !self.watch_snapshot().is_some_and(|snapshot| {
            snapshot
                .observations
                .iter()
                .any(|record| record.id == id && record.warning.is_some())
        }) {
            return false;
        }
        if self.watch.workspace
            || matches!(
                self.workspace_route(),
                crate::workspace_navigation::WorkspaceRoute::Today
                    | crate::workspace_navigation::WorkspaceRoute::Inbox
            ) && self.workspace_destination.is_some()
        {
            return self.open_retained_watch_observation(id, opener, tx);
        }
        self.open_watch(Screen::Investigation, Some(id), opener, tx);
        self.watch.screen == Some(Screen::Investigation) && self.watch.selected == Some(id)
    }

    fn show_watch(&mut self, screen: Screen, selected: Option<u64>, tx: &mut Tx) -> bool {
        let page = if self.watch.workspace {
            Page::Watch
        } else {
            screen.page()
        };
        if self.page != page {
            let watch = std::mem::take(&mut self.watch);
            self.navigate_destination(page, tx);
            if !self.watch_supported() || !watch.retained(self.registration.context.as_ref()) {
                return false;
            }
            self.watch = watch;
        }
        if self.watch.inspector.is_some()
            && (self.watch.screen != Some(screen)
                || self.watch.selected != selected
                || screen == Screen::Replay)
        {
            self.close_vigil_inspector(tx);
        }
        if screen == Screen::Replay {
            self.watch.replay.expanded = false;
        }
        if self.watch.selected != selected {
            self.watch.reset_exact();
        }
        self.watch.guide = Default::default();
        self.watch.screen = Some(screen);
        self.watch.graph_origin = (screen == Screen::Graph).then_some(selected).flatten();
        self.watch.selected = selected;
        self.watch.preview_latest_decision();
        self.watch.result = None;
        self.watch.confirm = None;
        true
    }

    fn open_watch(&mut self, screen: Screen, selected: Option<u64>, opener: &str, tx: &mut Tx) {
        if !self.watch_supported() || !self.watch_scope_matches() {
            return;
        }
        let previous = self.watch.screen;
        if previous == Some(screen) && self.watch.selected == selected {
            return;
        }
        if let Some(screen) = previous {
            if self.watch.return_path.len() == MAX_RETURN_DEPTH {
                self.watch.return_path.remove(0);
            }
            self.watch.return_path.push(ReturnPoint {
                screen,
                selected: self.watch.selected,
                offset: self.watch.offset,
                scroll: self.watch.scroll.get(),
                opener: opener.to_owned(),
            });
        }
        if previous.is_none() {
            self.watch.launch_point = Some(LaunchPoint {
                page: self.page,
                opener: opener.to_owned(),
                warning: selected.filter(|&id| {
                    self.watch
                        .record(id)
                        .is_some_and(|record| record.warning.is_some())
                }),
            });
        }
        if !self.show_watch(screen, selected, tx) {
            return;
        }
        self.watch.offset = 0;
        self.watch.scroll.set(0.0);
        tx.focus("watch-back", tx.focus_visible());
        tx.scroll_to_y(SCROLL, 0.0);
        if previous.is_none() {
            self.watch_command(Command::Status);
        }
    }

    pub(crate) fn leave_watch(&mut self, tx: &mut Tx) {
        if let Some(intent) = self.watch.confirm.take() {
            self.watch.proposed_scope = None;
            tx.scroll_to_y(SCROLL, self.watch.confirmation_scroll);
            tx.focus(intent.opener(), tx.focus_visible());
            return;
        }
        if self.watch.inspector.is_some() {
            self.return_from_vigil_inspector(tx);
            return;
        }
        if let Some(point) = self
            .workspace_return
            .as_ref()
            .filter(|_| self.watch.workspace)
        {
            let return_to_inbox = point.focus.starts_with("inbox-item-");
            self.return_to_workspace_route(tx);
            if return_to_inbox {
                self.restore_suspended_inbox(tx);
            }
            return;
        }
        if let Some(index) = self.watch.finding_return() {
            self.watch.return_path.truncate(index + 1);
        }
        if let Some(point) = self.watch.return_path.pop() {
            if self.watch_supported()
                && self.watch_scope_matches()
                && self.show_watch(point.screen, point.selected, tx)
            {
                self.watch.offset = point.offset;
                self.watch.scroll.set(point.scroll);
                tx.scroll_to_y(SCROLL, point.scroll);
                tx.focus(point.opener, tx.focus_visible());
            }
            return;
        }
        let launch = self.watch.launch_point.take().unwrap_or_else(|| {
            let (page, opener) = match self.page {
                Page::Brain => (Page::Brain, VIGIL_COLLECTION),
                Page::Tools => (Page::Tools, "watch-device-tools"),
                _ => (Page::Workstation, self.shell_focus_anchor()),
            };
            LaunchPoint {
                page,
                opener: opener.to_owned(),
                warning: None,
            }
        });
        self.navigate_destination(launch.page, tx);
        if launch.page == Page::Workstation {
            self.workstation_status.restore_scroll(tx);
        }
        if launch.opener == VIGIL_COLLECTION {
            self.restore_watch_collection(tx);
        } else {
            let opener = if launch.page == Page::Workstation
                && launch.opener != "inbox-toggle"
                && launch.warning.is_some_and(|id| {
                    !self
                        .unreviewed_watch_warnings()
                        .any(|warning| warning.id == id)
                }) {
                self.shell_focus_anchor()
            } else {
                &launch.opener
            };
            tx.scroll_into_view(opener);
            tx.focus(opener, tx.focus_visible());
        }
    }

    pub(crate) fn poll_watch(&mut self, now: f64, tx: &mut Tx) -> bool {
        if !self.watch_supported() || !self.watch_scope_matches() {
            if self.watch.visible() || self.watch.scope.is_some() {
                self.close_vigil_assistant(tx);
                self.watch = Default::default();
                return true;
            }
            return false;
        }
        if self.watch.inline_session.is_some() && (!self.watch.visible() || !self.watch_can_write())
        {
            self.watch.inline_session = None;
        }
        if self.fixture || !self.watch_read_visible() || !self.scoped_logs.window_focused {
            return false;
        }
        tx.wake_after(Duration::from_secs_f64(if self.watch.request.is_some() {
            REFRESH_SECONDS
        } else {
            (self.watch.refresh_at - now).max(0.5)
        }));
        if self.watch.request.is_none() && now >= self.watch.refresh_at {
            self.watch_command(Command::Status);
            return true;
        }
        false
    }

    fn watch_read_visible(&self) -> bool {
        self.watch.visible() || crate::views::shows_workstation_status(self) || self.inbox.open
    }

    fn preview_watch(&mut self, intent: &Confirmation, tx: &mut Tx) {
        if !self.watch_can_write()
            || !self.watch_scope_matches()
            || self.watch.writing()
            || self.watch.confirming()
            || !self.watch.valid_confirmation(intent)
        {
            return;
        }
        self.watch.proposed_scope = None;
        if matches!(intent, Confirmation::Start) {
            let Some(scope) = self.inline_scope() else {
                self.watch.result = Some(
                    "Choose a scope and allow retained observations in Venture settings.".into(),
                );
                return;
            };
            self.watch.proposed_scope = Some(scope);
        } else if !self.provider_allowed() {
            self.watch.result = Some("Enable provider checks in Venture settings first.".into());
            return;
        }
        self.watch.confirmation_scroll = self.watch.scroll.get();
        self.watch.confirm = Some(intent.clone());
        tx.focus("watch-cancel", true);
        tx.scroll_to_y(SCROLL, 0.0);
    }

    fn confirm_watch(&mut self) {
        let Some(intent) = self.watch.confirm.take() else {
            return;
        };
        if !self.watch.valid_confirmation(&intent) {
            return;
        }
        let command = match intent {
            Confirmation::Start => {
                let Some(command) = self.scoped_start() else {
                    self.watch.result = Some(
                        "Scope changed or is unavailable. Review it again before starting.".into(),
                    );
                    return;
                };
                command
            }
            Confirmation::Refresh => Command::Refresh,
            Confirmation::Lookup { id, sha256 } => Command::Lookup { id, sha256 },
        };
        self.watch_command(command);
    }

    fn watch_command(&mut self, command: Command) {
        let write = !matches!(command, Command::Status);
        let source_review = matches!(command, Command::Review { id, reviewed: true }
            if self.unreviewed_watch_warnings().any(|record| record.id == id));
        if (write && !self.watch.visible() && !source_review)
            || (!write && !self.watch_read_visible())
            || !self.watch_permitted(&command)
            || matches!(command, Command::Review { id, .. } if !self.vigil_source_ready(id))
            || !self.watch_scope_matches()
            || self.watch.writing()
        {
            return;
        }
        if !self.inline_allowed(&command) {
            self.watch.result = Some("Check Vigil permissions in Venture settings first.".into());
            return;
        }
        if self.fixture {
            self.watch.simulate(command, self.clock);
            return;
        }
        let interval = if self.watch.visible() {
            REFRESH_SECONDS
        } else {
            BACKGROUND_REFRESH_SECONDS
        };
        self.watch.refresh_at = self.clock + interval;
        if !write && self.watch.request.is_some() {
            return;
        }
        let Some(context) = self.registration.context.clone() else {
            return;
        };
        let Some(services) = self.services.as_ref() else {
            return;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return;
        };
        let Some(client) = self
            .client
            .as_ref()
            .and_then(|client| client.with_registered_context(&context).ok())
        else {
            self.watch.error = Some("Vigil needs a registered Embedded connection.".into());
            return;
        };
        let renewal = match &command {
            Command::WindowStart {
                lease,
                files,
                network,
            } => {
                let (owner, closed) = tokio::sync::oneshot::channel();
                self.watch.inline_session = Some(owner);
                Some((
                    self.suite_workspace(),
                    *lease,
                    inline::Scope {
                        files: *files,
                        network: *network,
                    },
                    closed,
                ))
            }
            Command::Stop => {
                self.watch.inline_session = None;
                None
            }
            _ => None,
        };
        self.watch.scope = Some(context.clone());
        self.watch.pending = Some(command.clone());
        if write {
            self.watch.result = None;
        }
        self.watch.revision = self.watch.revision.wrapping_add(1);
        let revision = self.watch.revision;
        let epoch = self.connection.epoch;
        let origin = self.origin_revision();
        let task = services.runtime.spawn(async move {
            let result = client
                .watch(&command)
                .await
                .map_err(|error| error.to_string());
            if let Some((workspace, lease, approved, closed)) = renewal {
                if result.as_ref().is_ok_and(|snapshot| snapshot.enabled) {
                    tokio::spawn(inline::renew(client, workspace, lease, approved, closed));
                }
            }
            ui.update(move |state, tx| {
                if state.connection.epoch == epoch
                    && state.origin_revision() == origin
                    && state.watch.revision == revision
                    && state.watch.scope.as_ref() == Some(&context)
                    && state.watch_supported()
                    && state.watch_scope_matches()
                {
                    let refreshed = result.is_ok();
                    state.watch.receive(result, state.clock);
                    if !refreshed {
                        return;
                    }
                    if let Some(InspectorTarget::Observation(id)) = state.watch.inspector {
                        if state.watch_snapshot().is_some_and(|snapshot| {
                            !snapshot.observations.iter().any(|record| record.id == id)
                        }) {
                            state.read_exact_vigil_observation(id, tx);
                        } else {
                            state.watch.reset_exact();
                        }
                    }
                    if state.watch.confirming() {
                        state.close_vigil_assistant(tx);
                    }
                }
            });
        });
        self.watch.request = Some(RequestTask(task.abort_handle()));
    }
}
