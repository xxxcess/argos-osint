//! Secondary Rune Settings host. The main State remains the connection and effects owner.

use std::sync::Arc;
use std::time::Duration;

use fleetworks_contracts::chat::QaPhase;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::embedded_resources::EmbeddedResourcePreferences;
use fleetworks_contracts::embedded_resources::ResourcePreset;
use fleetworks_contracts::resource_admission::ResourceSettingsStatus;
use fleetworks_contracts::Client;
use fleetworks_launch::Product;
use fleetworks_workstation::native::AppearancePreferences;
use fleetworks_workstation::native::BackendKind;
use fleetworks_workstation::native::CredentialStorage;
use rune::App;
use rune::AppHandle;
use rune::AppSpec;
use rune::Cx;
use rune::El;
use rune::ScrollSpec;
use rune::TextEdit;
use rune::Tx;
use rune::WindowHandle;
use rune::WindowOptions;
use rune::WindowSpec;
use rune_kit::Kit;
use rune_kit::SegmentedControl;
use rune_kit::Switch;
use rune_kit::TextInput;

use crate::accessibility::Accessibility;
use crate::accessibility::ViewPreferences;
use crate::app::Load;
use crate::app::Page;
use crate::connection::ConnectionStatus;
use crate::inbox_qa::AssistantHealth;
use crate::material;
use crate::material::MetalFinish;
use crate::pairing::PairingFailure;
use crate::pairing::PairingStage;
use crate::resource_settings::Resource;
use crate::theme;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::venture::PackageChange;
use crate::workstation_settings::SettingsSection;
use crate::State;

const PAIR_BUTTON: &str = "settings-pair-distributed";
const PAIR_ORIGIN: &str = "settings-pair-origin/value/input";
const REFRESH: Duration = Duration::from_millis(400);

#[derive(Default)]
pub(crate) struct SettingsWindow {
    host: Option<(AppHandle<SettingsWindowState>, WindowHandle)>,
    published: Option<Snapshot>,
    appearance_status: AppearanceStatus,
    appearance_root: Option<Arc<fleetworks_workstation::native::NativeContainer>>,
    pairing_epoch: Option<u64>,
    pending_switch: Option<PendingSwitch>,
    switch_error: Option<&'static str>,
    sheet_open: bool,
    sheet_focused: bool,
}

