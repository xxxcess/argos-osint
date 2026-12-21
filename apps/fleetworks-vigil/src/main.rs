//! Fleetworks Vigil. Only an explicit scope confirmation starts observation.
mod capture;
mod connection;
mod view;

use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use anyhow::Result;
use connection::Connection;
use fleetworks_contracts::watch::{Observation, WindowFrame, WindowReply, WindowRequest};
use fleetworks_launch::{launch, preferences, Action, Instance, Intent, Product};
use rune::{App, AppHandle, AppSpec, Key, KeyEvent, Tx};

const MAX_AGE: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Screen {
    #[default]
    Current,
    Files,
    Network,
    Tools,
    Patterns,
    Investigate,
    Graph,
    Replay,
}

#[derive(Clone)]
enum Confirm {
    Scope,
    Refresh,
    Lookup { id: u64, sha256: String },
}

impl Confirm {
    fn opener(&self) -> &'static str {
        match self {
            Self::Scope => "watch-start",
            Self::Refresh => "watch-refresh",
            Self::Lookup { .. } => "watch-lookup",
        }
    }
}

struct ReturnPoint {
    id: u64,
    screen: Screen,
    opener: String,
    page: usize,
}

#[derive(Default)]
struct WatchState {
    instance: Option<Instance>,
    handle: Option<AppHandle<Self>>,
    connection: Option<Connection>,
    unregistered: bool,
    reply: Option<WindowReply>,
    screen: Screen,
    page: usize,
    selected: Option<u64>,
    back: Vec<ReturnPoint>,
    confirmation: Option<Confirm>,
    next_refresh: Option<Instant>,
    read_at: Option<Instant>,
    pending: bool,
    pending_id: Option<u64>,
    stop_when_idle: bool,
    failed: bool,
    message: Option<String>,
    result: Option<(u64, String)>,
    files: bool,
    network: bool,
    providers: bool,
    retain_history: bool,
    warnings_only: bool,
}

impl WatchState {
    // The default workspace has no registered owner. Never connect it to
    // another workspace's broker, even if registration changes in Venture.
    fn for_workspace(workspace: &str) -> Result<Self> {
        let unregistered = workspace == "default";
        Ok(Self {
            unregistered,
            connection: if unregistered {
                None
            } else {
                Some(Connection::new(workspace.to_owned())?)
            },
            ..Self::default()
        })
    }

    fn reload_settings(&mut self) {
        let Some(instance) = &self.instance else {
            return;
        };
        let Ok(settings) = preferences(Product::Vigil, instance.workspace()) else {
            self.files = false;
            self.network = false;
            self.providers = false;
            self.retain_history = false;
            self.message = Some("Vigil preferences unavailable. Check Settings in Venture.".into());
            return;
        };
        let files = settings.get("files").is_none_or(|value| value == true);
        let network = settings.get("network").is_none_or(|value| value == true);
        if (files, network) != (self.files, self.network)
            && matches!(self.confirmation, Some(Confirm::Scope))
        {
            self.confirmation = None;
            self.message = Some("Scope changed. Review the new scope before starting.".into());
        }
        self.retain_history = settings
            .get("retain_history")
            .is_none_or(|value| value == true);
        self.files = files;
        self.network = network;
        self.providers = settings["providers"].as_bool().unwrap_or(false);
    }

    fn stale(&self) -> bool {
        self.read_at.is_some_and(|time| time.elapsed() >= MAX_AGE)
    }

    fn record(&self, id: u64) -> Option<&Observation> {
        if self.stale() {
            return None;
        }
        let reply = self.reply.as_ref()?;
        reply
            .snapshot
            .observations
            .iter()
            .chain(reply.exact.iter())
            .find(|record| record.id == id)
    }

    fn disconnect(&mut self) {
        self.reply = None;
        self.confirmation = None;
        self.result = None;
        self.message = None;
        self.read_at = None;
        self.failed = true;
        self.pending = false;
        self.pending_id = None;
        self.stop_when_idle = false;
    }

