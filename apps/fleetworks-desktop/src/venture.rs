//! Venture keeps optional native apps independent of the workstation session.
//! No URI, executable path, environment credential or free-form command crosses this boundary.

mod library;
mod packs;
mod preferences;

use fleetworks_launch::{self as launch, Action, Instance, Intent, Product};
use fleetworks_ui::shell::Destination;
use fleetworks_updater::{Operation, Status};
use rune::{Key, KeyEvent, Tx};
use sha2::{Digest, Sha256};

use crate::app::State;

pub(crate) use library::view;
pub(crate) use preferences::{PackageChange, Preferences, OPTIONS};

const PRODUCTS: [Product; 2] = [Product::Vigil, Product::Bbk];
const CATALOG_CHECK_INTERVAL: f64 = 30.0 * 60.0;

fn index(product: Product) -> usize {
    match product {
        Product::Vigil => 0,
        Product::Bbk => 1,
        Product::Venture => unreachable!("Venture is managed by its platform installer"),
    }
}

pub(crate) fn name(product: Product) -> &'static str {
    match product {
        Product::Vigil => "Vigil",
        Product::Bbk => "BBK",
        Product::Venture => "Venture",
    }
}

#[derive(Default)]
pub(crate) struct Venture {
    pub(crate) open: bool,
    pub(crate) bundled: bool,
    tab: Tab,
    hub: Option<Product>,
    featured: Option<Product>,
    drawer: Option<Drawer>,
    confirm: Option<Operation>,
    release_notes_open: bool,
    packs: packs::Packs,
    review_packs: bool,
    restore: Option<String>,
    return_to: Option<Product>,
    workspace: String,
    pub(crate) primary: Option<Instance>,
    listener: Option<Instance>,
    check_running_at: f64,
    check_catalog_at: f64,
    core: App,
    products: [App; 2],
    pub(crate) preferences: Preferences,
    pub(crate) migration_request: Option<crate::connection::RequestTask>,
    pub(crate) migration_status: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drawer {
    Inbox,
    Assistant,
    Services,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Home,
    Apps,
    Downloads,
}

#[derive(Default)]
struct App {
    status: Status,
    installed: bool,
    busy: Option<Operation>,
    failed: Option<Operation>,
    remedy: Option<&'static str>,
    paused: bool,
    ready: bool,
    opening: bool,
    launch_error: bool,
    intent: Option<(Action, Option<String>)>,
    generation: u64,
    migrated: bool,
}

impl Venture {
    fn app(&self, product: Product) -> &App {
        match product {
            Product::Venture => &self.core,
            _ => &self.products[index(product)],
        }
    }

    fn app_mut(&mut self, product: Product) -> &mut App {
        match product {
            Product::Venture => &mut self.core,
            _ => &mut self.products[index(product)],
        }
    }
}

impl State {
    /// Scope matches registered workstation ownership. Direct offline shortcuts share
    /// only the offline profile and can never address a registered record.
    pub(crate) fn suite_workspace(&self) -> String {
        let Some(context) = &self.registration.context else {
            return "default".into();
        };
        let mut hash = Sha256::new();
        hash.update(context.deployment_id.as_bytes());
        hash.update([0]);
        hash.update(context.workstation_id.as_bytes());
        format!("{:x}", hash.finalize())
    }