struct PendingSwitch {
    epoch: u64,
    origin: String,
    storage: CredentialStorage,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum AppearanceStatus {
    #[default]
    Waiting,
    Loading,
    Ready,
    Saving,
    ReadFailed,
    SaveFailed,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Scope {
    epoch: u64,
    origin_revision: u64,
    profile_revision: u64,
    registration: Option<RegisteredContext>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Snapshot {
    suite: crate::venture::Preferences,
    scope: Scope,
    embedded: bool,
    embedded_active: bool,
    embedded_unavailable: bool,
    optional_packs: bool,
    unsaved_edits: bool,
    connection: &'static str,
    health: &'static str,
    registration: &'static str,
    can_register: bool,
    can_pair: bool,
    pair_origin: String,
    recovery_origin: Option<String>,
    pairing: PairingStage,
    pairing_storage: CredentialStorage,
    owns_pairing: bool,
    pairing_paused: bool,
    switch_pending: bool,
    switch_error: Option<&'static str>,
    resources: Option<EmbeddedResourcePreferences>,
    live_resources: Option<ResourceSettingsStatus>,
    resources_saving: bool,
    resources_error: bool,
    resources_status: &'static str,
    assistant: Option<AssistantHealth>,
    inference: Option<(bool, u64)>,
    runtime_diagnostics: Vec<String>,
    appearance: AppearancePreferences,
    appearance_status: AppearanceStatus,
}

#[derive(Default)]
struct SettingsWindowState {
    main: Option<AppHandle<State>>,
    snapshot: Snapshot,
    section: SettingsSection,
    accessibility: Accessibility,
    pairing_draft: Option<PairingDraft>,
    diagnostics_open: bool,
    folder_open: bool,
    folder_error: bool,
    copied: bool,
    visible: bool,
    focused: bool,
    fixture: bool,
}

struct PairingDraft {
    origin: TextEdit,
    storage: CredentialStorage,
    submitted: bool,
    confirm_switch: bool,
    error: Option<&'static str>,
}

impl PairingDraft {
    fn new(origin: &str, submitted: bool) -> Self {
        Self {
            origin: TextEdit::new(origin),
            storage: CredentialStorage::SystemKeyring,
            submitted,
            confirm_switch: false,
            error: None,
        }
    }
}

#[derive(Clone, Copy)]
enum AppearanceChange {
    Material(bool),
    Motion(bool),
    Transparency(bool),
}

#[derive(Clone)]
enum Command {
    PackageSetting(PackageChange),
    ProductSetting(Product, &'static str, bool),
    ReloadProducts,
    ApplicationLibrary,
    ReviewWorkstationPacks,
    Select(SettingsSection),
    Readiness,
    RetryRegistration,
    Resource(Resource, ResourcePreset),
    RetryResources,
    Inference(bool, u64),
    Appearance(AppearanceChange),
    RetryAppearance,
    Sheet(bool),
    Pair {
        origin: String,
        storage: CredentialStorage,
        confirmed: bool,
    },
}

pub(crate) fn install(app: &mut App<State>) -> SettingsWindow {
    let main = app.handle();
    let spec = AppSpec {
        min_size: Some((640.0, 480.0)),
        poll: Some(poll),
        scenes: &[
            ("settings-appearance", |state| {
                settings_fixture(state, SettingsSection::Appearance);
                state.snapshot.appearance.reduced_motion = true;
                state.snapshot.appearance.reduced_transparency = true;
                state.accessibility.appearance = state.snapshot.appearance;
            }),
            ("settings-workstation", |state| {
                settings_fixture(state, SettingsSection::Workstation)
            }),
            ("settings-computer", |state| {
                settings_fixture(state, SettingsSection::Resources);
                state.snapshot.assistant = Some(AssistantHealth::Ready);
                state.snapshot.inference = Some((true, 1));
                state.snapshot.resources_status = "Changes apply when Embedded next starts.";
            }),
            ("settings-pairing-draft", |state| {
                settings_fixture(state, SettingsSection::Workstation);
                state.pairing_draft = Some(PairingDraft::new(&state.snapshot.pair_origin, false));
            }),
        ],
        ..AppSpec::new(
            "Fleetworks Settings",
            (720.0, 620.0),
            SettingsWindowState::default,
            view,
        )
    };
    let settings = App::new(spec)
        .chrome(rune::Chrome {
            full_size_content: false,
            traffic_lights: None,
            drag_regions: false,
        })
        .init(move || SettingsWindowState {
            main: Some(main),
            ..SettingsWindowState::default()
        })
        .on_focus(|state, focused, _| {
            state.focused = focused;
            if focused {
                state.accessibility.invalidate();
            }
            if let Some(main) = &state.main {
                main.update(move |owner, _| owner.settings_pairing_focus(focused));
            }
        })
        .on_close(|state, _| {
            state.visible = false;
            state.folder_open = false;
            state.folder_error = false;
            state.focused = false;
            state.pairing_draft = None;
            if let Some(main) = &state.main {
                main.update(|owner, tx| owner.settings_window_closed(tx));
            }
        });
    let (handle, window) = app.window(WindowSpec::from_app("settings", settings).options(
        WindowOptions {
            visible: false,
            ..WindowOptions::default()
        },
    ));
    SettingsWindow {
        host: Some((handle, window)),
        ..SettingsWindow::default()
    }
}

fn settings_fixture(state: &mut SettingsWindowState, section: SettingsSection) {
    state.main = None;
    state.fixture = true;
    state.section = section;
    state.snapshot = Snapshot {
        embedded: true,
        embedded_active: true,
        optional_packs: true,
        connection: "Connected",
        registration: "Registered",
        health: "Ready",
        can_pair: true,
        pair_origin: "https://gateway.example.test".into(),
        resources: Some(EmbeddedResourcePreferences::default()),
        resources_status: "Reading live limits",
        assistant: Some(AssistantHealth::Off),
        appearance_status: AppearanceStatus::Ready,
        ..Snapshot::default()
    };
}

impl SettingsWindow {
    pub(crate) fn installed(&self) -> bool {
        self.host.is_some()
    }

    pub(crate) fn open(
        &self,
        section: SettingsSection,
        pairing: bool,
        reveal: Option<&'static str>,
    ) {
        if let Some((handle, window)) = &self.host {
            handle.update(move |state, tx| {
                state.visible = true;
                state.select(section);
                if pairing && state.pairing_draft.is_none() {
                    state.open_pairing(tx);
                }
                if let Some(key) = reveal {
                    tx.scroll_into_view(key);
                }
            });
            window.open();
        }
    }

    pub(crate) fn open_product(&self, product: Product) {
        if let Some((handle, _)) = &self.host {
            handle.update(move |state, tx| {
                state.select(SettingsSection::Applications);
                let key = format!("suite-{}", product.name());
                tx.scroll_into_view(&key);
                tx.focus(format!("suite-{}-first", product.name()), true);
            });
        }
    }

    pub(crate) fn close(&self) {
        if let Some((_, window)) = &self.host {
            window.close();
        }
    }

    pub(crate) fn owns_pairing(&self, epoch: u64) -> bool {
        self.pairing_epoch == Some(epoch)
    }
}

impl State {
    fn settings_scope(&self) -> Scope {
        Scope {
            epoch: self.connection.epoch,
            origin_revision: self.origin_revision,
            profile_revision: self.connection_profiles.draft_revision,
            registration: self.registration.context.clone(),
        }
    }

    fn settings_unsaved_edits(&self) -> bool {
        (self.connection_profiles.editing && self.connection_profiles.selected_id.is_some())
            || self.configuration.draft_revision != self.configuration.saved_draft_revision
    }

    fn settings_can_pair(&self) -> bool {
        self.workspaces.container.is_some()
            && !self.startup.active()
            && !self.setup_gateway
            && !self.connection_profiles.busy
            && !self.connection_profiles.embedded_folder.open
            && !self.local_backend.stopping
            && !self.has_active_confirmation()
            && !self.resource_save_pending()
            && self.connection.status != ConnectionStatus::Connecting
    }

    pub(crate) fn open_pairing_settings(&mut self) -> bool {
        if !self.settings_window.installed() || self.startup.active() {
            return false;
        }
        if self.has_active_confirmation() || self.commands.open {
            return true;
        }
        self.settings_open = true;
        self.select_settings_section(SettingsSection::Workstation);
        self.publish_settings_window();
        self.settings_window
            .open(SettingsSection::Workstation, true, None);
        true
    }

    pub(crate) fn publish_settings_window(&mut self) {
        if !self.settings_window.installed() {
            return;
        }
        self.load_appearance_if_needed();
        if self.settings_window.pairing_epoch.is_some()
            && !self.settings_window.owns_pairing(self.connection.epoch)
        {
            self.settings_window.pairing_epoch = None;
            self.settings_window.switch_error = None;
        }
        if !self.local_backend.stopping {
            if let Some(pending) = self.settings_window.pending_switch.take() {
                if self.connection.epoch == pending.epoch && self.settings_window.sheet_open {
                    if self.local_backend.last_shutdown_ack.is_some() {
                        self.start_settings_pairing(pending.origin, pending.storage);
                    } else {
                        self.settings_window.switch_error = Some(
                            "Embedded shutdown could not be confirmed. Check Workstation before retrying.",
                        );
                    }
                }
            }
        }
        if !self.settings_open {
            return;
        }
        let snapshot = self.settings_snapshot();
        if self.settings_window.published.as_ref() == Some(&snapshot) {
            return;
        }
        self.settings_window.published = Some(snapshot.clone());
        if let Some((handle, _)) = &self.settings_window.host {
            handle.update(move |state, tx| state.update_snapshot(snapshot, tx));
        }
    }

    fn settings_snapshot(&self) -> Snapshot {
        let embedded = self.is_local_backend();
        let connection = match self.connection.status {
            ConnectionStatus::Connected => "Connected",
            ConnectionStatus::Connecting => "Connecting",
            ConnectionStatus::Failed(_) => "Connection failed",
            ConnectionStatus::Disconnected => "Disconnected",
        };
        let registration = if self.connected() && self.registration.context.is_some() {
            "Registered"
        } else if self.connected()
            && matches!(self.registration.receipt, Load::Pending | Load::Loading)
        {
            "Registering"
        } else if self.connected() && matches!(self.registration.receipt, Load::Failed(_)) {
            "Registration failed"
        } else {
            "Not registered"
        };
        let recovery_origin = (session_recovery_allowed(&self.pairing.stage))
            .then(|| {
                if embedded {
                    self.pairing.saved_startup_origin().unwrap_or_default()
                } else {
                    self.connection.origin.text.as_str()
                }
            })
            .and_then(|origin| Client::canonical_origin(origin).ok());
        let pair_origin = if embedded {
            self.pairing
                .saved_startup_origin()
                .and_then(|origin| Client::canonical_origin(origin).ok())
        } else {
            Client::canonical_origin(&self.connection.origin.text).ok()
        }
        .unwrap_or_default();
        let resources = self.resource_settings.displayed(self.fixture);
        let live_resources = self.live_resource_status();
        let (health, _) = crate::readiness_cards::workstation_health(self);
        Snapshot {
            suite: self.venture.preferences.clone(),
            scope: self.settings_scope(),
            embedded,
            embedded_active: self.active_embedded_backend(),
            embedded_unavailable: embedded && self.nightly_without_embedded(),
            optional_packs: self.shows_workstation_pack_review(),
            unsaved_edits: self.settings_unsaved_edits(),
            connection,
            health,
            registration,
            can_register: self.connected()
                && self.registration.context.is_none()
                && self.can_register(),
            can_pair: self.settings_can_pair(),
            pair_origin,
            recovery_origin,
            pairing: self.pairing.stage.clone(),
            pairing_storage: self.pairing.storage_mode,
            owns_pairing: self.settings_window.owns_pairing(self.connection.epoch),
            pairing_paused: self.pairing.paused,
            switch_pending: self.settings_window.pending_switch.is_some(),
            switch_error: self.settings_window.switch_error,
            resources,
            live_resources: live_resources.cloned(),
            resources_saving: self.resource_settings.saving,
            resources_error: self.resource_settings.save_failed
                || matches!(self.resource_settings.preferences, Load::Failed(_)),
            resources_status: resource_status(self, resources, live_resources),
            assistant: self.assistant_health(),
            inference: self
                .inbox_qa_settings()
                .filter(|settings| {
                    self.can_manage_inbox_qa()
                        && !self.assistant_settings_unconfirmed()
                        && settings.phase != QaPhase::Stopping
                })
                .map(|settings| (settings.enabled, settings.revision)),
            runtime_diagnostics: runtime_diagnostics(self),
            appearance: self.accessibility.appearance,
            appearance_status: self.settings_window.appearance_status,
        }
    }

    fn apply_settings_command(&mut self, scope: Scope, command: Command, tx: &mut Tx) {
        if !self.settings_open {
            return;
        }
        match command {
            Command::Select(section) => self.select_settings_section(section),
            Command::Sheet(open) => self.set_settings_sheet(open),
            Command::Appearance(change) => self.save_appearance(change),
            Command::RetryAppearance => {
                if matches!(
                    self.settings_window.appearance_status,
                    AppearanceStatus::ReadFailed | AppearanceStatus::SaveFailed
                ) {
                    self.settings_window.appearance_status = AppearanceStatus::Waiting;
                }
            }
            command if scope == self.settings_scope() => match command {
                Command::PackageSetting(change) => self.change_package_settings(change),
                Command::ProductSetting(product, key, enabled) => {
                    self.save_suite_settings(Some((product, key, enabled)))
                }
                Command::ReloadProducts => self.load_suite_preferences(),
                Command::ApplicationLibrary => {
                    self.close_workstation_settings();
                    self.show_applications(tx);
                }
                Command::ReviewWorkstationPacks => {
                    self.open_workstation_pack_review_from_settings(tx)
                }
                Command::Resource(resource, preset) => self.save_resource_setting(resource, preset),
                Command::RetryResources => self.read_resource_settings(),
                Command::RetryRegistration => self.ensure_registration(),
                Command::Readiness => {
                    self.close_workstation_settings();
                    self.navigate_destination(Page::Workstation, tx);
                }
                Command::Inference(enabled, revision) => {
                    if self
                        .inbox_qa_settings()
                        .is_some_and(|settings| settings.revision == revision)
                    {
                        self.set_inbox_inference(enabled);
                    }
                }
                Command::Pair {
                    origin,
                    storage,
                    confirmed,
                } => self.request_settings_pairing(origin, storage, confirmed),
                _ => unreachable!("global Settings commands were handled above"),
            },
            Command::Pair { .. } => {
                self.settings_window.switch_error = Some(
                    "Workstation context changed. Review the current connection and try again.",
                )
            }
            _ => (),
        }
        self.publish_settings_window();
    }

    fn request_settings_pairing(
        &mut self,
        origin: String,
        storage: CredentialStorage,
        confirmed: bool,
    ) {
        self.settings_window.switch_error = None;
        let valid_origin = Client::canonical_origin(&origin)
            .is_ok_and(|canonical| canonical == origin && origin.len() <= 2048);
        if !self.settings_window.sheet_open || !self.settings_can_pair() || !valid_origin {
            self.settings_window.switch_error =
                Some("Pairing is unavailable for the current workstation state.");
            return;
        }
        if (self.active_embedded_backend() || self.settings_unsaved_edits()) && !confirmed {
            self.settings_window.switch_error =
                Some("Review the workstation switch before requesting pairing.");
            return;
        }
        if storage == CredentialStorage::SessionOnly
            && self.settings_snapshot().recovery_origin.as_deref() != Some(origin.as_str())
        {
            self.settings_window.switch_error =
                Some("Session-only recovery is unavailable for this gateway.");
            return;
        }
        if !self.is_local_backend() && self.connected() && self.connection.origin.text == origin {
            self.settings_window.switch_error = Some("This gateway is already connected.");
            return;
        }
        if self.active_embedded_backend() {
            self.local_backend.last_shutdown_ack = None;
            self.stop_local_backend();
            if self.local_backend.stopping {
                self.settings_window.pending_switch = Some(PendingSwitch {
                    epoch: self.connection.epoch,
                    origin,
                    storage,
                });
                return;
            }
        }
        self.start_settings_pairing(origin, storage);
    }

    fn start_settings_pairing(&mut self, origin: String, storage: CredentialStorage) {
        let restart = self.settings_snapshot().pair_origin == origin
            && matches!(
                self.pairing.stage,
                PairingStage::Failed(
                    PairingFailure::Denied
                        | PairingFailure::Expired
                        | PairingFailure::KeychainMissing
                        | PairingFailure::Authentication
                        | PairingFailure::SessionEnded
                )
            );
        self.set_backend_kind(BackendKind::Remote);
        if self.connection.origin.text != origin || self.connection_profiles.operator_token_override
        {
            self.connection.origin = TextEdit::new(&origin);
            self.profile_editor_changed(true);
        }
        match storage {
            CredentialStorage::SessionOnly => self.use_session_only_pairing(),
            _ => self.connect_pairing(restart),
        }
        self.settings_window.pairing_epoch = Some(self.connection.epoch);
        if !self.settings_window.sheet_focused {
            self.settings_pairing_focus(false);
        }
    }

    fn set_settings_sheet(&mut self, open: bool) {
        self.settings_window.sheet_open = open;
        if !open {
            self.settings_window.pending_switch = None;
            self.settings_window.switch_error = None;
            self.pause_settings_pairing();
            if self.pairing.stage == PairingStage::Connected {
                self.settings_window.pairing_epoch = None;
            }
        } else if self.settings_window.sheet_focused {
            self.settings_pairing_focus(true);
        }
    }

    fn pause_settings_pairing(&mut self) {
        if self.settings_window.owns_pairing(self.connection.epoch) {
            self.pairing_focus(false);
            self.settings_window.pairing_epoch = Some(self.connection.epoch);
        }
    }

    pub(crate) fn settings_pairing_focus(&mut self, focused: bool) {
        self.settings_window.sheet_focused = focused;
        if !focused {
            self.pause_settings_pairing();
        } else if self.settings_window.sheet_open
            && self.settings_window.owns_pairing(self.connection.epoch)
        {
            self.pairing_focus(true);
            self.settings_window.pairing_epoch = Some(self.connection.epoch);
        }
        self.publish_settings_window();
    }

    fn settings_window_closed(&mut self, tx: &mut Tx) {
        self.settings_open = false;
        self.set_settings_sheet(false);
        self.settings_window.sheet_focused = false;
        self.return_from_product_settings();
        tx.focus(
            "open-workstation-settings",
            tx.by_keys() || tx.focus_visible(),
        );
    }

    fn load_appearance_if_needed(&mut self) {
        let (Some(container), Some(services)) = (&self.workspaces.container, &self.services) else {
            return;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return;
        };
        let same_root = self
            .settings_window
            .appearance_root
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(container, current));
        if same_root && self.settings_window.appearance_status != AppearanceStatus::Waiting {
            return;
        }
        self.settings_window.appearance_root = Some(container.clone());
        self.settings_window.appearance_status = AppearanceStatus::Loading;
        let container = container.clone();
        services.runtime.spawn_blocking(move || {
            let result = container.appearance_preferences();
            ui.update(move |state, _| state.complete_appearance(&container, result, false));
        });
    }

    fn save_appearance(&mut self, change: AppearanceChange) {
        if !matches!(
            self.settings_window.appearance_status,
            AppearanceStatus::Ready | AppearanceStatus::SaveFailed
        ) {
            return;
        }
        let (Some(container), Some(services)) =
            (&self.settings_window.appearance_root, &self.services)
        else {
            return;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return;
        };
        let expected = self.accessibility.appearance;
        let mut preferences = expected;
        match change {
            AppearanceChange::Material(value) => preferences.opaque_material = value,
            AppearanceChange::Motion(value) => preferences.reduced_motion = value,
            AppearanceChange::Transparency(value) => preferences.reduced_transparency = value,
        }
        if preferences == self.accessibility.appearance {
            return;
        }
        self.settings_window.appearance_status = AppearanceStatus::Saving;
        let container = container.clone();
        services.runtime.spawn_blocking(move || {
            let result = container
                .save_appearance_preferences(expected, preferences)
                .map(|()| preferences);
            ui.update(move |state, _| state.complete_appearance(&container, result, true));
        });
    }

    fn complete_appearance(
        &mut self,
        container: &Arc<fleetworks_workstation::native::NativeContainer>,
        result: anyhow::Result<AppearancePreferences>,
        save: bool,
    ) {
        if !self
            .workspaces
            .container
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(container, current))
        {
            return;
        }
        self.settings_window.appearance_status = match result {
            Ok(preferences) => {
                self.accessibility.appearance = preferences;
                if save {
                    self.save_suite_settings(None);
                }
                AppearanceStatus::Ready
            }
            Err(_) if save => AppearanceStatus::SaveFailed,
            Err(_) => {
                self.accessibility.appearance = AppearancePreferences::default();
                AppearanceStatus::ReadFailed
            }
        };
        self.publish_settings_window();
    }
}

fn session_recovery_allowed(stage: &PairingStage) -> bool {
    matches!(
        stage,
        PairingStage::Failed(
            PairingFailure::KeychainDenied
                | PairingFailure::KeychainUnavailable
                | PairingFailure::SessionEnded
        )
    )
}

fn resource_status(
    state: &State,
    saved: Option<EmbeddedResourcePreferences>,
    live: Option<&ResourceSettingsStatus>,
) -> &'static str {
    if state.live_resource_status_failed() {
        "Live limits unavailable"
    } else if let Some(live) = live {
        if !live.preferences_available {
            "Could not apply saved limits"
        } else if saved.is_some_and(|saved| saved != live.desired) {
            "Waiting for Embedded to read saved limits"
        } else if live.applying() {
            "Applying at next checkpoint"
        } else if !live.effective_capacity.memory_measured || !live.effective_capacity.disk_measured
        {
            "Some resource measurements are unavailable"
        } else {
            "Limits apply at safe checkpoints while Embedded runs"
        }
    } else if state.can_read_live_resource_settings() {
        "Reading live limits"
    } else {
        "Changes apply when Embedded next starts"
    }
}

fn runtime_diagnostics(state: &State) -> Vec<String> {
    let mut rows = Vec::new();
    if let Some(capabilities) = state
        .connection
        .capabilities
        .as_ref()
        .filter(|_| state.connected())
    {
        rows.push(format!("API version · {}", capabilities.api_version));
        if let Some(build) = &capabilities.build {
            rows.push(format!("Build · {} ({})", build.version, build.revision));
        }
        if state.is_local_backend() {
            rows.extend(crate::local_backend::assess_local_capabilities(capabilities).warnings);
        }
    }
    if state.is_local_backend() {
        if state.local_backend.pipe_closed_error.is_some() {
            rows.push("Embedded IPC disconnected".into());
        }
        if state.local_backend.pressure_paused.is_some() {
            rows.push("Embedded work paused under resource pressure".into());
        }
        if state.local_backend.stopping {
            rows.push("Embedded companion stopping".into());
        }
    }
    rows
}

impl SettingsWindowState {
    fn send(&self, command: Command) {
        let scope = self.snapshot.scope.clone();
        if let Some(main) = &self.main {
            main.update(move |state, tx| state.apply_settings_command(scope, command, tx));
        }
    }

