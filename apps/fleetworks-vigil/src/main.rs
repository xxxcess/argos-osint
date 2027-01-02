//! Fleetworks Vigil. Only an explicit scope confirmation starts observation.
mod capture;
mod connection;
mod view;

use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant};

use anyhow::Result;
use connection::Connection;
use fleetworks_contracts::watch::check::CorrelationRecheck;
use fleetworks_contracts::watch::sources::{SourceKind, SourceSelection};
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
    Sources { opener: &'static str },
    Refresh,
    Lookup { id: u64, sha256: String },
}

impl Confirm {
    fn opener(&self) -> &'static str {
        match self {
            Self::Scope => "watch-start",
            Self::Sources { opener } => opener,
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
    snapshot_expired: bool,
    message: Option<String>,
    launch_reply: Option<mpsc::Receiver<String>>,
    result: Option<(u64, String)>,
    correlation_recheck: Option<CorrelationRecheck>,
    files: bool,
    network: bool,
    providers: bool,
    retain_history: bool,
    source_draft: SourceSelection,
    warnings_only: bool,
    traffic: view::traffic::Selection,
    studio: view::products::Studio,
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
            self.studio = Default::default();
            self.correlation_recheck = None;
            self.files = false;
            self.network = false;
            self.providers = false;
            self.retain_history = false;
            self.message = Some("Vigil preferences unavailable. Check Settings in Venture.".into());
            return;
        };
        let files = settings.get("files").is_none_or(|value| value == true);
        let network = settings.get("network").is_none_or(|value| value == true);
        let retain_history = settings
            .get("retain_history")
            .is_none_or(|value| value == true);
        if (files, network, retain_history) != (self.files, self.network, self.retain_history)
            && matches!(
                self.confirmation,
                Some(Confirm::Scope | Confirm::Sources { .. })
            )
        {
            self.confirmation = None;
            self.message = Some("Scope changed. Review the new scope before starting.".into());
        }
        if (files, network, retain_history) != (self.files, self.network, self.retain_history) {
            self.studio = Default::default();
            self.correlation_recheck = None;
        }
        self.retain_history = retain_history;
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
        self.studio = Default::default();
        self.reply = None;
        self.confirmation = None;
        self.source_draft = SourceSelection::default();
        self.result = None;
        self.correlation_recheck = None;
        self.message = None;
        self.read_at = None;
        self.failed = true;
        self.snapshot_expired = false;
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
        if !matches!(request, WindowRequest::Status | WindowRequest::Check { .. }) {
            self.studio.clear_review();
        }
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
            self.snapshot_expired = true;
            return;
        }
        self.pending = false;
        self.failed = false;
        self.snapshot_expired = false;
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
        let scope = |current: &WindowReply| {
            (
                current.maintenance,
                current.owned,
                current.snapshot.access,
                current.snapshot.enabled,
                current.snapshot.session_after_id,
                current
                    .snapshot
                    .source_catalog
                    .as_ref()
                    .map(|catalog| catalog.selection()),
            )
        };
        // A fresh reply can arrive before poll has cleared an expired session.
        let scope_changed = self.stale()
            || self
                .reply
                .as_ref()
                .is_some_and(|old| scope(old) != scope(&reply));
        self.read_at = Some(received);
        if scope_changed {
            self.studio = Default::default();
            self.correlation_recheck = None;
        } else if let Some(previous) = &self.reply {
            self.studio
                .refresh_patterns(previous, &reply, self.warnings_only);
        }
        if let Some(recheck) = reply.snapshot.correlation_recheck.take().filter(|recheck| {
            !scope_changed && matches && self.selected == Some(recheck.observation_id)
        }) {
            self.correlation_recheck = Some(recheck);
        }
        self.reply = Some(reply);
        if stop {
            self.send(WindowRequest::Stop);
        }
        let keep_source_review =
            matches!(self.confirmation, Some(Confirm::Sources { .. })) && self.can_edit_sources();
        if !self.can_confirm() && !keep_source_review {
            self.confirmation = None;
        }
    }

    fn can_edit_sources(&self) -> bool {
        self.retain_history
            && !self.stale()
            && self.reply.as_ref().is_some_and(|reply| {
                reply.maintenance
                    && (!reply.snapshot.enabled || reply.owned)
                    && reply.snapshot.source_catalog.is_some()
            })
    }

    fn review_sources(&mut self, opener: &'static str, tx: &mut Tx) {
        if !self.can_edit_sources() {
            return;
        }
        self.source_draft = self
            .reply
            .as_ref()
            .and_then(|reply| reply.snapshot.source_catalog.as_ref())
            .map_or_else(SourceSelection::default, |catalog| catalog.selection());
        self.confirmation = Some(Confirm::Sources { opener });
        tx.scroll_to_y("watch-scroll", 0.0);
        tx.focus("watch-cancel", tx.focus_visible());
    }

    fn source_allowed(&self, kind: SourceKind) -> bool {
        match kind {
            SourceKind::FileMetadata | SourceKind::FileHashes | SourceKind::FileHosts => self.files,
            SourceKind::Interfaces | SourceKind::TcpSockets | SourceKind::RegisteredRequests => {
                self.network
            }
            _ => false,
        }
    }

    fn toggle_source(&mut self, kind: SourceKind) {
        if !self.can_edit_sources() || !self.source_allowed(kind) {
            return;
        }
        let enabled = !self.source_draft.enabled(kind);
        self.source_draft.set(kind, enabled);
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
            Some(Confirm::Sources { .. }) => {
                self.can_edit_sources()
                    && reply
                        .snapshot
                        .source_catalog
                        .as_ref()
                        .is_some_and(|catalog| {
                            self.source_draft.is_valid_for(catalog)
                                && SourceKind::ALL.into_iter().all(|kind| {
                                    !self.source_draft.enabled(kind) || self.source_allowed(kind)
                                })
                        })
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
            Confirm::Sources { .. } => WindowRequest::ConfirmStartSources {
                sources: self.source_draft,
            },
            Confirm::Refresh => WindowRequest::ConfirmRefresh,
            Confirm::Lookup { id, sha256 } => WindowRequest::ConfirmLookup { id, sha256 },
        });
    }

    fn open(&mut self, screen: Screen, selected: Option<u64>, tx: &mut Tx) {
        self.studio.clear_review();
        self.screen = screen;
        self.selected = selected;
        self.page = 0;
        self.confirmation = None;
        self.message = None;
        self.result = None;
        self.correlation_recheck = None;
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
        if let Some(request) = self.confirmation.take() {
            tx.focus(request.opener(), tx.focus_visible());
        } else if self.unregistered {
            tx.focus("watch-venture", tx.focus_visible());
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
        let record = if action == Action::Studio {
            let Some(id) = self.selected.filter(|id| self.record(*id).is_some()) else {
                return;
            };
            Some(id.to_string())
        } else {
            None
        };
        let Some(instance) = &self.instance else {
            return;
        };
        if self.launch_reply.is_some() || self.confirmation.is_some() {
            return;
        }
        let recovery = "Open Venture for this workspace and retry.";
        let workspace = instance.workspace().to_owned();
        let (sender, receiver) = mpsc::sync_channel(1);
        // A cross-window acknowledgement can take seconds. Keep servicing the
        // Vigil lease and confirmation UI while the typed launch is in flight.
        let worker = std::thread::Builder::new()
            .name("vigil-handoff".into())
            .spawn(move || {
                let result = Intent::new(Product::Venture, &workspace, action, record)
                    .and_then(|intent| launch(intent.returning_to(Product::Vigil)));
                let message = if result.is_ok() {
                    "Venture accepted the request.".into()
                } else {
                    recovery.into()
                };
                let _ = sender.send(message);
            });
        if worker.is_ok() {
            self.launch_reply = Some(receiver);
            self.message = Some("Contacting Venture…".into());
        } else {
            self.message = Some(recovery.into());
        }
    }
}