    fn send(&mut self, request: WindowRequest) {
        if self.pending {
            if matches!(request, WindowRequest::Stop) {
                self.stop_when_idle = true;
            } else {
                self.message = Some("A request is in progress. Retry when it finishes.".into());
            }
            return;
        }
        if matches!(request, WindowRequest::Status) {
            self.next_refresh = None;
        } else if !matches!(request, WindowRequest::Stop) && (self.reply.is_none() || self.stale())
        {
            return;
        }
        let Some(connection) = &self.connection else {
            return;
        };
        let frame = WindowFrame {
            request,
            selected: self.selected,
        };
        if connection.requests.try_send(frame).is_err() {
            self.disconnect();
            return;
        }
        self.pending_id = self.selected;
        self.pending = true;
        self.failed = false;
    }

    fn accept(&mut self, received: Instant, mut reply: WindowReply) {
        // A reply may have sat in the queue while the window was suspended.
        if received.elapsed() >= MAX_AGE {
            self.disconnect();
            return;
        }
        self.pending = false;
        self.failed = false;
        self.read_at = Some(received);
        let matches = self.pending_id.take() == self.selected;
        // Activity such as reviewing several warnings must not postpone renewal.
        let next = received + Duration::from_millis(if reply.owned { 1400 } else { 4000 });
        self.next_refresh = matches.then_some(self.next_refresh.unwrap_or(next).min(next));
        if let Some(result) = reply.snapshot.result.take().filter(|_| matches) {
            if let Some(id) = self.selected {
                self.result = Some((id, result));
            } else {
                self.message = Some(result);
            }
        }
        let stop = std::mem::take(&mut self.stop_when_idle) && reply.owned;
        self.reply = Some(reply);
        if stop {
            self.send(WindowRequest::Stop);
        }
        if !self.can_confirm() {
            self.confirmation = None;
        }
    }

    fn can_confirm(&self) -> bool {
        let Some(reply) = &self.reply else {
            return false;
        };
        if !reply.maintenance || self.stale() {
            return false;
        }
        match &self.confirmation {
            Some(Confirm::Scope) => {
                self.retain_history && !reply.snapshot.enabled && (self.files || self.network)
            }
            Some(Confirm::Refresh) => self.providers,
            Some(Confirm::Lookup { id, sha256 }) => {
                self.providers
                    && self.selected == Some(*id)
                    && self
                        .record(*id)
                        .is_some_and(|row| row.sha256.as_ref() == Some(sha256))
            }
            None => false,
        }
    }

    fn confirm(&mut self, tx: &mut Tx) {
        if self.pending || !self.can_confirm() {
            return;
        }
        let consent = self.confirmation.take().expect("validated confirmation");
        tx.focus(consent.opener(), tx.focus_visible());
        self.send(match consent {
            Confirm::Scope => WindowRequest::ConfirmStart {
                files: self.files,
                network: self.network,
            },
            Confirm::Refresh => WindowRequest::ConfirmRefresh,
            Confirm::Lookup { id, sha256 } => WindowRequest::ConfirmLookup { id, sha256 },
        });
    }

    fn open(&mut self, screen: Screen, selected: Option<u64>, tx: &mut Tx) {
        self.screen = screen;
        self.selected = selected;
        self.page = 0;
        self.confirmation = None;
        self.message = None;
        self.result = None;
        self.next_refresh = None;
        tx.scroll_to_y("watch-scroll", 0.0);
    }

    fn investigate(&mut self, id: u64, opener: String, tx: &mut Tx) {
        if self.back.len() == 12 {
            self.back.remove(0);
        }
        self.back.push(ReturnPoint {
            id: self.selected.unwrap_or(id),
            screen: self.screen,
            opener,
            page: self.page,
        });
        self.open(Screen::Investigate, Some(id), tx);
        tx.focus("watch-back", tx.focus_visible());
    }