    fn choose_install_folder(&mut self, tx: &mut Tx) {
        if self.fixture || self.folder_open || self.snapshot.suite.busy {
            return;
        }
        self.folder_open = true;
        self.folder_error = false;
        let scope = self.snapshot.scope.clone();
        tx.open_folder(
            rune::FileDialogOptions {
                title: "Choose where to install Fleetworks applications".into(),
                ..Default::default()
            },
            move |state: &mut SettingsWindowState, result, tx| {
                if !state.folder_open {
                    return;
                }
                state.folder_open = false;
                if !state.visible
                    || state.section != SettingsSection::Applications
                    || state.snapshot.scope != scope
                {
                    return;
                }
                match result {
                    Ok(Some(path)) => {
                        state.send(Command::PackageSetting(PackageChange::Folder(path)))
                    }
                    Ok(None) => (),
                    Err(_) => state.folder_error = true,
                }
                tx.focus("suite-folder", tx.by_keys() || tx.focus_visible());
            },
        );
    }

    fn select(&mut self, section: SettingsSection) {
        if self.section != section {
            self.section = section;
            self.diagnostics_open = false;
            self.copied = false;
            self.send(Command::Select(section));
        }
    }

    fn open_category(&mut self, section: SettingsSection, tx: &mut Tx) {
        self.select(section);
        tx.scroll_to("settings-secondary-scroll", 0.0, 0.0);
    }

