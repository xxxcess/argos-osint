//! Registered Embedded Vigil client. Monitoring is owned by the companion.
//! Navigation and poll reads never start collectors or authorize internet requests.

mod fixtures;
mod panels;
mod presentation;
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
use rune::Tx;

use crate::app::Page;
use crate::app::State;
use crate::connection::RequestTask;
use crate::data_catalog::VIGIL_COLLECTION;

pub(crate) use presentation::collection;
pub(crate) use presentation::launcher;
pub(crate) use presentation::tools_entry;
pub(crate) use presentation::view;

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
    screen: Option<Screen>,
    selected: Option<u64>,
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
        self.screen = None;
        self.selected = None;
        self.offset = 0;
        self.scroll.set(0.0);
        self.return_path.clear();
        self.launch_point = None;
        self.interface = None;
        self.confirm = None;
        self.result = None;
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
            .as_ref()?
            .observations
            .iter()
            .find(|item| item.id == id)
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
        let write = self.writing();
        self.pending = None;
        match response {
            Ok(mut snapshot) => {
                self.error = None;
                self.received_at = Some(now);
                if write {
                    self.result = snapshot.result.take();
                }
                self.snapshot = Some(snapshot);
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

    fn watch_snapshot(&self) -> Option<&Snapshot> {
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

    pub(crate) fn investigate_watch_warning(&mut self, id: u64, opener: &str, tx: &mut Tx) -> bool {
        if !self.watch_snapshot().is_some_and(|snapshot| {
            snapshot
                .observations
                .iter()
                .any(|record| record.id == id && record.warning.is_some())
        }) {
            return false;
        }
        self.open_watch(Screen::Investigation, Some(id), opener, tx);
        self.watch.screen == Some(Screen::Investigation) && self.watch.selected == Some(id)
    }

    fn show_watch(&mut self, screen: Screen, selected: Option<u64>, tx: &mut Tx) -> bool {
        if self.page != screen.page() {
            let watch = std::mem::take(&mut self.watch);
            self.navigate_destination(screen.page(), tx);
            if !self.watch_supported() || !watch.retained(self.registration.context.as_ref()) {
                return false;
            }
            self.watch = watch;
        }
        self.watch.screen = Some(screen);
        self.watch.selected = selected;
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
            tx.scroll_to_y(SCROLL, self.watch.confirmation_scroll);
            tx.focus(intent.opener(), tx.focus_visible());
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
                _ => (Page::Workstation, "watch-open"),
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
                "watch-open"
            } else {
                &launch.opener
            };
            tx.scroll_into_view(opener);
            tx.focus(opener, tx.focus_visible());
        }
    }

    pub(crate) fn poll_watch(&mut self, now: f64, tx: &mut Tx) -> bool {
        if !self.watch_supported() || !self.watch_scope_matches() {
            if self.watch.visible() || self.watch.scope.is_some() || self.page == Page::Watch {
                self.watch = Default::default();
                if self.page == Page::Watch {
                    self.page = Page::Workstation;
                }
                return true;
            }
            return false;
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
        self.watch_command(match intent {
            Confirmation::Start => Command::Start,
            Confirmation::Refresh => Command::Refresh,
            Confirmation::Lookup { id, sha256 } => Command::Lookup { id, sha256 },
        });
    }

    fn watch_command(&mut self, command: Command) {
        let write = !matches!(command, Command::Status);
        if (write && !self.watch.visible())
            || (!write && !self.watch_read_visible())
            || !self.watch_permitted(&command)
            || !self.watch_scope_matches()
            || self.watch.writing()
        {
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
            ui.update(move |state, _| {
                if state.connection.epoch == epoch
                    && state.origin_revision() == origin
                    && state.watch.revision == revision
                    && state.watch.scope.as_ref() == Some(&context)
                    && state.watch_supported()
                    && state.watch_scope_matches()
                {
                    state.watch.receive(result, state.clock);
                }
            });
        });
        self.watch.request = Some(RequestTask(task.abort_handle()));
    }
}