fn poll(state: &mut WatchState, _: f64, tx: &mut Tx) -> bool {
    let Some(instance) = state.instance.as_ref() else {
        return false;
    };
    tx.wake_after(Duration::from_millis(if state.pending { 80 } else { 300 }));
    let mut changed = false;
    let intent = instance.poll_if(|intent| {
        intent.action == Action::Open
            || (!state.unregistered
                && state.confirmation.is_none()
                && intent.return_to == Product::Venture
                && match intent.action {
                    Action::Studio => intent
                        .record
                        .as_ref()
                        .is_none_or(|id| valid_observation(id)),
                    Action::Review => intent
                        .record
                        .as_ref()
                        .is_some_and(|id| valid_observation(id)),
                    _ => false,
                })
    });
    if let Some(reply) = &state.launch_reply {
        let message = match reply.try_recv() {
            Ok(message) => Some(message),
            Err(TryRecvError::Disconnected) => {
                Some("The application did not respond. Retry from Venture.".into())
            }
            Err(TryRecvError::Empty) => None,
        };
        if let Some(message) = message {
            state.launch_reply = None;
            state.message = Some(message);
            changed = true;
        }
    }
    if let Some(intent) = intent {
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
        state.studio = Default::default();
        state.correlation_recheck = None;
        state.reply = None;
        state.confirmation = None;
        state.result = None;
        state.read_at = None;
        state.snapshot_expired = true;
        changed = true;
    }
    if !state.pending && !state.failed && state.next_refresh.is_none_or(|time| now >= time) {
        state.send(WindowRequest::Status);
        changed = true;
    }
    changed
}

fn valid_observation(id: &str) -> bool {
    id.parse::<u64>().is_ok_and(|value| value > 0) && id.bytes().all(|byte| byte.is_ascii_digit())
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
        if flag == "--capture-review" {
            return capture::write_review(directory.as_ref());
        }
    }
    let Some(instance) = Instance::start(Product::Vigil)? else {
        return Ok(());
    };
    #[cfg(target_os = "linux")]
    rune::tooling::set_app_id(Product::Vigil.executable());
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