    fn open_pairing(&mut self, tx: &mut Tx) {
        let existing =
            self.snapshot.owns_pairing && self.snapshot.pairing != PairingStage::Connected;
        let mut draft = PairingDraft::new(&self.snapshot.pair_origin, existing);
        if existing {
            draft.storage = self.snapshot.pairing_storage;
        }
        self.pairing_draft = Some(draft);
        self.send(Command::Sheet(true));
        tx.focus(
            if existing {
                "settings-pairing-status"
            } else {
                PAIR_ORIGIN
            },
            tx.by_keys(),
        );
    }

    fn close_pairing(&mut self, tx: &mut Tx) {
        self.pairing_draft = None;
        self.send(Command::Sheet(false));
        tx.focus(PAIR_BUTTON, tx.by_keys() || tx.focus_visible());
    }

    fn update_snapshot(&mut self, snapshot: Snapshot, tx: &mut Tx) {
        let scope_changed = snapshot.scope != self.snapshot.scope;
        let pairing_kept = snapshot.owns_pairing || snapshot.switch_pending;
        if let Some(draft) = &mut self.pairing_draft {
            if draft.submitted && snapshot.switch_error.is_some() {
                draft.submitted = false;
                draft.error = snapshot.switch_error;
            } else if scope_changed && !pairing_kept {
                draft.submitted = false;
                draft.confirm_switch = false;
                draft.storage = CredentialStorage::SystemKeyring;
                draft.error = Some("Workstation context changed. Review the gateway URL before requesting pairing.");
                tx.focus(PAIR_ORIGIN, tx.focus_visible());
            }
        }
        self.accessibility.appearance = snapshot.appearance;
        self.snapshot = snapshot;
    }