    pub(crate) fn poll_venture(&mut self, tx: &mut Tx) -> bool {
        if self.fixture || self.services.as_ref().is_none_or(|s| s.ui.get().is_none()) {
            return false;
        }
        let workspace = self.suite_workspace();
        if self.venture.workspace != workspace {
            if !self.venture.workspace.is_empty() {
                self.cloud.clear();
            }
            let open = self.venture.open;
            self.venture = Venture {
                open,
                bundled: self.venture.bundled,
                primary: self.venture.primary.take(),
                packs: std::mem::take(&mut self.venture.packs),
                workspace: workspace.clone(),
                ..Venture::default()
            };
            if self
                .venture
                .primary
                .as_ref()
                .is_none_or(|instance| instance.workspace() != workspace)
            {
                self.venture.listener = Instance::listen(Product::Venture, &workspace).ok();
            }
            self.load_suite_preferences();
            for product in PRODUCTS {
                self.venture.app_mut(product).installed = launch::installed(product);
            }
            self.refresh_migration_marker();
            self.refresh_venture_catalog();
            return true;
        }
        if self.venture.listener.is_some() || self.venture.primary.is_some() {
            tx.wake_after(std::time::Duration::from_millis(250));
        }
        let mut changed = false;
        // Only the current workspace may populate the cloud. Drain stale offline
        // hints while registered, using the existing launch heartbeat.
        for instance in self
            .venture
            .listener
            .iter()
            .chain(self.venture.primary.iter())
        {
            for _ in 0..16 {
                let Some(hint) = instance.poll_hint() else {
                    break;
                };
                if instance.workspace() != workspace {
                    continue;
                }
                let activity = match hint {
                    launch::ActivityHint::Operation(activity) => activity,
                    launch::ActivityHint::Decision(decision) => {
                        if let Some(receipt) = crate::telemetry::bbk(decision) {
                            self.cloud.record_decision(receipt, self.clock);
                            changed = true;
                        }
                        continue;
                    }
                };
                use crate::cloud::Signal;
                use launch::ActivityOperation;
                let (signal, label) = match activity.operation {
                    ActivityOperation::BbkPlanning => (Signal::Process, "Planning move"),
                    ActivityOperation::BbkCommitted => (Signal::Verified, "Command saved"),
                    ActivityOperation::BbkRejected => (Signal::Warning, "Command rejected"),
                };
                self.cloud.record(
                    crate::cloud::Source::Bbk,
                    signal,
                    label,
                    u64::from(activity.units),
                    self.clock,
                );
            }
        }
        if self.clock >= self.venture.check_catalog_at {
            self.refresh_venture_catalog();
            changed = true;
        }
        if self.venture.open && self.clock >= self.venture.check_running_at {
            self.venture.check_running_at = self.clock + 1.0;
            for product in PRODUCTS {
                let app = self.venture.app_mut(product);
                let ready = app.installed && launch::running(product, &workspace);
                changed |= app.ready != ready;
                app.ready = ready;
            }
        }
        let receive = |instance: &Instance| {
            instance.poll_if(|intent| {
                intent.action == Action::Open
                    || (intent.workspace == workspace
                        && PRODUCTS.contains(&intent.return_to)
                        && self.venture.confirm.is_none()
                        && !self.venture.review_packs
                        && !self.has_active_confirmation()
                        && (matches!(
                            intent.action,
                            Action::Home | Action::Workstation | Action::Settings
                        ) || matches!(
                            (intent.action, intent.return_to),
                            (Action::OpenBbk, Product::Vigil) | (Action::OpenVigil, Product::Bbk)
                        ) || (matches!(intent.action, Action::Studio | Action::Assistant)
                            && intent.return_to == Product::Vigil
                            && self.watch_supported()
                            && intent
                                .record
                                .as_deref()
                                .and_then(|id| id.parse::<u64>().ok())
                                .is_some_and(|id| id > 0))))
            })
        };
        let Some(intent) = self
            .venture
            .listener
            .as_ref()
            .and_then(receive)
            .or_else(|| self.venture.primary.as_ref().and_then(receive))
        else {
            return changed;
        };
        if intent.product == Product::Venture && intent.action == Action::Open {
            if let Some(ui) = self.services.as_ref().and_then(|s| s.ui.get()) {
                ui.focus();
            }
            return true;
        }
        if let Some(ui) = self.services.as_ref().and_then(|s| s.ui.get()) {
            ui.focus();
        }
        match intent.action {
            Action::Home => self.select_suite_destination(Destination::Home, tx),
            Action::Workstation => self.select_suite_destination(Destination::Workstation, tx),
            Action::OpenBbk => self.select_suite_destination(Destination::Bbk, tx),
            Action::OpenVigil => self.select_suite_destination(Destination::Vigil, tx),
            Action::Settings => {
                self.venture.return_to = Some(intent.return_to);
                self.open_product_settings(intent.return_to);
            }
            // Older Vigil windows sent Assistant. Resolve those IDs only in Studio.
            Action::Studio | Action::Assistant
                if intent.return_to == Product::Vigil && self.watch_supported() =>
            {
                if let Some(id) = intent
                    .record
                    .and_then(|id| id.parse::<u64>().ok())
                    .filter(|id| *id > 0)
                {
                    self.venture.open = false;
                    self.open_vigil_handoff(id, tx);
                }
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn refresh_migration_marker(&mut self) {
        self.venture.app_mut(Product::Bbk).migrated = !self.fixture
            && launch::data_dir(Product::Bbk, &self.suite_workspace())
                .is_ok_and(|dir| dir.join(".bbk-migrated").is_file());
    }

    pub(crate) fn open_product_settings(&mut self, product: Product) {
        self.settings_section = crate::workstation_settings::SettingsSection::General;
        self.open_workstation_settings();
        self.settings_window.open_product(product);
    }

    pub(crate) fn return_from_product_settings(&mut self) {
        if let Some(product) = self.venture.return_to.take() {
            if launch::running(product, &self.suite_workspace()) {
                self.launch_app(product, Action::Open, None);
            }
        }
    }

    fn refresh_venture_catalog(&mut self) {
        self.venture.check_catalog_at = self.clock + CATALOG_CHECK_INTERVAL;
        for product in [Product::Venture, Product::Bbk, Product::Vigil] {
            if !self.venture.app(product).paused {
                self.app_operation(product, Operation::Refresh);
            }
        }
    }

    pub(crate) fn show_applications(&mut self, tx: &mut Tx) {
        self.workspace_areas_open = false;
        self.host_pulse_open = false;
        self.venture.restore = Some(tx.focused().unwrap_or(Destination::Home.key()).to_owned());
        self.venture.open = true;
        self.venture.tab = Tab::Home;
        self.venture.hub = None;
        self.venture.confirm = None;
        self.venture.review_packs = false;
        self.refresh_venture_catalog();
        tx.focus(Destination::Home.key(), tx.by_keys() || tx.focus_visible());
    }

    pub(crate) fn select_suite_destination(&mut self, destination: Destination, tx: &mut Tx) {
        if self.has_active_confirmation()
            || self.venture.confirm.is_some()
            || self.venture.review_packs
        {
            return;
        }
        match destination {
            Destination::Home if self.venture.open => self.select_venture_tab(Tab::Home, tx),
            Destination::Home => self.show_applications(tx),
            Destination::Workstation if self.venture.open => self.return_to_workstation(tx),
            Destination::Workstation => {}
            Destination::Bbk | Destination::Vigil => {
                let product = if destination == Destination::Bbk {
                    Product::Bbk
                } else {
                    Product::Vigil
                };
                self.venture.featured = Some(product);
                if self.venture.app(product).installed {
                    self.launch_app(product, Action::Open, None);
                } else {
                    if !self.venture.open {
                        self.show_applications(tx);
                    }
                    library::open_hub(self, product, tx);
                }
            }
            _ => {}
        }
    }

    fn select_venture_tab(&mut self, tab: Tab, tx: &mut Tx) {
        let leave_detail = self.venture.hub.is_some()
            && (tab == Tab::Home || (tab == Tab::Apps && self.venture.tab == Tab::Apps));
        if self.venture.tab != tab || leave_detail {
            self.workstation_menu = None;
            if leave_detail {
                self.venture.hub = None;
            }
            self.venture.tab = tab;
            self.venture.confirm = None;
            self.venture.release_notes_open = false;
            self.venture.review_packs = false;
            tx.scroll_to("venture-main", 0.0, 0.0);
        }
    }

    pub(crate) fn return_to_workstation(&mut self, tx: &mut Tx) {
        self.venture.open = false;
        self.workstation_menu = None;
        self.host_pulse_open = false;
        self.venture.confirm = None;
        self.venture.review_packs = false;
        if self.startup.active() {
            tx.focus("startup-applications", tx.by_keys() || tx.focus_visible());
            return;
        }
        let restore = self
            .venture
            .restore
            .take()
            .unwrap_or_else(|| Destination::Workstation.key().into());
        tx.focus(restore, tx.by_keys() || tx.focus_visible());
    }

    pub(crate) fn application_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if self.stop_embedded_confirmation.is_some() || self.startup.distributed_dialog_open() {
            return false;
        }
        if event.is_command('k') && !event.mods.shift && !self.venture_search_blocked() {
            if !tx.key_repeat() {
                if self.commands.open {
                    self.dismiss_command_panel(tx);
                } else {
                    self.open_command_panel_from(tx);
                }
            }
            return true;
        }
        if event.key != Key::Escape {
            return false;
        }
        if tx.key_repeat() {
            return true;
        }
        if self.commands.open {
            self.dismiss_command_panel(tx);
        } else if self.host_pulse_open {
            self.host_pulse_open = false;
            tx.focus(crate::views::WORKSTATION_FOLDER_TOGGLE, true);
        } else if self.venture.review_packs {
            self.cancel_pack_review(tx);
        } else if self.venture.confirm.take().is_some() {
            tx.focus("venture-remove", true);
        } else if self.dismiss_workstation_actions(tx) {
            return true;
        } else if self.venture.drawer.is_some() {
            library::dismiss_context(self, tx);
        } else if self.venture.tab == Tab::Downloads {
            let tab = if self.venture.hub.is_some() {
                Tab::Apps
            } else {
                Tab::Home
            };
            self.select_venture_tab(tab, tx);
            tx.focus(
                if tab == Tab::Apps {
                    "venture-apps"
                } else {
                    "venture-home"
                },
                true,
            );
        } else if let Some(product) = self.venture.hub.take() {
            tx.focus(format!("details-{}", name(product)), true);
        } else if self.venture.tab != Tab::Home {
            self.select_venture_tab(Tab::Home, tx);
            tx.focus("venture-home", true);
        } else {
            self.return_to_workstation(tx);
        }
        true
    }

    pub(crate) fn venture_search_blocked(&self) -> bool {
        self.venture.open && (self.venture.review_packs || self.venture.confirm.is_some())
    }

    pub(crate) fn clear_venture_context(&mut self) {
        if self.venture.open {
            self.venture.drawer = None;
        }
    }

    fn launch_app(&mut self, product: Product, action: Action, record: Option<String>) {
        if self.fixture
            || self.venture.app(product).opening
            || self.venture.workspace != self.suite_workspace()
        {
            return;
        }
        let Some(services) = &self.services else {
            return;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return;
        };
        let workspace = self.suite_workspace();
        let app = self.venture.app_mut(product);
        app.intent = Some((action, record.clone()));
        if !app.installed {
            self.venture.open = true;
            self.venture.tab = Tab::Apps;
            self.venture.hub = Some(product);
            self.app_operation(product, Operation::Refresh);
            return;
        }
        app.opening = true;
        app.ready = false;
        app.launch_error = false;
        services.runtime.spawn_blocking(move || {
            let success = Intent::new(product, &workspace, action, record)
                .and_then(launch::launch)
                .is_ok();
            let installed = launch::installed(product);
            ui.update(move |state, _| {
                if state.suite_workspace() != workspace {
                    return;
                }
                let app = state.venture.app_mut(product);
                app.opening = false;
                app.ready = success;
                app.launch_error = !success;
                app.installed = installed;
                if success {
                    app.intent = None;
                } else {
                    state.venture.open = true;
                    state.venture.tab = Tab::Apps;
                    state.venture.hub = Some(product);
                }
            });
        });
    }

    fn app_operation(&mut self, product: Product, op: Operation) {
        if self.fixture || self.venture.preferences.package_change {
            return;
        }
        if product == Product::Venture
            && !matches!(
                op,
                Operation::Refresh
                    | Operation::Update
                    | Operation::Pause
                    | Operation::Resume
                    | Operation::Cancel
            )
        {
            return;
        }
        let Some(services) = &self.services else {
            return;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return;
        };
        let workspace = self.suite_workspace();
        let app = self.venture.app_mut(product);
        if app.busy.is_some() && !matches!(op, Operation::Pause | Operation::Cancel) {
            return;
        }
        app.generation += 1;
        let generation = app.generation;
        app.busy = Some(op);
        app.failed = None;
        app.remedy = None;
        services.runtime.spawn_blocking(move || {
            let result = fleetworks_updater::operate(product, op, |status| {
                let scope = workspace.clone();
                ui.update(move |state, _| {
                    if state.venture.workspace != scope {
                        return;
                    }
                    let app = state.venture.app_mut(product);
                    if app.generation == generation {
                        app.status = status;
                    }
                });
            });
            let installed = product == Product::Venture || launch::installed(product);
            ui.update(move |state, _| {
                if state.venture.workspace != workspace {
                    return;
                }
                let bundled = state.venture.bundled;
                let app = state.venture.app_mut(product);
                if app.generation != generation {
                    return;
                }
                app.busy = None;
                app.installed = installed;
                match result {
                    Ok(mut status) => {
                        if matches!(op, Operation::Pause | Operation::Cancel) {
                            let message = status.message;
                            status = app.status.clone();
                            status.message = message;
                            if op == Operation::Cancel {
                                status.staged = None;
                                status.fraction = 0.0;
                            }
                        }
                        if matches!(op, Operation::Install | Operation::Repair | Operation::Update | Operation::Uninstall) {
                            app.launch_error = false;
                        }
                        app.status = status;
                        app.paused = matches!(op, Operation::Pause);
                        if op == Operation::Uninstall {
                            app.ready = false;
                        }
                    }
                    Err(error) => {
                        app.failed = Some(op);
                        app.remedy = update_remedy(&error.to_string()).or_else(|| {
                            (product == Product::Venture && op == Operation::Refresh).then_some(
                                "The signed core catalog is unavailable. Check for updates again when Venture can reach the update service.",
                            ).or_else(|| (bundled && op == Operation::Refresh).then_some(
                                "Bundled package unavailable. Extract the complete Nightly archive again and reopen Venture.",
                            ))
                        });
                        app.status.available = None;
                        app.status.preview_installer = None;
                    }
                }
                if product != Product::Venture && !matches!(op, Operation::Refresh | Operation::Pause) {
                    let failed = app.failed.is_some();
                    state.record_app_notice(product, op, failed);
                    if bundled && !failed && op == Operation::Uninstall {
                        state.app_operation(product, Operation::Refresh);
                    }
                }
            });
        });
    }
}

impl State {
    /// Populate the actual Applications surface without touching packages or private storage.
    #[doc(hidden)]
    pub fn fixture_venture(&mut self, scene: &str) {
        if !self.fixture {
            return;
        }
        self.venture.open = true;
        if scene.starts_with("cloud") {
            // Headless windows receive no OS focus event. The pulse scenes
            // represent an actively watched, moving foreground trace.
            self.scoped_logs.window_focused = matches!(
                scene,
                "cloud-pulse" | "cloud-detail" | "cloud-spiral" | "cloud-origin"
            );
            self.cloud.fixture(scene);
        }
        self.venture.bundled = matches!(scene, "bundled" | "bundled-installed" | "bbk-installed");
        self.venture.core.status.installed = Some("1.0.0".into());
        for product in PRODUCTS {
            let bundled = self.venture.bundled;
            let app = self.venture.app_mut(product);
            app.status.available = Some("2.0.0".into());
            app.status.download_bytes = if bundled { 0 } else { 20 * 1024 * 1024 };
            app.status.peak_bytes = 75 * 1024 * 1024;
            app.status.notes = "Synthetic package for native layout review.".into();
            match scene {
                "installed" | "apps-library" | "running" | "update" | "bundled-installed"
                | "bbk-installed" => {
                    app.installed = true;
                    app.status.installed =
                        Some(if scene == "update" { "1.0.0" } else { "2.0.0" }.into());
                    app.ready = scene == "running";
                }
                "downloads" | "downloads-inbox" | "downloads-preview"
                    if product == Product::Bbk =>
                {
                    app.busy = Some(Operation::Install);
                    app.status.message = "Downloading".into();
                    app.status.fraction = 0.4;
                }
                "loading" => app.busy = Some(Operation::Refresh),
                "unavailable" => app.status.available = None,
                "stale" => {
                    app.status.available = None;
                    app.failed = Some(Operation::Refresh);
                    app.status.refreshed_at = 1_800_000_000;
                }
                "cancelled" => app.status.message = "Cancelled".into(),
                _ => {}
            }
        }
        match scene {
            "bbk" | "bbk-installed" | "vigil" | "bundled-installed" => {
                self.venture.tab = Tab::Apps;
                self.venture.hub = Some(if matches!(scene, "bbk" | "bbk-installed") {
                    Product::Bbk
                } else {
                    Product::Vigil
                });
            }
            "apps-library" => self.venture.tab = Tab::Apps,
            "downloads" => self.venture.tab = Tab::Downloads,
            "downloads-preview" => {
                self.venture.tab = Tab::Downloads;
                let status = &mut self.venture.core.status;
                status.installed = Some("1.0.1-nightly.42".into());
                status.preview_installer = Some(fleetworks_updater::PreviewInstaller {
                    version: "1.0.1-nightly.46".into(),
                    download_url: "https://xxxcess.github.io/noziro/".into(),
                });
                status.message = "New preview installer available".into();
            }
            "inbox" | "downloads-inbox" => {
                if scene == "downloads-inbox" {
                    self.venture.tab = Tab::Downloads;
                }
                self.venture.drawer = Some(Drawer::Inbox);
                self.record_app_notice(Product::Bbk, Operation::Update, false);
            }
            _ => {}
        }
    }
}

// Never pass untrusted network responses, paths, or verification diagnostics to Inbox.
fn update_remedy(message: &str) -> Option<&'static str> {
    Some(match message {
        "Venture is managed by the platform installer" => "Core updates on this channel use the platform installer.",
        "Bundled app missing or damaged. Reinstall Venture Nightly." | "Incompatible Nightly catalog. Reinstall Venture Nightly." => "Package unavailable or damaged. Extract the complete matching Venture Nightly archive again.",
        "Install an approved Venture release first" | "Missing Developer ID team" => "Install an approved Venture release to enable workstation packs.",
        "Embedded resources unavailable on this platform" => "No workstation packs are available for this OS and architecture.",
        "Resource installation in progress" => "Another installation is in progress. Wait for it to finish, then retry.",
        "Insufficient free space for both packs" => "Free disk space for both workstation packs, then retry.",
        "Resource verification failed" | "Installed resources failed validation" | "Missing paired runtime" | "Missing resource directory" => "Resource verification failed. Check for a new release before retrying.",
        "Incompatible resource inventory. Update Venture first." | "A matched Embedded and Assistant release is required" => "These packs do not match this Venture release. Check for a Venture update.",
        "No approved resources" | "Wrong pack channel" => "No approved workstation packs are available on this channel. Check your release channel and retry.",
        "No previous version" => "There is no previous version to restore.",
        "Close the application before changing its installation" => "Close the app, then retry the change.",
        "Insufficient space for staged installation" => "Free disk space for the staged installation and retry.",
        "Application health check failed" => "The candidate could not start. Check runtime requirements and retry.",
        "Previous release is no longer authorized" | "Storage downgrade refused" | "Downgrade refused" => "This version is incompatible with current records. Choose an authorized newer release.",
        "Upgrade Venture before installing this version" => "Upgrade Venture before installing this version.",
        "Rollout paused" => "Release paused. Check again later.",
        "No package for this platform" => "No compatible package for this OS and architecture.",
        "Download interrupted" => "Connection interrupted. Retry to resume the download.",
        "Archive verification failed" | "Published bytes changed for installed version" => "Package verification failed. Check for a new release before retrying.",
        _ if message.starts_with("Requires ") => "This system does not meet the minimum runtime version.",
        _ if message.starts_with("No trusted release root") => "This Venture build has no trusted release keys. Install an approved Venture build to enable downloads.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Mods, Runtime};

    #[test]
    fn venture_host_pulse_tracks_the_embedded_connection_and_returns_to_applications() {
        use crate::connection::ConnectionStatus;
        use crate::workstation_dashboard::HostMetrics;
        use fleetworks_workstation::native::BackendKind;
        for size in [(640., 480.), (1040., 700.), (1280., 800.)] {
            let mut state = State::fixture();
            state.fixture_venture("applications");
            state.backend_kind = BackendKind::Local;
            state.connection.status = ConnectionStatus::Connected;
            state.apply_host_metrics(Ok(HostMetrics {
                cpu_percent: Some(25.0),
                memory_percent: Some(41.0),
                disk_percent: Some(70.0),
                ..HostMetrics::default()
            }));
            let mut rt = Runtime::new(state, crate::app::view, size, Env::new(true, 1.0));
            rt.set_system_reduced_motion(true);
            for _ in 0..4 {
                rt.frame(0.016);
            }
            let open_backend_menu = |rt: &mut Runtime<State>| {
                let (x, y) = rt.find(crate::views::WORKSTATION_FOLDER_TOGGLE).unwrap();
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.016);
            };
            assert!(rt.find("toolbar-telemetry").is_none());
            open_backend_menu(&mut rt);
            let (x, y) = rt.find("toolbar-telemetry").unwrap();
            assert!(x < rt.find(crate::views::WORKSTATION_FOLDER_TOGGLE).unwrap().0);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.016);
            assert!(rt.find("host-pulse-details").is_some());
            let tree = rt.accessibility_json().to_string();
            for label in [
                "Embedded online",
                "CPU · 25.0%",
                "Memory · 41.0%",
                "Disk · 70.0%",
            ] {
                assert!(tree.contains(label), "{label}");
            }
            rt.key(KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            });
            rt.frame(0.016);
            assert!(rt.state.venture.open && rt.find("host-pulse-details").is_none());
            rt.update(|state, _| state.connection.status = ConnectionStatus::Disconnected);
            rt.frame(0.016);
            assert!(rt.find("toolbar-telemetry").is_none());
            open_backend_menu(&mut rt);
            assert!(rt
                .accessibility_json()
                .to_string()
                .contains("Embedded offline"));
        }
    }