    fn back(&mut self, tx: &mut Tx) {
        if self.unregistered {
            tx.focus("watch-venture", tx.focus_visible());
            return;
        }
        if let Some(request) = self.confirmation.take() {
            tx.focus(request.opener(), tx.focus_visible());
        } else if let Some(point) = self.back.pop() {
            let selected = matches!(
                point.screen,
                Screen::Graph | Screen::Investigate | Screen::Replay
            )
            .then_some(point.id);
            self.open(point.screen, selected, tx);
            self.page = point.page;
            tx.focus(point.opener.clone(), tx.focus_visible());
            tx.scroll_into_view(point.opener);
        } else {
            self.open(Screen::Current, None, tx);
            tx.focus("watch-current-view", tx.focus_visible());
        }
    }

    fn venture(&mut self, action: Action) {
        let Some(instance) = &self.instance else {
            return;
        };
        let record = if action == Action::Studio {
            let Some(id) = self.selected.filter(|id| self.record(*id).is_some()) else {
                return;
            };
            Some(id.to_string())
        } else {
            None
        };
        let outcome = Intent::new(Product::Venture, instance.workspace(), action, record)
            .and_then(|intent| launch(intent.returning_to(Product::Vigil)));
        self.message = Some(
            if outcome.is_ok() {
                "Continue in Venture."
            } else {
                "Open Venture in this workspace and retry."
            }
            .into(),
        );
    }
}

fn poll(state: &mut WatchState, _: f64, tx: &mut Tx) -> bool {
    let Some(instance) = state.instance.as_ref() else {
        return false;
    };
    tx.wake_after(Duration::from_millis(if state.pending { 80 } else { 300 }));
    let mut changed = false;
    if let Some(intent) = instance.poll() {
        if let Some(handle) = &state.handle {
            handle.open();
        }
        if state.unregistered {
            return true;
        }
        if let Some(id) = intent
            .record
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|id| *id > 0)
        {
            state.back.clear();
            state.open(Screen::Investigate, Some(id), tx);
        } else if intent.action == Action::Studio {
            state.back.clear();
            state.open(Screen::Patterns, None, tx);
        }
        changed = true;
    }
    if state.unregistered {
        return changed;
    }
    if let Some(connection) = &state.connection {
        match connection.replies.try_recv() {
            Ok(Some((received, reply))) => {
                state.reload_settings();
                state.accept(received, reply);
                changed = true;
            }
            Ok(None) | Err(TryRecvError::Disconnected) => {
                state.disconnect();
                return true;
            }
            Err(TryRecvError::Empty) => {}
        }
    }
    let now = Instant::now();
    if state.stale() {
        state.reply = None;
        state.confirmation = None;
        state.result = None;
        state.read_at = None;
        changed = true;
    }
    if !state.pending && !state.failed && state.next_refresh.is_none_or(|time| now >= time) {
        state.send(WindowRequest::Status);
        changed = true;
    }
    changed
}

fn on_key(state: &mut WatchState, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape && !tx.key_repeat() {
        state.back(tx);
        return true;
    }
    false
}

fn spec() -> AppSpec<WatchState> {
    AppSpec {
        min_size: Some((640.0, 480.0)),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new(
            "Fleetworks Vigil",
            (1024.0, 640.0),
            WatchState::default,
            view::view,
        )
    }
}

fn main() -> Result<()> {
    if std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--health-check")])
    {
        return capture::health_check();
    }
    if let [flag, directory] = std::env::args_os().skip(1).collect::<Vec<_>>().as_slice() {
        if flag == "--capture" {
            return capture::write(directory.as_ref());
        }
    }
    let Some(instance) = Instance::start(Product::Vigil)? else {
        return Ok(());
    };
    let session = WatchState::for_workspace(instance.workspace())?;
    let spec = spec();
    let preferred = spec.size;
    let app = App::new(spec);
    let handle = app.handle();
    let app = app.init(move || WatchState {
        instance: Some(instance),
        handle: Some(handle),
        ..session
    });
    fleetworks_ui::run_fitted(app, preferred).map_err(anyhow::Error::msg)
}