    fn request_pairing(&mut self, tx: &mut Tx) {
        let Some(draft) = &mut self.pairing_draft else {
            return;
        };
        if draft.submitted || self.snapshot.switch_pending {
            return;
        }
        let Ok(origin) = Client::canonical_origin(&draft.origin.text) else {
            draft.error = Some(PairingFailure::InvalidOrigin.message());
            tx.focus(PAIR_ORIGIN, tx.by_keys() || tx.focus_visible());
            return;
        };
        if origin.len() > 2048 {
            draft.error = Some(PairingFailure::InvalidOrigin.message());
            return;
        }
        if (self.snapshot.embedded_active || self.snapshot.unsaved_edits) && !draft.confirm_switch {
            draft.confirm_switch = true;
            draft.error = None;
            tx.focus("settings-pairing-confirm", tx.by_keys());
            return;
        }
        draft.error = None;
        draft.origin = TextEdit::new(&origin);
        draft.submitted = true;
        let command = Command::Pair {
            origin,
            storage: draft.storage,
            confirmed: draft.confirm_switch,
        };
        self.send(command);
        tx.focus(
            "settings-pairing-status",
            tx.by_keys() || tx.focus_visible(),
        );
    }
}

fn poll(state: &mut SettingsWindowState, _: f64, tx: &mut Tx) -> bool {
    if state.visible && state.focused {
        if let Some(main) = &state.main {
            main.wake();
            tx.wake_after(REFRESH);
        }
    }
    false
}

fn view(state: &SettingsWindowState, cx: &mut Cx<SettingsWindowState>) -> El {
    let os = state
        .accessibility
        .system_preferences(state.fixture, cx.is_reduced_motion());
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    if preferences.reduced_motion {
        cx.reduced_motion(true);
    }
    let mut kit = theme::kit();
    material::configure_kit(&mut kit, preferences);
    let [width, height] = cx
        .layout_size("settings-secondary-root")
        .unwrap_or([960.0, 640.0]);
    let navigation = rune::col()
        .key("settings-toolbar-tabs")
        .role("radiogroup")
        .label("Settings categories")
        .focus_group()
        .w(146.0)
        .h_full()
        .padding(10.0)
        .gap(5.0)
        .border_sides([0.0, 1.0, 0.0, 0.0], theme::divider())
        .children(
            SettingsSection::ALL
                .into_iter()
                .enumerate()
                .map(|(index, section)| {
                    let selected = state.section == section;
                    rune::row()
                        .key(section.key())
                        .role("radio")
                        .label(section.title())
                        .position_in_set(index + 1, SettingsSection::ALL.len())
                        .focusable(true)
                        .focus_selected(selected)
                        .focus_ring(2.0, 1.0, kit.c.border_focus)
                        .w_full()
                        .min_h(36.0)
                        .px(10.0)
                        .center_y()
                        .radius(8.0)
                        .fill(if selected {
                            kit.c.layer_03
                        } else {
                            rune::Color::TRANSPARENT
                        })
                        .hover(kit.c.hover)
                        .on_press_tx(move |state: &mut SettingsWindowState, tx| {
                            state.open_category(section, tx);
                        })
                        .child(
                            rune::text(section.title())
                                .font(kit.ty.small_medium)
                                .color(if selected {
                                    kit.c.std_text
                                } else {
                                    kit.c.text_muted
                                })
                                .a11y_hidden(),
                        )
                }),
        );
    let body = match state.section {
        SettingsSection::General => general(state, &kit, preferences),
        SettingsSection::Appearance => appearance(state, os, &kit, preferences),
        SettingsSection::Workstation => workstation(state, &kit, preferences),
        SettingsSection::Resources => computer(state, &kit, preferences),
        SettingsSection::Applications => rune::col()
            .gap(12.0)
            .child(product_settings(state, Product::Vigil, &kit, preferences))
            .child(product_settings(state, Product::Bbk, &kit, preferences))
            .child(package_settings(state, &kit, preferences)),
    };
    let mut root = rune::col()
        .key("settings-secondary-root")
        .w_full()
        .h_full()
        .fill(theme::hex(theme::BACKGROUND))
        .child(crate::orbit::space_backdrop(
            !preferences.reduced_motion,
            width,
            height,
        ))
        .child(
            rune::col()
                .w_full()
                .padding(20.0)
                .gap(4.0)
                .child(crate::views::task_heading("Settings", &kit).role("heading"))
                .child(hint("Appearance, workstation connection, optional packs and application preferences.", &kit)),
        )
        .child(
            rune::col().grow(1.0).min_h(0.0).px(20.0).pb(20.0).child(
                material::glass(
                    rune::row()
                        .grow(1.0)
                        .min_h(0.0)
                        .radius(12.0)
                        .clip_rounded(12.0)
                        .child(navigation)
                        .child(
                            rune::col()
                                .key("settings-secondary-scroll")
                                .grow(1.0)
                                .min_w(0.0)
                                .h_full()
                                .scroll(ScrollSpec { stick_bottom: false })
                                .child(
                                    rune::col()
                                        .w_full()
                                        .padding(16.0)
                                        .gap(14.0)
                                        .child(crate::views::heading(state.section.title(), &kit).role("heading"))
                                        .child(body),
                                ),
                        ),
                    material::GlassSurface::Chrome,
                    preferences,
                )
                .backdrop_blur(0.0),
            ),
        );
    if preferences.reduced_motion {
        root = root.instant_changes().transition(rune::Transition::none());
    }
    if let Some(draft) = &state.pairing_draft {
        let height = cx
            .layout_size("settings-secondary-root")
            .map_or(290.0, |size| (size[1] - 92.0).clamp(230.0, 440.0));
        let body = pairing_sheet(state, draft, &kit, preferences)
            .h(height)
            .scroll(ScrollSpec {
                stick_bottom: false,
            });
        root = root.children(ui_components::glass_dialog(
            "settings-pairing",
            "Pair Distributed",
            570.0,
            body,
            false,
            SettingsWindowState::close_pairing,
            preferences,
            &kit,
        ));
    }
    root
}

fn copy_report(state: &mut SettingsWindowState, tx: &mut Tx) {
    tx.copy(format!(
        "Fleetworks {}\nPlatform: {} {}\nWorkstation: {}\nConnection: {}\nRegistration: {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        backend_label(&state.snapshot),
        state.snapshot.connection,
        state.snapshot.registration,
    ));
    state.copied = true;
}

fn general(state: &SettingsWindowState, kit: &Kit, preferences: ViewPreferences) -> El {
    let diagnostics = rune::col().gap(8.0).child(toggle_details(
        state.diagnostics_open,
        "Diagnostics",
        kit,
        preferences,
    ));
    let diagnostics = if state.diagnostics_open {
        diagnostics
            .child(
                ActionButton::new(if state.copied {
                    "Copy again"
                } else {
                    "Copy diagnostics"
                })
                .key("settings-copy-diagnostics")
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(copy_report)
                .build(kit, preferences, None)
                .border(0.0, rune::Color::TRANSPARENT)
                .box_shadow(rune::Shadow::default())
                .self_start(),
            )
            .children(state.copied.then(|| {
                hint("Diagnostics copied", kit)
                    .role("status")
                    .live_region(rune::LiveRegion::Polite)
            }))
    } else {
        diagnostics
    };
    card(
        "About",
        rune::col()
            .gap(12.0)
            .child(hint(
                concat!("Fleetworks · Version ", env!("CARGO_PKG_VERSION")),
                kit,
            ))
            .child(hint(
                format!("{} · {}", std::env::consts::OS, std::env::consts::ARCH),
                kit,
            ))
            .child(diagnostics),
        kit,
        preferences,
    )
}

fn package_settings(state: &SettingsWindowState, kit: &Kit, preferences: ViewPreferences) -> El {
    let suite = &state.snapshot.suite;
    let channel = suite.channel.as_deref();
    let description = match channel {
        Some("dev") => "Development previews enabled. Preview builds may be unstable.",
        Some("stable") => "Stable updates. Development previews may be unstable.",
        Some("nightly") => "Nightly updates are isolated from stable and development releases.",
        _ => "Update channel unavailable.",
    };
    let mut rows = rune::col().gap(10.0).child(hint(description, kit));
    if matches!(channel, Some("stable" | "dev")) {
        let enable = channel == Some("stable");
        rows = rows.child(
            ActionButton::new(if enable {
                "Opt in to development previews"
            } else {
                "Use stable updates"
            })
            .key("suite-update-channel")
            .finish(MetalFinish::Gunmetal)
            .disabled(suite.busy || state.folder_open)
            .on_press(move |state: &mut SettingsWindowState| {
                state.send(Command::PackageSetting(PackageChange::Preview(enable)));
            })
            .build(kit, preferences, None)
            .self_start(),
        );
    }
    rows = rows.child(hint("Install location for Vigil and BBK", kit))
        .child(hint(suite.install_root.as_ref().map_or_else(|| "Location unavailable".to_owned(), |p| p.display().to_string()), kit).wrap_anywhere())
        .child(hint("Choose a parent folder before installing optional apps. Venture creates a Fleetworks folder inside it. Saves and history stay in place.", kit))
        .child(ActionButton::new("Choose folder…")
            .key("suite-folder")
            .finish(MetalFinish::Gunmetal)
            .disabled(suite.busy || state.folder_open)
            .on_press_tx(SettingsWindowState::choose_install_folder)
            .build(kit, preferences, None).self_start());
    if state.folder_error {
        rows = rows.child(hint(
            "The system folder picker could not open. Retry choosing a folder.",
            kit,
        ));
    } else if let Some(note) = suite.package_note {
        rows = rows.child(hint(note, kit));
    }
    if !suite.busy && (channel.is_none() || suite.install_root.is_none()) {
        rows = rows.child(action(
            "Reload settings",
            "suite-reload",
            Command::ReloadProducts,
            kit,
            preferences,
        ));
    }
    card(
        "Updates and storage",
        rows.child(action(
            "Manage applications and saves",
            "suite-manage",
            Command::ApplicationLibrary,
            kit,
            preferences,
        )),
        kit,
        preferences,
    )
}

fn product_settings(
    state: &SettingsWindowState,
    product: Product,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let suite = &state.snapshot.suite;
    let mut rows = rune::col().gap(10.0).child(hint(
        if product == Product::Vigil {
            "Defaults only. Confirm scope in Vigil each time you start collection."
        } else {
            "Defaults apply to new games. Saved rules and perspectives stay unchanged."
        },
        kit,
    ));
    for (index, (_, key, label, default)) in crate::venture::OPTIONS
        .into_iter()
        .filter(|(p, _, _, _)| *p == product)
        .enumerate()
    {
        let value = suite.setting(product, key, default);
        let enabled = value.unwrap_or(default);
        rows = rows.child(
            Switch::new(enabled)
                .label(label)
                .disabled(suite.busy || value.is_none())
                .on_toggle(move |state: &mut SettingsWindowState| {
                    state.send(Command::ProductSetting(product, key, !enabled))
                })
                .build(kit)
                .key(format!(
                    "suite-{}-{}",
                    product.name(),
                    if index == 0 { "first" } else { key }
                )),
        );
    }
    if suite.error {
        rows = rows
            .child(hint(
                "Preferences unavailable. Review permissions and retry.",
                kit,
            ))
            .child(action(
                "Retry",
                &format!("suite-{}-retry", product.name()),
                Command::ReloadProducts,
                kit,
                preferences,
            ));
    }
    card(crate::venture::name(product), rows, kit, preferences)
        .key(format!("suite-{}", product.name()))
}

fn appearance(
    state: &SettingsWindowState,
    os: ViewPreferences,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let persisted = state.snapshot.appearance;
    let status = state.snapshot.appearance_status;
    let enabled = matches!(
        status,
        AppearanceStatus::Ready | AppearanceStatus::SaveFailed
    );
    let mut material_selector = SegmentedControl::new(
        &["Glass Canvas", "Opaque"],
        Some(usize::from(persisted.opaque_material)),
    )
    .label("Window material")
    .fit()
    .on_pick(|state: &mut SettingsWindowState, index, _| {
        state.send(Command::Appearance(AppearanceChange::Material(index == 1)))
    });
    if !enabled {
        material_selector = material_selector
            .segment_state(0, rune_kit::State::Disabled)
            .segment_state(1, rune_kit::State::Disabled);
    }
    let controls = material_selector
        .build(&selector_kit(kit))
        .key("settings-appearance-material");
    let motion = Switch::new(persisted.reduced_motion)
        .label("Reduce motion")
        .disabled(!enabled)
        .on_toggle(move |state: &mut SettingsWindowState| {
            state.send(Command::Appearance(AppearanceChange::Motion(
                !persisted.reduced_motion,
            )))
        })
        .build(kit)
        .key("settings-appearance-motion");
    let transparency = Switch::new(persisted.reduced_transparency)
        .label("Reduce transparency")
        .disabled(!enabled)
        .on_toggle(move |state: &mut SettingsWindowState| {
            state.send(Command::Appearance(AppearanceChange::Transparency(
                !persisted.reduced_transparency,
            )))
        })
        .build(kit)
        .key("settings-appearance-transparency");
    card(
        "Appearance",
        rune::col()
            .gap(12.0)
            .child(controls)
            .children(
                os.matte_fallback
                    .then(|| hint("Opaque material is enforced by the environment", kit)),
            )
            .child(motion)
            .children(
                os.reduced_motion
                    .then(|| hint("Reduced motion is enabled by the system", kit)),
            )
            .child(transparency)
            .children(
                os.reduced_transparency
                    .then(|| hint("Reduced transparency is enabled by the system", kit)),
            )
            .children(
                cfg!(target_os = "linux")
                    .then(|| hint("System transparency preference sensing is unavailable", kit)),
            )
            .children(match status {
                AppearanceStatus::Waiting | AppearanceStatus::Loading => {
                    Some(hint("Reading appearance preferences", kit))
                }
                AppearanceStatus::Saving => Some(hint("Saving appearance preferences", kit)),
                AppearanceStatus::ReadFailed => Some(
                    rune::col()
                        .gap(8.0)
                        .child(
                            hint("Protected appearance preferences are unavailable", kit)
                                .role("alert"),
                        )
                        .child(action(
                            "Retry",
                            "settings-appearance-retry",
                            Command::RetryAppearance,
                            kit,
                            preferences,
                        )),
                ),
                AppearanceStatus::SaveFailed => Some(
                    rune::col()
                        .gap(8.0)
                        .child(hint("Appearance preferences could not be saved", kit).role("alert"))
                        .child(action(
                            "Reload preferences",
                            "settings-appearance-retry",
                            Command::RetryAppearance,
                            kit,
                            preferences,
                        )),
                ),
                AppearanceStatus::Ready => None,
            }),
        kit,
        preferences,
    )
}

fn workstation(state: &SettingsWindowState, kit: &Kit, preferences: ViewPreferences) -> El {
    let snapshot = &state.snapshot;
    let details = rune::col()
        .gap(10.0)
        .child(hint(
            format!(
                "{} · {} · {}",
                backend_label(snapshot),
                snapshot.connection,
                snapshot.registration
            ),
            kit,
        ))
        .child(hint(snapshot.health, kit))
        .child(
            rune::row()
                .gap(8.0)
                .flex_wrap()
                .child(
                    ActionButton::new(
                        if snapshot.owns_pairing && snapshot.pairing != PairingStage::Connected {
                            "Open pairing…"
                        } else {
                            "Pair Distributed…"
                        },
                    )
                    .key(PAIR_BUTTON)
                    .disabled(!snapshot.can_pair && !snapshot.owns_pairing)
                    .finish(MetalFinish::Gunmetal)
                    .on_press_tx(SettingsWindowState::open_pairing)
                    .build(kit, preferences, None)
                    .border(0.0, rune::Color::TRANSPARENT)
                    .box_shadow(rune::Shadow::default())
                    .self_start(),
                )
                .children(snapshot.can_register.then(|| {
                    action(
                        "Retry registration",
                        "settings-retry-registration",
                        Command::RetryRegistration,
                        kit,
                        preferences,
                    )
                }))
                .child(action(
                    "Open readiness",
                    "settings-readiness-open",
                    Command::Readiness,
                    kit,
                    preferences,
                )),
        );
    rune::col()
        .gap(16.0)
        .child(card("Connection", details, kit, preferences))
        .child(assistant_settings(state, kit, preferences))
        .child(
            ActionButton::new("Computer settings")
                .key("settings-open-computer")
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(|state: &mut SettingsWindowState, tx| {
                    state.open_category(SettingsSection::Resources, tx);
                })
                .build(kit, preferences, None)
                .self_start(),
        )
}

fn assistant_settings(state: &SettingsWindowState, kit: &Kit, preferences: ViewPreferences) -> El {
    let snapshot = &state.snapshot;
    let control = snapshot
        .inference
        .filter(|_| snapshot.embedded)
        .map(|(enabled, revision)| {
            Switch::new(enabled)
                .label("Assistant")
                .on_toggle(move |state: &mut SettingsWindowState| {
                    state.send(Command::Inference(!enabled, revision))
                })
                .build(kit)
                .key("settings-secondary-assistant-toggle")
        });
    let mut assistant = rune::col()
        .gap(8.0)
        .child(
            rune::row()
                .w_full()
                .center_y()
                .gap(12.0)
                .child(
                    hint(
                        snapshot
                            .assistant
                            .map_or("Assistant status unavailable", AssistantHealth::caption),
                        kit,
                    )
                    .grow(1.0)
                    .min_w(0.0),
                )
                .children(control),
        )
        .child(
            toggle_details(state.diagnostics_open, "Diagnostics", kit, preferences).self_start(),
        );
    if state.diagnostics_open {
        assistant = assistant
            .children(
                snapshot
                    .assistant
                    .and_then(AssistantHealth::diagnostics)
                    .map(|detail| hint(detail, kit)),
            )
            .child(hint(
                if snapshot.embedded_unavailable {
                    "Transport · Offline"
                } else if snapshot.embedded {
                    "Transport · Private IPC"
                } else {
                    "Transport · Distributed gateway"
                },
                kit,
            ))
            .children(
                snapshot
                    .runtime_diagnostics
                    .iter()
                    .map(|entry| hint(entry.as_str(), kit)),
            );
    }
    card("Assistant & Runtime", assistant, kit, preferences).key("settings-secondary-assistant")
}

fn computer(state: &SettingsWindowState, kit: &Kit, preferences: ViewPreferences) -> El {
    rune::col()
        .gap(16.0)
        .child(assistant_settings(state, kit, preferences))
        .child(
            card(
                "Computer resources",
                resources(&state.snapshot, kit, preferences),
                kit,
                preferences,
            )
            .key("settings-secondary-resources"),
        )
        .child(
            card(
                "Adaptive review",
                hint(fleetworks_contracts::adaptive::shadow_inventory(), kit)
                    .wrap_anywhere()
                    .role("status"),
                kit,
                preferences,
            )
            .key("settings-adaptive-review"),
        )
        .children(state.snapshot.optional_packs.then(|| {
            action(
                "Review packs",
                "settings-review-packs",
                Command::ReviewWorkstationPacks,
                kit,
                preferences,
            )
        }))
}

fn resources(snapshot: &Snapshot, kit: &Kit, preferences: ViewPreferences) -> El {
    if snapshot.embedded_unavailable {
        return hint(crate::startup::EMBEDDED_UNAVAILABLE, kit);
    }
    if !snapshot.embedded {
        return hint("Distributed capacity is operator-managed", kit);
    }
    let labels = ResourcePreset::ALL.map(|preset| format!("{}%", preset.percent()));
    let mut body = rune::col()
        .gap(12.0)
        .child(hint(snapshot.resources_status, kit).role("status"));
    for resource in Resource::ALL {
        let desired = snapshot.resources.map(|saved| resource.selected(saved));
        let effective = snapshot
            .live_resources
            .as_ref()
            .map(|live| resource.selected(live.effective));
        let selected = desired.and_then(|desired| {
            ResourcePreset::ALL
                .iter()
                .position(|preset| *preset == desired)
        });
        let mut presets = SegmentedControl::new(&labels, selected)
            .fit()
            .label(resource.label())
            .on_pick(move |state: &mut SettingsWindowState, index, _| {
                if let Some(preset) = ResourcePreset::ALL.get(index).copied() {
                    state.send(Command::Resource(resource, preset));
                }
            });
        if snapshot.resources_saving || snapshot.resources.is_none() {
            for index in 0..ResourcePreset::ALL.len() {
                presets = presets.segment_state(index, rune_kit::State::Disabled);
            }
        }
        body = body.child(
            rune::col()
                .gap(5.0)
                .pt(5.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], theme::divider())
                .child(
                    rune::row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(hint(resource.label(), kit).grow(1.0).min_w(0.0))
                        .child(presets.build(&selector_kit(kit)).key(resource.key())),
                )
                .children(
                    effective
                        .filter(|preset| Some(*preset) != desired)
                        .map(|preset| hint(format!("In use {}%", preset.percent()), kit)),
                ),
        );
    }
    if snapshot.resources_error {
        body = body
            .child(hint("Resource preferences could not be read or saved", kit).role("alert"))
            .child(action(
                "Retry",
                "settings-resources-retry",
                Command::RetryResources,
                kit,
                preferences,
            ));
    }
    if let Some(live) = &snapshot.live_resources {
        body = body
            .child(hint(
                format!(
                    "Current job allowance · {}",
                    crate::resource_settings::resource_amounts(live.effective_capacity.capacity)
                ),
                kit,
            ))
            .child(hint(
                format!(
                    "Reserved for jobs · {}",
                    crate::resource_settings::resource_amounts(live.committed)
                ),
                kit,
            ));
    }
    body
}

