//! Registered Embedded Vigil client. Monitoring is owned by the companion.
//! Navigation and poll reads never start collectors or authorize internet requests.

mod fixtures;
mod panels;
mod presentation;
#[cfg(test)]
mod tests;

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

pub(crate) use presentation::collection;
pub(crate) use presentation::launcher;
pub(crate) use presentation::tools_entry;
pub(crate) use presentation::view;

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

#[derive(Default)]
pub(crate) struct WatchState {
    screen: Option<Screen>,
    previous: Option<Screen>,
    selected: Option<u64>,
    offset: usize,
    interface: Option<String>,
    // Pin the exact record revision while the user considers sharing a digest.
    confirm: Option<Confirmation>,
    snapshot: Option<Snapshot>,
    scope: Option<RegisteredContext>,
    error: Option<String>,
    result: Option<String>,
    refresh_at: f64,
    revision: u64,
    request: Option<RequestTask>,
    writing: bool,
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
        self.previous = None;
        self.selected = None;
        self.offset = 0;
        self.interface = None;
        self.confirm = None;
        self.result = None;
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

    fn receive(&mut self, response: Result<Snapshot, String>) {
        self.request = None;
        let write = std::mem::take(&mut self.writing);
        match response {
            Ok(mut snapshot) => {
                self.error = None;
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
        self.watch.scope.as_ref().is_none_or(|scope| {
            self.registration.context.as_ref().is_some_and(|current| {
                current.same_request_context(scope)
                    && current.workstation_id == scope.workstation_id
            })
        })
    }

    fn open_watch(&mut self, screen: Screen, selected: Option<u64>, tx: &mut Tx) {
        if !self.watch_supported() || !self.watch_scope_matches() {
            return;
        }
        let previous = self.watch.screen;
        if self.page != screen.page() {
            self.navigate_destination(screen.page(), tx);
        }
        if previous != Some(screen) || self.watch.selected != selected {
            if previous != Some(screen) {
                self.watch.offset = 0;
            }
            if previous != Some(screen)
                && !matches!(previous, Some(Screen::Graph | Screen::Investigation))
            {
                self.watch.previous = previous;
            }
            self.watch.result = None;
            self.watch.confirm = None;
            tx.focus("watch-back", tx.focus_visible());
            tx.scroll_to_y("watch-scroll", 0.0);
        }
        self.watch.screen = Some(screen);
        self.watch.selected = selected;
        if previous.is_none() {
            self.watch_command(Command::Status);
        }
    }

    pub(crate) fn leave_watch(&mut self, tx: &mut Tx) {
        if self.watch.confirm.take().is_some() {
            tx.focus("watch-back", tx.focus_visible());
            return;
        }
        if matches!(
            self.watch.screen,
            Some(Screen::Graph | Screen::Investigation | Screen::Settings | Screen::Tools)
        ) {
            if let Some(previous) = self.watch.previous {
                self.open_watch(previous, None, tx);
                self.watch.previous = None;
                return;
            }
        }
        let (target, key) = match self.page {
            Page::Brain => (Page::Brain, "watch-collection"),
            Page::Tools => (Page::Tools, "watch-device-tools"),
            _ => (Page::Workstation, "watch-open"),
        };
        self.navigate_destination(target, tx);
        tx.scroll_into_view(key);
        tx.focus(key, tx.focus_visible());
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
        if self.fixture || !self.watch.visible() || !self.scoped_logs.window_focused {
            return false;
        }
        tx.wake_after(Duration::from_secs(5));
        if self.watch.request.is_none() && now >= self.watch.refresh_at {
            self.watch_command(Command::Status);
            return true;
        }
        false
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
        if !self.watch.visible()
            || !self.watch_permitted(&command)
            || !self.watch_scope_matches()
            || self.watch.writing
        {
            return;
        }
        if self.fixture {
            self.watch.simulate(command);
            return;
        }
        self.watch.refresh_at = self.clock + 5.0;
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
        self.watch.writing = write;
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
                    state.watch.receive(result);
                }
            });
        });
        self.watch.request = Some(RequestTask(task.abort_handle()));
    }
}