    #[test]
    fn bundled_apps_open_offline_and_offer_local_actions_only() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = State::fixture();
            state.startup = crate::startup::Startup::cold_launch();
            state.fixture_venture("bundled");
            let mut rt = Runtime::new(state, crate::app::view, size, Env::new(true, 1.0));
            rt.set_system_reduced_motion(true);
            for _ in 0..4 {
                rt.frame(0.016);
            }
            assert!(rt.find("primary-Vigil").is_some());
            assert!(rt.find("primary-BBK").is_some());
            assert!(rt.find("venture-packs").is_none());
            assert!(!rt.state.connected());
            let tree = rt.accessibility_json().to_string();
            assert!(tree.contains("Install these bundled apps offline"));
            assert!(tree.contains("registered Embedded workstation"));
            rt.update(|state, _| state.fixture_venture("bundled-installed"));
            rt.frame(0.016);
            assert!(rt.find("Vigil-Repair").is_some());
            assert!(rt.find("Vigil-Rollback").is_none());
            assert!(rt.find("venture-remove").is_some());
            assert!(rt
                .elements()
                .iter()
                .any(|element| element.text.as_deref() == Some("Bundled")));
            let tree = rt.accessibility_json().to_string();
            assert!(!tree.contains("Download 0.0 MiB"));
            let (x, y) = rt
                .find(Destination::Workstation.key())
                .expect("workstation chooser");
            assert!(x > 0. && x < size.0 && y > 0. && y < size.1);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.016);
            assert!(!rt.state.venture.open);
            assert!(rt.state.startup.active());
            assert!(!rt.state.connected());
        }
    }

    #[test]
    fn home_inbox_docks_and_switches_between_notifications_assistant_and_services() {
        use fleetworks_contracts::readiness::{
            ReadinessCheck, ReadinessCheckId, ReadinessState, WorkstationReadiness,
        };

        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = crate::tests::registered_fixture();
            state.fixture_venture("applications");
            let timestamp = "2026-12-01T12:00:00Z";
            state.readiness = crate::app::Load::Ready(WorkstationReadiness::new(
                "synthetic-deployment".into(),
                timestamp.into(),
                vec![ReadinessCheck::new(
                    ReadinessCheckId::Datastore,
                    ReadinessState::Ready,
                    "ready".into(),
                    String::new(),
                    timestamp.into(),
                )],
            ));
            let mut runtime = Runtime::new(state, crate::app::view, size, Env::new(true, 1.0));
            runtime.set_system_reduced_motion(true);
            runtime.frame(0.0);
            runtime.frame(0.016);
            let click = |runtime: &mut Runtime<State>, key| {
                let (x, y) = runtime.find(key).unwrap_or_else(|| panic!("missing {key}"));
                runtime.pointer_down(x, y);
                runtime.pointer_up(x, y);
                runtime.frame(0.016);
            };

            let center = runtime.presented("venture-main").unwrap().0;
            click(&mut runtime, "venture-inbox");
            assert_eq!(runtime.state.venture.drawer, Some(Drawer::Inbox));
            assert!(runtime.find("inbox-filter").is_some());
            let dock = runtime.presented("venture-context-dock").unwrap().0;
            let reflowed = runtime.presented("venture-main").unwrap().0;
            if size.0 >= 960.0 {
                assert!(reflowed[2] < center[2]);
                assert!(reflowed[0] + reflowed[2] / 2.0 < center[0] + center[2] / 2.0);
                assert!(reflowed[0] + reflowed[2] <= dock[0]);
            } else {
                assert_eq!(reflowed, center);
            }

            click(&mut runtime, "venture-context-assistant");
            assert_eq!(runtime.state.venture.drawer, Some(Drawer::Assistant));
            runtime.update(|_, tx| tx.focus("venture-context-assistant", true));
            runtime.frame(0.016);
            runtime.key(KeyEvent {
                key: Key::Right,
                mods: Mods::default(),
            });
            runtime.frame(0.016);
            assert_eq!(runtime.state.venture.drawer, Some(Drawer::Services));
            assert_eq!(runtime.presented("venture-context-dock").unwrap().0, dock);
            let elements = runtime.elements();
            let services = elements
                .iter()
                .find(|node| node.key.as_deref() == Some("venture-context-services"))
                .expect("Services tab");
            assert_eq!(services.label.as_deref(), Some("Services"));
            assert!(!elements.iter().any(|node| {
                node.path.starts_with(&services.path) && node.text.as_deref() == Some("Services")
            }));
            assert!(runtime.find("inbox-services-filter").is_some());
            assert!(runtime.find("inbox-service-check-datastore").is_some());

            click(&mut runtime, "venture-context-inbox");
            assert_eq!(runtime.state.venture.drawer, Some(Drawer::Inbox));
            click(&mut runtime, "venture-drawer-close");
            assert!(runtime.find("venture-context-dock").is_none());
            assert_eq!(runtime.presented("venture-main").unwrap().0, center);

            click(&mut runtime, "venture-inbox");
            click(&mut runtime, "venture-context-services");
            click(&mut runtime, "inbox-service-check-datastore");
            assert!(!runtime.state.venture.open);
            assert_eq!(runtime.state.page, crate::app::Page::Workstation);
        }
    }

    #[test]
    fn selecting_bbk_details_changes_the_featured_action_and_inbox_returns_focus() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = State::fixture();
            state.fixture_venture("applications");
            let mut rt = Runtime::new(state, crate::app::view, size, Env::new(true, 1.0));
            rt.set_system_reduced_motion(true);
            for _ in 0..4 {
                rt.frame(0.016);
            }
            for (key, expected) in [
                ("details-BBK", Some(Product::Bbk)),
                ("venture-back", None),
                ("venture-home", None),
                ("venture-featured", Some(Product::Bbk)),
            ] {
                rt.update(|_, tx| tx.focus(key, true));
                rt.frame(0.016);
                rt.key(KeyEvent {
                    key: Key::Enter,
                    mods: Mods::default(),
                });
                rt.frame(0.016);
                assert_eq!(rt.state.venture.hub, expected, "{key}");
            }
            let (x, y) = rt.find("venture-inbox").expect("application notices");
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.016);
            assert!(rt.find("venture-drawer-close").is_some());
            assert_eq!(rt.state.venture.hub, Some(Product::Bbk));
            if size.0 >= 960.0 {
                assert!(rt.find("venture-back").is_some());
            }
            rt.update(|state, tx| {
                state.application_key(
                    &KeyEvent {
                        key: Key::Escape,
                        mods: Mods::default(),
                    },
                    tx,
                );
            });
            rt.frame(0.016);
            assert!(rt.find("venture-back").is_some());
            rt.update(|_, tx| assert_eq!(tx.focused(), Some("venture-inbox")));
        }
    }

    #[test]
    fn applications_restore_the_invoking_page_and_keep_drawers_reachable() {
        for (width, height) in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = State::fixture();
            state.page = crate::Page::Tools;
            state.fixture_venture("applications");
            state.venture.open = false;
            let mut runtime = Runtime::new(
                state,
                crate::app::view,
                (width, height),
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.set_system_reduced_motion(true);
            for i in 0..4 {
                runtime.frame(i as f64 / 60.0);
            }
            runtime.update(|_, tx| tx.focus("nav-jobs", true));
            runtime.frame(0.07);
            runtime.update(|state, tx| state.show_applications(tx));
            runtime.frame(0.08);
            assert!(runtime.find("venture-check").is_none());
            for key in [
                "venture-featured",
                "primary-BBK",
                "details-Vigil",
                "open-workstation-settings",
            ] {
                let (x, y) = runtime.find(key).expect(key);
                assert!(x > 0.0 && x < width && y > 0.0 && y < height, "{key}");
            }
            assert!(runtime.find("venture-profile").is_none());
            let (x, y) = runtime
                .find(Destination::Vigil.key())
                .expect("Vigil quick launch");
            assert!(x > 0.0 && x < width && y > 0.0 && y < height);
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            runtime.frame(0.1);
            assert_eq!(runtime.state.venture.hub, Some(Product::Vigil));
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains("Start Vigil"));
            {
                let (x, y) = runtime.find("venture-downloads").expect("Downloads drawer");
                assert!(x > 0.0 && x < width && y > 0.0 && y < height);
                runtime.pointer_down(x, y);
                runtime.pointer_up(x, y);
                runtime.frame(0.2);
                assert!(runtime.find("venture-check").is_some());
            }
            runtime.update(|state, tx| {
                let escape = KeyEvent {
                    key: Key::Escape,
                    mods: Mods::default(),
                };
                state.application_key(&escape, tx);
                assert!(state.venture.tab == Tab::Apps);
                assert_eq!(state.venture.hub, Some(Product::Vigil));
                state.application_key(&escape, tx);
                assert!(state.venture.hub.is_none());
                state.application_key(&escape, tx);
                assert!(state.venture.tab == Tab::Home);
                state.application_key(&escape, tx);
            });
            assert!(!runtime.state.venture.open);
            assert_eq!(runtime.state.page, crate::Page::Tools);
            runtime.frame(0.25);
            runtime.update(|_, tx| assert_eq!(tx.focused(), Some("nav-jobs")));
        }
    }

    #[test]
    fn downloads_offer_manual_preview_without_an_install_action() {
        let mut state = State::fixture();
        state.fixture_venture("downloads-preview");
        let mut runtime = Runtime::new(state, crate::app::view, (1280., 800.), Env::new(true, 1.0));
        runtime.set_system_reduced_motion(true);
        for _ in 0..4 {
            runtime.frame(0.016);
        }
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Manual install · 1.0.1-nightly.46"));
        assert!(runtime.find("venture-preview-installer").is_some());
        assert!(runtime.find("Venture-Update").is_none());
    }

    #[test]
    fn downloads_show_a_verified_core_candidate_without_a_restart_action() {
        let mut state = State::fixture();
        state.fixture_venture("downloads");
        let candidate = "2.0.0-nightly.2";
        state.venture.core.status.available = Some(candidate.into());
        state.venture.core.status.staged = Some(candidate.into());
        state.venture.core.status.catalog = fleetworks_updater::CatalogStatus::Verified;
        let mut runtime = Runtime::new(state, crate::app::view, (1280., 800.), Env::new(true, 1.0));
        runtime.set_system_reduced_motion(true);
        for _ in 0..4 {
            runtime.frame(0.016);
        }
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Venture + Workstation"));
        assert!(tree.contains(&format!("{candidate} downloaded and verified")));
        assert!(runtime.find("Venture-Cancel").is_some());
        assert!(runtime.find("Venture-Update").is_none());
    }

    #[test]
    fn venture_home_and_package_studio_reach_real_workspace_routes() {
        let mut state = crate::tests::registered_fixture();
        state.backend_kind = fleetworks_workstation::native::BackendKind::Local;
        assert!(state.studio_bbk_supported());
        state.fixture_venture("installed");
        let mut runtime = Runtime::new(state, crate::app::view, (1280., 800.), Env::new(true, 1.0));
        runtime.set_system_reduced_motion(true);
        runtime.frame(0.016);
        let click = |view: &mut Runtime<State>, key: &str| {
            let position = view.find(key).unwrap_or_else(|| panic!("Missing {key}"));
            view.pointer_down(position.0, position.1);
            view.pointer_up(position.0, position.1);
            view.frame(0.016);
        };
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Open Workstation"));
        click(&mut runtime, "venture-featured");
        assert!(!runtime.state.venture.open);
        runtime.update(|state, tx| state.show_applications(tx));
        runtime.frame(0.016);
        click(&mut runtime, "venture-manage-apps");
        assert!(runtime.find("venture-workstation-tile").is_some());
        click(&mut runtime, "details-BBK");
        assert_eq!(runtime.state.venture.hub, Some(Product::Bbk));
        click(&mut runtime, "venture-studio");
        assert!(!runtime.state.venture.open);
        assert_eq!(
            runtime.state.workspace_route(),
            crate::workspace_navigation::WorkspaceRoute::Studio
        );
        assert!(runtime.accessibility_json().to_string().contains("BBK"));
    }
}