fn pairing_sheet(
    state: &SettingsWindowState,
    draft: &PairingDraft,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let snapshot = &state.snapshot;
    let terminal_failure = draft.submitted && matches!(snapshot.pairing, PairingStage::Failed(_));
    let editing = !draft.submitted && !snapshot.switch_pending;
    let stage = if draft.submitted {
        2
    } else {
        usize::from(Client::canonical_origin(&draft.origin.text).is_ok())
    };
    let steps = rune::row().gap(8.0).flex_wrap().children(
        ["1. Origin", "2. Key storage", "3. Approval"]
            .into_iter()
            .enumerate()
            .map(|(index, label)| {
                ui_components::status_pill(
                    label,
                    None,
                    if index == stage {
                        theme::StatusTone::Cyan
                    } else {
                        theme::StatusTone::Neutral
                    },
                    kit,
                )
                .description(if index == stage { "Current step" } else { "" })
            }),
    );
    let mut body = rune::col().w_full().padding(16.0).gap(12.0).child(steps);
    if editing {
        body = body.child(
            TextInput::new(&draft.origin)
                .label("Gateway URL")
                .placeholder("https://gateway.example.test")
                .width(None)
                .on_edit(|state: &mut SettingsWindowState| {
                    &mut state
                        .pairing_draft
                        .as_mut()
                        .expect("origin field belongs to the pairing sheet")
                        .origin
                })
                .on_change(|state: &mut SettingsWindowState, _| {
                    if let Some(draft) = &mut state.pairing_draft {
                        draft.error = None;
                        draft.confirm_switch = false;
                        draft.storage = CredentialStorage::SystemKeyring;
                    }
                })
                .build(kit)
                .key("settings-pair-origin"),
        );
    } else {
        body = body.child(hint(format!("Gateway · {}", draft.origin.text), kit));
    }
    let recovery_available = editing
        && Client::canonical_origin(&draft.origin.text)
            .ok()
            .is_some_and(|origin| snapshot.recovery_origin.as_ref() == Some(&origin));
    let storage = match draft.storage {
        CredentialStorage::SessionOnly => "Use this session only · memory only",
        _ => "System keyring · default",
    };
    body = body.child(hint(storage, kit));
    if recovery_available {
        let session_only = draft.storage == CredentialStorage::SessionOnly;
        body = body.child(
            Switch::new(session_only)
                .label("Use this session only")
                .on_toggle(move |state: &mut SettingsWindowState| {
                    if let Some(draft) = &mut state.pairing_draft {
                        draft.storage = if session_only {
                            CredentialStorage::SystemKeyring
                        } else {
                            CredentialStorage::SessionOnly
                        };
                    }
                })
                .build(kit)
                .key("settings-pair-session-only"),
        );
    }
    let (gateway, detail) = gateway_status(snapshot, draft);
    body = body
        .child(
            hint(format!("Gateway request · {gateway}"), kit)
                .key("settings-pairing-status")
                .role("status")
                .focusable(true)
                .tab_index(-1)
                .live_region(rune::LiveRegion::Polite),
        )
        .children(detail.map(|detail| hint(detail, kit)))
        .children(draft.error.map(|error| hint(error, kit).role("alert")));
    if draft.submitted && !snapshot.pairing_paused {
        if let PairingStage::Waiting(challenge) = &snapshot.pairing {
            let origin = draft.origin.text.clone();
            let request = challenge.pairing_id.clone();
            let scope = snapshot.scope.clone();
            let copy = ActionButton::new("Copy code")
                .key("settings-pairing-copy-code")
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(move |state: &mut SettingsWindowState, tx| {
                    if state.snapshot.scope != scope
                        || state.snapshot.pairing_paused
                        || !state
                            .pairing_draft
                            .as_ref()
                            .is_some_and(|draft| draft.submitted && draft.origin.text == origin)
                    {
                        return;
                    }
                    if let PairingStage::Waiting(current) = &state.snapshot.pairing {
                        if current.pairing_id == request {
                            tx.copy(current.approval_code.clone());
                        }
                    }
                })
                .build(kit, preferences, None);
            body = body
                .child(
                    crate::views::heading("Request approval from your operator", kit)
                        .role("heading"),
                )
                .child(crate::views::pairing_approval_card(
                    &challenge.approval_code,
                    &challenge.pairing_id,
                    copy,
                    preferences,
                    kit,
                ))
                .child(hint(
                    "Compare the gateway and code with your operator before approval.",
                    kit,
                ))
                .children(
                    i64::try_from(challenge.expires_at_ms)
                        .ok()
                        .and_then(chrono::DateTime::from_timestamp_millis)
                        .map(|expiry| {
                            hint(
                                format!("Expires · {} UTC", expiry.format("%Y-%m-%d %H:%M")),
                                kit,
                            )
                        }),
                );
        }
    }
    if draft.confirm_switch && editing {
        if snapshot.embedded_active {
            body = body.child(hint(
                "Request pairing will first stop the Embedded companion.",
                kit,
            ));
        }
        if snapshot.unsaved_edits {
            body = body.child(hint(
                "Unsaved workstation edits will be discarded when you switch.",
                kit,
            ));
        }
    }
    let mut actions = rune::row().gap(8.0).flex_wrap().child(
        ActionButton::new(if draft.submitted { "Close" } else { "Cancel" })
            .key("settings-pairing-cancel")
            .finish(MetalFinish::Gunmetal)
            .on_press_tx(SettingsWindowState::close_pairing)
            .build(kit, preferences, None),
    );
    if editing {
        actions = actions.child(
            ActionButton::new(if draft.confirm_switch {
                "Confirm and request pairing"
            } else {
                "Request pairing"
            })
            .key(if draft.confirm_switch {
                "settings-pairing-confirm"
            } else {
                "settings-pairing-request"
            })
            .disabled(!snapshot.can_pair)
            .finish(MetalFinish::GoldCta)
            .on_press_tx(SettingsWindowState::request_pairing)
            .build(kit, preferences, None),
        );
    } else if terminal_failure {
        actions = actions.child(
            ActionButton::new("Edit and retry")
                .key("settings-pairing-retry")
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(|state: &mut SettingsWindowState, tx| {
                    state.pairing_draft =
                        Some(PairingDraft::new(&state.snapshot.pair_origin, false));
                    tx.focus(PAIR_ORIGIN, tx.by_keys() || tx.focus_visible());
                })
                .build(kit, preferences, None),
        );
    }
    body.child(actions)
}

fn gateway_status(
    snapshot: &Snapshot,
    draft: &PairingDraft,
) -> (&'static str, Option<&'static str>) {
    if !draft.submitted {
        return ("Not requested", None);
    }
    if snapshot.switch_pending {
        return (
            "Not requested",
            Some("Stopping Embedded before requesting pairing."),
        );
    }
    if snapshot.pairing_paused {
        return (
            "Approval check paused",
            Some("Return to this sheet to resume the matching request."),
        );
    }
    if !snapshot.owns_pairing {
        return ("Preparing request", None);
    }
    match snapshot.pairing {
        PairingStage::Idle => ("Not requested", None),
        PairingStage::Working(_) => ("Requesting", None),
        PairingStage::Waiting(_) => ("Pending approval", None),
        PairingStage::Failed(PairingFailure::Denied) => {
            ("Denied", Some(PairingFailure::Denied.message()))
        }
        PairingStage::Failed(PairingFailure::Expired) => {
            ("Expired", Some(PairingFailure::Expired.message()))
        }
        PairingStage::Failed(error) => ("Failed", Some(error.message())),
        PairingStage::Connected => ("Connected", None),
    }
}

fn backend_label(snapshot: &Snapshot) -> &'static str {
    if snapshot.embedded_unavailable {
        "Offline"
    } else if snapshot.embedded {
        "Embedded"
    } else {
        "Distributed"
    }
}

fn hint(text: impl Into<String>, kit: &Kit) -> El {
    rune::text(text.into())
        .min_w(0.0)
        .font(kit.ty.small)
        .color(kit.c.text_base)
        .wrap_anywhere()
}

// Selection uses a tinted fill. Focus rings still use the system focus color.
fn selector_kit(kit: &Kit) -> Kit {
    let mut selector = kit.clone();
    selector.c.border_base = rune::Color::TRANSPARENT;
    selector.c.border_strong = rune::Color::TRANSPARENT;
    selector.c.bg_base = theme::hex(theme::SELECTION_SURFACE);
    selector
}

fn card(title: &str, body: El, kit: &Kit, preferences: ViewPreferences) -> El {
    material::glass_panel(
        rune::col()
            .w_full()
            .min_w(0.0)
            .padding(14.0)
            .gap(12.0)
            .radius(8.0)
            .child(
                rune::text(title)
                    .role("heading")
                    .font(kit.ty.ui_medium)
                    .color(kit.c.text_base)
                    .wrap(),
            )
            .child(body),
        preferences,
    )
}

fn toggle_details(expanded: bool, label: &str, kit: &Kit, preferences: ViewPreferences) -> El {
    ActionButton::new(if expanded {
        format!("Hide {label}")
    } else {
        format!("{label} ▸")
    })
    .key("settings-secondary-diagnostics")
    .finish(MetalFinish::Gunmetal)
    .on_press(|state: &mut SettingsWindowState| state.diagnostics_open = !state.diagnostics_open)
    .build(kit, preferences, None)
    .border(0.0, rune::Color::TRANSPARENT)
    .box_shadow(rune::Shadow::default())
    .self_start()
    .expanded(expanded)
}

fn action(label: &str, key: &str, command: Command, kit: &Kit, preferences: ViewPreferences) -> El {
    ActionButton::new(label)
        .key(key)
        .finish(MetalFinish::Gunmetal)
        .on_press(move |state: &mut SettingsWindowState| state.send(command.clone()))
        .build(kit, preferences, None)
        .border(0.0, rune::Color::TRANSPARENT)
        .box_shadow(rune::Shadow::default())
        .self_start()
}

#[cfg(test)]
mod tests {
    use rune::Env;
    use rune::Key;
    use rune::KeyEvent;
    use rune::Mods;
    use rune::Runtime;

    use super::*;

    #[test]
    fn package_settings_offer_preview_only_outside_nightly() {
        for (channel, label) in [
            ("stable", Some("Opt in to development previews")),
            ("dev", Some("Use stable updates")),
            ("nightly", None),
        ] {
            let mut state = SettingsWindowState {
                section: SettingsSection::Applications,
                fixture: true,
                ..Default::default()
            };
            state.snapshot.suite.channel = Some(channel.to_owned());
            state.snapshot.suite.install_root = Some("/fixture/Fleetworks".into());
            let mut runtime = Runtime::new(state, view, (640.0, 480.0), Env::new(true, 1.0));
            runtime.set_system_reduced_motion(true);
            runtime.frame(0.0);
            runtime.update(|_, tx| tx.scroll_into_view("suite-folder"));
            runtime.frame(0.1);
            let (x, y) = runtime.find("suite-folder").expect("install folder");
            assert!(x > 0.0 && x < 640.0 && y > 0.0 && y < 480.0);
            assert_eq!(
                runtime.find("suite-update-channel").is_some(),
                label.is_some()
            );
            if let Some(label) = label {
                assert!(runtime.accessibility_json().to_string().contains(label));
            }
        }
    }

    #[test]
    fn computer_diagnostics_explain_the_linux_sandbox_requirement() {
        use fleetworks_contracts::chat::QaAvailabilityReason;
        let mut state = SettingsWindowState::default();
        settings_fixture(&mut state, SettingsSection::Resources);
        state.snapshot.assistant = Some(AssistantHealth::Failed(
            QaAvailabilityReason::SandboxUnsupported,
        ));
        state.diagnostics_open = true;
        let mut runtime = Runtime::new(state, view, (640.0, 480.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        let text = runtime.accessibility_json().to_string();
        assert!(text.contains("Landlock ABI 3"));
        assert!(text.contains("connect to a workstation"));
    }

    #[test]
    fn appearance_and_computer_are_separate_settings_categories() {
        let mut state = SettingsWindowState::default();
        settings_fixture(&mut state, SettingsSection::General);
        state.snapshot.assistant = Some(AssistantHealth::Ready);
        state.snapshot.inference = Some((true, 1));
        let mut runtime = Runtime::new(state, view, (640.0, 480.0), Env::new(true, 1.0));
        runtime.frame(0.0);
        assert!(runtime.find("settings-appearance-material").is_none());
        let (x, y) = runtime.find(SettingsSection::Appearance.key()).unwrap();
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.1);
        assert!(runtime.find("settings-appearance-motion").is_some());
        assert!(runtime.find("settings-appearance-transparency").is_some());

        let (x, y) = runtime.find(SettingsSection::Resources.key()).unwrap();
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(0.1);
        assert!(runtime
            .find("settings-secondary-assistant-toggle")
            .is_some());
        assert!(runtime.find("settings-review-packs").is_some());
        for resource in Resource::ALL {
            assert!(
                runtime.find(resource.key()).is_some(),
                "{}",
                resource.label()
            );
        }
    }

    #[test]
    fn compact_secondary_window_opens_and_dismisses_local_pairing_draft() {
        let state = SettingsWindowState {
            section: SettingsSection::Workstation,
            fixture: true,
            snapshot: Snapshot {
                embedded: true,
                embedded_active: true,
                can_pair: true,
                connection: "Connected",
                pair_origin: "https://gateway.example.test".into(),
                ..Snapshot::default()
            },
            ..SettingsWindowState::default()
        };
        let mut runtime = Runtime::new(
            state,
            view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.set_system_reduced_motion(true);
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        assert!(runtime.find("settings-toolbar-tabs").is_some());
        let (x, y) = runtime
            .find(PAIR_BUTTON)
            .expect("Workstation pairing button");
        assert!(x < 640.0 && y < 480.0);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(2.0 / 60.0);
        assert!(runtime.find("settings-pairing-dialog").is_some());
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Not requested"));
        assert_eq!(runtime.state.snapshot.connection, "Connected");
        let draft = runtime
            .state
            .pairing_draft
            .as_ref()
            .expect("local draft only");
        assert_eq!(draft.storage, CredentialStorage::SystemKeyring);
        assert!(!draft.submitted);

        runtime.update(|state, tx| state.request_pairing(tx));
        assert!(runtime.state.pairing_draft.as_ref().unwrap().confirm_switch);
        assert!(!runtime.state.pairing_draft.as_ref().unwrap().submitted);
        runtime.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        runtime.frame(3.0 / 60.0);
        assert!(runtime.state.pairing_draft.is_none());
        assert_eq!(runtime.state.snapshot.connection, "Connected");
    }

    #[test]
    fn gateway_labels_follow_submitted_attempt_and_storage_failure() {
        let mut draft = PairingDraft::new("https://gateway.example.test", false);
        let mut snapshot = Snapshot {
            owns_pairing: true,
            pairing: PairingStage::Waiting(fleetworks_contracts::pairing::PairingChallenge {
                pairing_id: "pairing-test".into(),
                approval_code: "approval-test".into(),
                expires_at_ms: 1234,
                poll_after_ms: 1000,
            }),
            ..Snapshot::default()
        };
        assert_eq!(gateway_status(&snapshot, &draft).0, "Not requested");
        draft.submitted = true;
        assert_eq!(gateway_status(&snapshot, &draft).0, "Pending approval");
        snapshot.pairing = PairingStage::Failed(PairingFailure::KeychainUnavailable);
        assert_eq!(gateway_status(&snapshot, &draft).0, "Failed");
        assert!(session_recovery_allowed(&snapshot.pairing));
        snapshot.pairing = PairingStage::Failed(PairingFailure::Expired);
        assert_eq!(gateway_status(&snapshot, &draft).0, "Expired");
        assert!(!session_recovery_allowed(&snapshot.pairing));
    }

    #[test]
    fn stale_settings_command_cannot_switch_workstation() {
        let mut state = State::fixture();
        state.settings_open = true;
        state.backend_kind = BackendKind::Local;
        state.settings_window.sheet_open = true;
        let stale = state.settings_scope();
        state.connection.epoch += 1;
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
            state.apply_settings_command(
                stale,
                Command::Pair {
                    origin: "https://gateway.example.test".into(),
                    storage: CredentialStorage::SystemKeyring,
                    confirmed: true,
                },
                tx,
            )
        });
        assert!(runtime.state.is_local_backend());
        assert!(runtime.state.settings_window.switch_error.is_some());
        assert_eq!(runtime.state.pairing.stage, PairingStage::Idle);
    }

    #[test]
    fn secondary_settings_does_not_make_main_inbox_modal_inaccessible() {
        let mut app = App::new(crate::app::spec());
        let mut state = crate::tests::registered_fixture();
        state.settings_window = install(&mut app);
        state.settings_open = true;
        state.open_inbox_from("inbox-toggle");
        assert!(!state.settings_modal_open());
        assert!(state.inbox_modal_visible());
    }
}
