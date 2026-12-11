//! Shared production state and shell; all boundary results are revision fenced.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fleetworks_contracts::ipc::IpcEvent;
use fleetworks_contracts::ipc::ShutdownAck;
use fleetworks_contracts::readiness::ReadinessCheckId;
use fleetworks_contracts::readiness::ReadinessState;
use fleetworks_contracts::readiness::WorkstationReadiness;
use fleetworks_contracts::search::ActorSearchQuery;
use fleetworks_contracts::Client;
use fleetworks_workstation::native::canonical_local_origin;
use fleetworks_workstation::native::BackendKind;
use fleetworks_workstation::native::DEFAULT_LOCAL_ORIGIN;
use fleetworks_workstation::native::LOCAL_BACKEND_DIR;
use rune::AppSpec;
use rune::Cx;
use rune::El;
use rune::Key;
use rune::KeyEvent;
use rune::Live;
use rune::Spring;
use rune::SpringPair;
use rune::TextEdit;
use rune::Transition;
use rune::Tx;
use rune_kit::shell;
use rune_kit::shell::PaneState;
use rune_kit::shell::RowStatus;
use rune_kit::shell::Sidebar;
use rune_kit::shell::SidebarRow;
use rune_kit::shell::SplitView;
use rune_kit::shell::Toolbar;
use rune_kit::shell::TOOLBAR_HEIGHT;
use rune_kit::Button;
use rune_kit::ButtonVariant;
use rune_kit::ControlSize;
use rune_kit::IconButton;
use rune_kit::IconButtonVariant;

use crate::accessibility::Accessibility;
use crate::accessibility::ViewPreferences;
use crate::backend::Backend;
use crate::backend::ReadKind;
use crate::brain::Brain;
use crate::configuration::Configuration;
use crate::configuration::ConfigurationAction;
use crate::connection::Connected;
use crate::connection::Connection;
use crate::connection::ConnectionStatus;
use crate::connection::GatewayEffects;
use crate::connection::RequestTask;
use crate::connection_profiles::ConnectionProfiles;
use crate::connection_profiles::ProfileAction;
use crate::icons;
use crate::job_actions::JobAction;
use crate::job_actions::JobActions;
use crate::jobs_query::JobsQueryState;
use crate::local_backend::LocalBackendProcess;
use crate::local_backend::LocalBackendState;
use crate::local_backend::LocalJobProgress;
use crate::logs::ActivityTab;
use crate::logs::LogAction;
use crate::logs::LogState;
use crate::maintenance::Maintenance;
use crate::material;
use crate::material::GlassSurface;
use crate::rebind::Rebind;
use crate::registration::Registration;
use crate::search_catalog::ActorCatalog;
use crate::submission::SubmissionKind;
use crate::submission::Submissions;
use crate::theme;
use crate::theme::StatusTone;
use crate::transfer::Transfer;
use crate::transfer::TransferAction;
use crate::ui_components;
use crate::views;
use crate::workspaces::WorkspaceCommand;
use crate::workspaces::Workspaces;
use fleetworks_contracts::readiness::DatasetKind;
use fleetworks_contracts::readiness::MaintenanceOperation;

/// All native pages. Backend resources and local activity have distinct ownership.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Page {
    Seed,
    Brain,
    Tools,
    Vault,
    Models,
    Profile,
    #[default]
    Workstation,
    Workspaces,
    Jobs,
    /// Installed apps (BBK first). Listed in navigation only when the backend serves apps.
    Apps,
}

impl Page {
    pub const ALL: [Self; 6] = [
        Self::Seed,
        Self::Brain,
        Self::Vault,
        Self::Models,
        Self::Tools,
        Self::Jobs,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Seed => "Actor Maintenance",
            Self::Brain => "Data",
            Self::Tools => "Tools",
            Self::Vault => "Vault",
            Self::Models => "Roles",
            Self::Profile => "Profile",
            Self::Workstation => "Workstation Status",
            Self::Workspaces => "Workspaces",
            Self::Jobs => "Jobs",
            Self::Apps => "Apps",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Seed => "seed",
            Self::Brain => "brain",
            Self::Tools => "tools",
            Self::Vault => "vault",
            Self::Models => "models",
            Self::Profile => "profile",
            Self::Workstation => "workstation",
            Self::Workspaces => "workspaces",
            Self::Jobs => "jobs",
            Self::Apps => "apps",
        }
    }

    /// Crisp 16px vector icon matching this destination.
    pub fn icon(self) -> &'static rune::Icon {
        match self {
            Self::Seed => &icons::SEED,
            Self::Brain => &icons::DATA,
            Self::Tools => &icons::TOOLS,
            Self::Vault => &icons::VAULT,
            Self::Models => &icons::ROLES,
            Self::Profile | Self::Workstation | Self::Workspaces => &icons::WORKSTATION,
            Self::Jobs => &icons::JOBS,
            Self::Apps => &icons::APPS,
        }
    }

    fn shortcut(self) -> Option<char> {
        match self {
            Self::Seed => Some('1'),
            Self::Brain => Some('2'),
            Self::Tools => Some('3'),
            Self::Models => Some('4'),
            Self::Jobs => Some('5'),
            Self::Vault => Some('6'),
            Self::Apps => Some('7'),
            Self::Profile | Self::Workstation | Self::Workspaces => None,
        }
    }

    fn shortcut_hint(self) -> String {
        let modifier = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl+"
        };
        self.shortcut()
            .map_or_else(String::new, |digit| format!("{modifier}{digit}"))
    }

    pub fn is_backend(self) -> bool {
        matches!(
            self,
            Self::Seed | Self::Brain | Self::Tools | Self::Vault | Self::Models | Self::Profile
        )
    }
}

/// Primary destinations in navigation order: [`Page::ALL`], then Apps when the backend serves them.
pub(crate) fn destinations(state: &State) -> Vec<Page> {
    let mut pages: Vec<Page> = Page::ALL
        .into_iter()
        .filter(|page| *page != Page::Seed)
        .collect();
    if state.apps_supported() {
        pages.push(Page::Apps);
    }
    pages
}

/// Active progressive disclosure stage on `Actor Maintenance`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SeedStage {
    #[default]
    Seed,
    Maintenance,
}

/// Active dossier tab on `Search`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DossierFacet {
    #[default]
    Overview,
    Associations,
}

#[derive(Clone, Debug, Default)]
pub enum Load<T> {
    #[default]
    Idle,
    Pending,
    Loading,
    Ready(T),
    Failed(String),
}

/// Observable boundary intent for deterministic fixtures; contains no credential values.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Intent {
    Connect,
    SwitchBackendKind(BackendKind),
    StopLocalBackend,
    PairingConnect,
    PairingRestart,
    PairingSessionOnly,
    Readiness,
    Search { query: String },
    BrowseActors,
    Dossier { actor_id: String },
    Workspace(WorkspaceCommand),
    Interfaces,
    Register,
    OpenIntel,
    ReconcileRegistration { request_id: String },
    RebindWorkspace { name: String, ip: String },
    ReconcileRebind { request_id: String },
    BackendRead { kind: ReadKind },
    ChooseDataset { kind: DatasetKind },
    DownloadGithubDataset { kind: DatasetKind },
    UploadDataset { kind: DatasetKind },
    Datasets,
    Maintenance { operation: MaintenanceOperation },
    MaintenanceJobStatus { job_id: String },
    Configuration { action: ConfigurationAction },
    PrepareProfileImport,
    ProfileTransfer { action: TransferAction },
    CopyWorkspacePath { name: String },
    SubmitInteractive { kind: SubmissionKind },
    PostInteractive { kind: SubmissionKind },
    VerifyInteractive { kind: SubmissionKind },
    InteractiveToolResult,
    ResolveInteractive { kind: SubmissionKind },
    PrepareJobAction { action: JobAction },
    PostJobAction { action: JobAction },
    ConnectionProfile { action: ProfileAction },
    ConnectionCredentialSelected,
    ChooseConnectionCredential,
    OperationalLogs { action: LogAction },
    CopyLogSummaries,
    SaveLogExport { partial: bool },
}

/// One state owns navigation, context, client and asynchronous request guards.
pub struct State {
    pub accessibility: Accessibility,
    /// Cold-launch splash and connection choice. Finished by default so fixtures skip it.
    pub startup: crate::startup::Startup,
    /// Contextual Assistant dock. It sends nothing until a typed chat capability exists.
    pub assistant: crate::assistant::Assistant,
    /// Fixture only: draw the component catalog in place of the page.
    pub(crate) fixture_catalog: bool,
    pub(crate) fixture_bundled_csv: bool,
    /// Observed job, readiness and connection transitions for this authority.
    pub inbox: crate::inbox::Inbox,
    pub(crate) inbox_qa: crate::inbox_qa::InboxQa,
    /// Installed apps and the BBK game.
    pub(crate) bbk: crate::bbk::BbkState,
    pub(crate) analysis: crate::analysis::AnalysisState,
    pub(crate) data_catalog: crate::data_catalog::DataCatalog,
    /// Cmd/Ctrl+K command panel over a fixed list of known actions.
    pub commands: crate::command_panel::CommandPanel,
    pub page: Page,
    pub setup_gateway: bool,
    pub backend_kind: BackendKind,
    pub local_backend: LocalBackendState,
    pub(crate) settings_open: bool,
    pub(crate) settings_section: crate::workstation_settings::SettingsSection,
    pub(crate) resource_settings: crate::resource_settings::ResourceSettings,
    pub tool_key_dialog: bool,
    pub tool_search: TextEdit,
    pub vault_search: TextEdit,
    pub setup_advanced_open: bool,
    pub(crate) workstation_menu: Option<crate::views::WorkstationMenu>,
    pub(crate) stop_embedded_confirmation: Option<u64>,
    pub(crate) workstation_status: crate::workstation_status::WorkstationStatus,
    pub(crate) workstation_activity: crate::workstation_activity::ActivityState,
    pub workstation_status_checks_open: bool,
    // Close on a readiness transition so a manual expansion survives healthy refreshes.
    pub(crate) workstation_status_checks_were_ready: bool,
    pub seed_stage: SeedStage,
    pub models_provider_dialog: bool,
    pub models_role_dialog: bool,
    pub brain_facet: DossierFacet,
    pub selected_readiness: Option<String>,
    pub(crate) expanded_readiness: BTreeSet<ReadinessCheckId>,
    pub confirm_maintenance_dialog: bool,
    pub pointer_offset: Live<[f32; 2]>,
    pub shadow_offset: Live<[f32; 2]>,
    pub host_metrics: Load<crate::workstation_dashboard::HostMetrics>,
    pub(crate) host_metrics_request: Option<RequestTask>,
    /// UI clock reading when `host_metrics` last succeeded.
    pub(crate) host_metrics_observed_at: Option<f64>,
    /// Set when a refresh failed after a success. Cleared by the next success.
    pub(crate) host_metrics_error: Option<String>,
    pub sidebar: PaneState,
    pub connection: Connection,
    pub pairing: crate::pairing::Pairing,
    pub connection_profiles: ConnectionProfiles,
    pub brain: Brain,
    pub(crate) actor_catalog_open: bool,
    pub(crate) actor_catalog: ActorCatalog,
    pub backend: Backend,
    pub maintenance: Maintenance,
    pub configuration: Configuration,
    pub transfer: Transfer,
    pub submissions: Submissions,
    pub job_actions: JobActions,
    pub scoped_logs: LogState,
    pub scoped_jobs: JobsQueryState,
    pub activity_tab: ActivityTab,
    pub readiness: Load<WorkstationReadiness>,
    pub readiness_received_at: Option<f64>,
    /// The last refresh failed while earlier same-scope checks are still shown as stale.
    pub readiness_error: Option<String>,
    pub(crate) clock: f64,
    pub(crate) reveal: Option<String>,
    pub selected_workspace: Option<PathBuf>,
    pub workspaces: Workspaces,
    pub registration: Registration,
    pub rebind: Rebind,
    pub(crate) origin_revision: u64,
    pub fixture: bool,
    pub intents: Vec<Intent>,
    /// Injected only by developer/test callers; the production executable has no fixture flag.
    pub fixture_effect: Option<fn(&mut State, &Intent)>,
    pub(crate) services: Option<Arc<GatewayEffects>>,
    pub(crate) client: Option<Client>,
    connection_request: Option<RequestTask>,
    local_shutdown_request: Option<RequestTask>,
    readiness_request: Option<RequestTask>,
    pub(crate) search_request: Option<RequestTask>,
    pub(crate) dossier_request: Option<RequestTask>,
    pub(crate) readiness_revision: u64,
    pub(crate) readiness_refresh_at: f64,
    pub(crate) maintenance_jobs_refresh_at: f64,
    pub(crate) jobs_refresh_at: f64,
    pub(crate) jobs_discovery_at: f64,
    pub(crate) host_metrics_revision: u64,
    pub(crate) host_metrics_refresh_at: f64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            accessibility: Accessibility::default(),
            startup: crate::startup::Startup::default(),
            assistant: crate::assistant::Assistant::default(),
            fixture_catalog: false,
            inbox: crate::inbox::Inbox::default(),
            inbox_qa: crate::inbox_qa::InboxQa::default(),
            bbk: crate::bbk::BbkState::default(),
            analysis: crate::analysis::AnalysisState::default(),
            data_catalog: Default::default(),
            commands: crate::command_panel::CommandPanel::default(),
            page: Page::Workstation,
            setup_gateway: false,
            backend_kind: BackendKind::Remote,
            local_backend: LocalBackendState::default(),
            settings_open: false,
            settings_section: Default::default(),
            resource_settings: Default::default(),
            tool_key_dialog: false,
            tool_search: TextEdit::new(""),
            vault_search: TextEdit::new(""),
            setup_advanced_open: false,
            workstation_menu: None,
            stop_embedded_confirmation: None,
            workstation_status: Default::default(),
            workstation_activity: Default::default(),
            workstation_status_checks_open: true,
            workstation_status_checks_were_ready: false,
            seed_stage: SeedStage::Seed,
            models_provider_dialog: false,
            models_role_dialog: false,
            brain_facet: DossierFacet::Overview,
            selected_readiness: None,
            expanded_readiness: BTreeSet::new(),
            confirm_maintenance_dialog: false,
            pointer_offset: Live::new([0.0, 0.0]),
            shadow_offset: Live::new([0.0, 0.0]),
            host_metrics: Load::Idle,
            host_metrics_request: None,
            host_metrics_observed_at: None,
            host_metrics_error: None,
            sidebar: PaneState::new(188.0).range(176.0, 340.0),
            connection: Connection::default(),
            pairing: crate::pairing::Pairing::default(),
            connection_profiles: ConnectionProfiles::initial(),
            brain: Brain::default(),
            actor_catalog_open: false,
            actor_catalog: ActorCatalog::default(),
            backend: Backend::default(),
            maintenance: Maintenance::default(),
            configuration: Configuration::default(),
            transfer: Transfer::default(),
            submissions: Submissions::default(),
            job_actions: JobActions::default(),
            scoped_logs: LogState::default(),
            scoped_jobs: JobsQueryState::default(),
            activity_tab: ActivityTab::Jobs,
            readiness: Load::Idle,
            readiness_received_at: None,
            readiness_error: None,
            clock: 0.0,
            reveal: None,
            selected_workspace: None,
            workspaces: Workspaces::default(),
            registration: Registration::default(),
            rebind: Rebind::default(),
            origin_revision: 0,
            fixture: false,
            fixture_bundled_csv: false,
            intents: Vec::new(),
            fixture_effect: None,
            services: None,
            client: None,
            connection_request: None,
            local_shutdown_request: None,
            readiness_request: None,
            search_request: None,
            dossier_request: None,
            readiness_revision: 0,
            readiness_refresh_at: 0.0,
            maintenance_jobs_refresh_at: 0.0,
            jobs_refresh_at: 0.0,
            jobs_discovery_at: 0.0,
            host_metrics_revision: 0,
            host_metrics_refresh_at: 0.0,
        }
    }
}

impl State {
    /// Local confirmation fence, separate from every server context revision.
    pub fn origin_revision(&self) -> u64 {
        self.origin_revision
    }

    pub(crate) fn reveal_control(&mut self, key: &str) {
        self.reveal = Some(key.to_owned());
    }

    pub(crate) fn shell_focus_anchor(&self) -> &'static str {
        if self.sidebar.is_open() {
            "open-workstation-settings"
        } else if self.inbox_available() {
            "inbox-toggle"
        } else {
            views::WORKSTATION_FOLDER_TOGGLE
        }
    }
    /// An effects-disabled state for development/test views, never a real user home.
    pub fn fixture() -> Self {
        Self {
            fixture: true,
            setup_gateway: false,
            ..Self::default()
        }
    }

    /// Use a synthetic bundled actor CSV path in maintenance fixtures.
    pub fn seed_startup_bundled_dataset_fixture(&mut self) {
        if self.fixture {
            self.fixture_bundled_csv = true;
        }
    }

    pub fn with_services(services: Arc<GatewayEffects>) -> Self {
        Self {
            services: Some(services),
            ..Self::default()
        }
    }

    pub fn navigate(&mut self, page: Page) {
        let previous = self.page;
        self.discard_actor_seed_wizard();
        if self.connection_setup_active() && (self.pairing.busy() || self.pairing.paused) {
            self.disconnect();
        }
        if self.startup.distributed_dialog_open() {
            self.startup.finish();
        }
        self.setup_gateway = false;
        self.settings_open = false;
        self.workstation_menu = None;
        self.stop_embedded_confirmation = None;
        if self.tool_key_dialog {
            self.tool_key_dialog = false;
            self.configuration.tool_provider.replace_text("");
            self.clear_tool_credential_draft();
            self.configuration_edited();
        }
        self.models_provider_dialog = false;
        self.models_role_dialog = false;
        self.selected_readiness = None;
        self.confirm_maintenance_dialog = false;
        self.inbox.clear_focus_return();
        self.analysis.builds.discard_draft();
        self.hide_analysis_exploration();
        self.close_analysis_output();
        self.page = if self.connected() || page == Page::Workstation {
            page
        } else {
            Page::Workstation
        };
        if self.page == Page::Jobs {
            self.back_to_jobs();
        }
        self.backend.animate_jobs_pane = false;
        if self.actor_catalog_open {
            self.close_actor_catalog();
        }
        if self.page != Page::Brain && self.bbk.data_open {
            self.close_bbk_data();
        }
        if self.page != Page::Brain {
            self.analysis.data = None;
        }
        self.sync_jobs_binding();
        self.sync_log_visibility();
        if self.connected() {
            self.refresh_page();
            if previous == Page::Jobs
                && self.page == Page::Brain
                && matches!(
                    self.analysis.data,
                    Some(crate::analysis::DataPage::Profile | crate::analysis::DataPage::Lens(_))
                )
            {
                self.refresh_dataset_profile();
            }
        }
    }

    pub(crate) fn navigate_destination(&mut self, page: Page, tx: &mut Tx) {
        self.navigate(page);
        // Land the new layout on this frame while the center pane runs its entrance.
        tx.motion(Spring::NONE);
    }

    /// Drop ephemeral reads only. Accepted backend work has an independent lifetime.
    pub fn cancel_requests(&mut self) {
        self.inbox_qa.detach();
        self.pairing.cancel();
        self.connection_request = None;
        self.host_metrics_request = None;
        self.host_metrics_revision = self.host_metrics_revision.wrapping_add(1);
        self.connection_profiles.cancel_tests();
        self.readiness_request = None;
        self.close_actor_catalog();
        self.analysis = crate::analysis::AnalysisState::default();
        self.data_catalog = Default::default();
        self.dossier_request = None;
        self.registration.request = None;
        self.registration.interface_request = None;
        self.rebind.request = None;
        self.workspaces.request = None;
        self.workspaces.busy = false;
        self.workspaces.revision = self.workspaces.revision.wrapping_add(1);
        self.backend.cancel_reads();
        self.maintenance.cancel_requests();
        self.configuration.request = None;
        self.transfer.request = None;
        self.submissions.cancel_requests();
        self.job_actions.request = None;
        self.scoped_logs.cancel_requests();
        self.scoped_jobs.cancel_reads();
        self.workstation_status.suspend();
        self.brain.in_flight = false;
    }

    /// Wipe ephemeral RAM-only session credentials without touching durable keyring entries.
    pub(crate) fn clear_session_secrets(&mut self) {
        self.pairing.storage_mode =
            fleetworks_workstation::native::CredentialStorage::SystemKeyring;
        if let Some(services) = &self.services {
            services.clear_session_secrets();
        }
    }

    pub(crate) fn close_window_cleanup(&mut self) {
        self.cancel_requests();
        self.clear_session_secrets();
        // Window close preserves any active local companion backend and running jobs.
    }

    pub(crate) fn quit_cleanup(&mut self) {
        self.shutdown_local_backend("application_quit", true);
        self.cancel_requests();
        self.clear_session_secrets();
    }

    /// Whether the workstation is configured for or attached to the local embedded backend.
    #[must_use]
    pub fn is_local_backend(&self) -> bool {
        self.backend_kind == BackendKind::Local
    }

    /// Expected or provisioned private `0o700` state directory label for local display.
    #[must_use]
    pub fn local_state_dir_label(&self) -> String {
        if let Some(dir) = &self.local_backend.state_dir {
            return dir.display().to_string();
        }
        if let Some(container) = &self.workspaces.container {
            let slug = self.local_profile_slug();
            return container
                .root()
                .join(LOCAL_BACKEND_DIR)
                .join(slug)
                .display()
                .to_string();
        }
        format!(
            "<workstation>/{LOCAL_BACKEND_DIR}/{}",
            self.local_profile_slug()
        )
    }

    pub(crate) fn local_profile_slug(&self) -> String {
        canonical_local_origin(&self.connection.origin.text)
            .ok()
            .and_then(|origin| origin.strip_prefix("local://").map(str::to_owned))
            .unwrap_or_else(|| "embedded".to_owned())
    }

    /// Switch between Distributed and Embedded without carrying credentials or URLs across.
    pub fn set_backend_kind(&mut self, kind: BackendKind) {
        if self.backend_kind == kind {
            return;
        }
        self.disconnect();
        self.backend_kind = kind;
        self.record(Intent::SwitchBackendKind(kind));
        match kind {
            BackendKind::Local => {
                if canonical_local_origin(&self.connection.origin.text).is_err() {
                    self.connection.origin = rune::TextEdit::new(DEFAULT_LOCAL_ORIGIN);
                }
                self.connection.token_file = rune::TextEdit::new("");
                self.connection_profiles.credential = None;
                self.connection_profiles.operator_token_override = false;
                if !self.fixture {
                    self.local_backend.refresh_binary_status();
                }
            }
            BackendKind::Remote => {
                if canonical_local_origin(&self.connection.origin.text).is_ok() {
                    self.connection.origin =
                        rune::TextEdit::new(fleetworks_contracts::DEFAULT_API_ORIGIN);
                }
                self.local_backend.clear_runtime_notices();
            }
            _ => {}
        }
    }

    /// Explicitly stop the running local embedded companion backend cleanly.
    pub fn stop_local_backend(&mut self) {
        self.record(Intent::StopLocalBackend);
        self.disconnect();
    }

    pub(crate) fn shutdown_local_backend(&mut self, reason: &str, wait_for_quit: bool) {
        self.local_backend.event_task = None;
        let Some(process) = self.local_backend.session.take() else {
            return;
        };
        self.client = None;
        self.local_backend.stopping = true;
        self.local_backend.shutdown_message =
            Some(format!("Stopping the embedded backend ({reason})…"));
        if let Some(services) = &self.services {
            self.local_shutdown_request =
                services.shutdown_local_backend(process, reason.to_owned(), wait_for_quit);
        }
    }

    /// Isolate data immediately on destination/auth changes and reject old callbacks.
    pub fn disconnect(&mut self) {
        self.shutdown_local_backend("disconnect", false);
        self.clear_session_secrets();
        self.reset_connection_state();
    }

    /// Reset transient connection state without wiping RAM-only pending pairing secrets.
    pub(crate) fn disconnect_keeping_session_secrets(&mut self) {
        self.reset_connection_state();
    }

    fn reset_connection_state(&mut self) {
        self.cancel_requests();
        self.activity_tab = ActivityTab::Jobs;
        self.workstation_menu = None;
        self.stop_embedded_confirmation = None;
        self.workstation_status_checks_open = true;
        self.workstation_status_checks_were_ready = false;
        self.setup_advanced_open = false;
        self.tool_key_dialog = false;
        self.tool_search = TextEdit::new("");
        self.vault_search = TextEdit::new("");
        self.expanded_readiness.clear();
        self.selected_readiness = None;
        self.invalidate_origin();
        self.registration.interfaces = Load::Idle;
        self.registration.selected_interface = None;
        self.connection.epoch = self.connection.epoch.wrapping_add(1);
        self.client = None;
        self.connection.ready = None;
        self.connection.capabilities = None;
        self.connection.status = ConnectionStatus::Disconnected;
        self.page = Page::Workstation;
        self.readiness = Load::Idle;
        self.readiness_received_at = None;
        self.readiness_error = None;
        self.readiness_refresh_at = 0.0;
        self.maintenance_jobs_refresh_at = 0.0;
        self.jobs_refresh_at = 0.0;
        self.jobs_discovery_at = 0.0;
        self.host_metrics = Load::Idle;
        self.host_metrics_observed_at = None;
        self.host_metrics_error = None;
        self.host_metrics_refresh_at = 0.0;
        self.brain = Brain::default();
        self.backend = Backend::default();
        self.maintenance = Maintenance::default();
        self.configuration = Configuration::default();
        self.transfer = Transfer::default();
        self.submissions = Submissions::default();
        self.job_actions = JobActions::default();
        self.rebind = Rebind::default();
    }

    pub fn connect(&mut self) {
        if self.backend_kind == BackendKind::Local {
            self.connect_local();
            return;
        }
        if self.uses_native_pairing() {
            self.connect_pairing(false);
            return;
        }
        self.connection_profiles.initial_selection_applied = true;
        self.disconnect();
        self.connection.status = ConnectionStatus::Connecting;
        self.record(Intent::Connect);
        if let Some(services) = &self.services {
            self.connection_request = services.connect(
                self.connection.origin.text.clone(),
                self.editor_credential(),
                self.connection.epoch,
            );
        }
    }

    /// Start or attach to the supervised local embedded companion backend over the private Unix socket.
    pub fn connect_local(&mut self) {
        if self.resource_save_pending() {
            return;
        }
        self.backend_kind = BackendKind::Local;
        self.connection_profiles.initial_selection_applied = true;
        self.disconnect();
        self.local_backend.clear_runtime_notices();
        if canonical_local_origin(&self.connection.origin.text).is_err() {
            self.connection.origin = rune::TextEdit::new(DEFAULT_LOCAL_ORIGIN);
        }
        if !self.fixture {
            self.local_backend.refresh_binary_status();
        }
        self.connection.status = ConnectionStatus::Connecting;
        self.record(Intent::Connect);
        if let Some(services) = &self.services {
            let slug = self.local_profile_slug();
            let explicit_dir = self.local_backend.state_dir.clone();
            self.connection_request = services.connect_local(
                self.local_backend.cli_binary_override.clone(),
                self.workspaces.container.clone(),
                explicit_dir,
                slug,
                self.connection.epoch,
            );
        }
    }

    pub(crate) fn complete_connection(&mut self, epoch: u64, result: Result<Connected, String>) {
        if self.connection.epoch != epoch {
            return;
        }
        self.connection_request = None;
        match result {
            Ok(connected) => {
                self.connection_profiles.credential = connected.credential;
                self.connection_profiles.editing = false;
                self.client = Some(connected.client);
                self.connection.ready = Some(connected.ready);
                self.connection.capabilities = Some(connected.capabilities);
                self.connection.status = ConnectionStatus::Connected;
                if let Some(process) = connected.local_backend {
                    self.local_backend.state_dir = Some(process.state_dir().to_path_buf());
                    self.local_backend.session = Some(Arc::clone(&process));
                    self.local_backend.stopping = false;
                    self.local_backend.clear_runtime_notices();
                    if let Some(services) = &self.services {
                        self.local_backend.event_task =
                            services.watch_local_backend_events(process, epoch);
                    }
                }
                self.ensure_registration();
                self.refresh_readiness();
                if self.page == Page::Workstation {
                    self.host_metrics_refresh_at = self.clock + 5.0;
                    self.refresh_host_metrics();
                }
            }
            Err(error) => self.connection.status = ConnectionStatus::Failed(error),
        }
    }

    pub(crate) fn apply_local_backend_event(
        &mut self,
        epoch: u64,
        process: &Arc<LocalBackendProcess>,
        event: IpcEvent,
    ) {
        if self.connection.epoch != epoch
            || !self
                .local_backend
                .session
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, process))
        {
            return;
        }
        match event {
            IpcEvent::JobProgress {
                job_id,
                phase,
                summary,
            } => {
                self.local_backend.last_job_progress = Some(LocalJobProgress {
                    job_id,
                    phase,
                    summary,
                });
            }
            IpcEvent::WorkstationReadinessChanged if self.connected() => {
                self.refresh_readiness();
            }
            IpcEvent::PressurePaused { reason_code } => {
                self.local_backend.pressure_paused = Some(reason_code);
            }
            IpcEvent::ShutdownNotice {
                checkpointed,
                relinquished_leases,
            } => {
                self.local_backend.shutdown_message = Some(format!(
                    "Embedded backend shutdown notice (checkpointed={checkpointed}, relinquished_leases={relinquished_leases})."
                ));
            }
            _ => {}
        }
    }

    pub(crate) fn handle_local_backend_lag(
        &mut self,
        epoch: u64,
        process: &Arc<LocalBackendProcess>,
        skipped: u64,
    ) {
        if self.connection.epoch != epoch
            || !self
                .local_backend
                .session
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, process))
        {
            return;
        }
        self.local_backend.shutdown_message = Some(format!(
            "Embedded IPC event stream skipped {skipped} notifications; refreshing readiness."
        ));
        if self.connected() {
            self.refresh_readiness();
        }
    }

    pub(crate) fn handle_local_backend_closed(
        &mut self,
        epoch: u64,
        _closed: bool,
        stderr: String,
    ) {
        if self.connection.epoch != epoch {
            return;
        }
        if !stderr.is_empty() {
            self.local_backend.stderr_excerpt = Some(stderr.clone());
        }
        if !self.local_backend.stopping && self.local_backend.session.is_some() {
            self.local_backend.session = None;
            self.local_backend.event_task = None;
            self.client = None;
            let detail = if stderr.is_empty() {
                "Embedded backend IPC pipe closed unexpectedly (HTTP fallback disabled).".to_owned()
            } else {
                format!(
                    "Embedded backend IPC pipe closed unexpectedly (HTTP fallback disabled): {stderr}"
                )
            };
            self.local_backend.pipe_closed_error = Some(detail.clone());
            self.connection.status = ConnectionStatus::Failed(detail);
        }
    }

    pub(crate) fn complete_local_backend_shutdown(
        &mut self,
        outcome: Result<ShutdownAck, String>,
        stderr: String,
    ) {
        self.local_backend.stopping = false;
        self.local_shutdown_request = None;
        if !stderr.is_empty() {
            self.local_backend.stderr_excerpt = Some(stderr);
        }
        match outcome {
            Ok(ack) => {
                self.local_backend.shutdown_message = Some(format!(
                    "Embedded backend stopped cleanly (checkpointed={}, relinquished_leases={}).",
                    ack.checkpointed, ack.relinquished_leases
                ));
                self.local_backend.last_shutdown_ack = Some(ack);
            }
            Err(error) => {
                self.local_backend.shutdown_message =
                    Some(format!("Embedded backend shutdown notice: {error}"));
            }
        }
    }

    pub(crate) fn readiness_pending(&self) -> bool {
        self.readiness_request.is_some()
    }

    pub fn refresh_readiness(&mut self) {
        if !self.connected() {
            self.readiness =
                Load::Failed("Connect to a compatible gateway to refresh checks".into());
            return;
        }
        self.readiness_revision = self.readiness_revision.wrapping_add(1);
        self.readiness_refresh_at = self.clock + 2.0;
        self.readiness_request = None;
        if !matches!(self.readiness, Load::Ready(_)) {
            self.readiness = Load::Loading;
        }
        self.record(Intent::Readiness);
        if let (Some(services), Some(client)) = (&self.services, &self.client) {
            let client = match &self.registration.context {
                Some(context) => match client.with_registered_context(context) {
                    Ok(client) => client,
                    Err(error) => {
                        self.readiness = Load::Failed(error.to_string());
                        return;
                    }
                },
                None => client.clone(),
            };
            self.readiness_request =
                services.readiness(client, self.connection.epoch, self.readiness_revision);
        }
    }

    pub(crate) fn complete_readiness(&mut self, result: Result<WorkstationReadiness, String>) {
        self.readiness_request = None;
        let kept = matches!(self.readiness, Load::Ready(_));
        match result {
            Ok(readiness) if readiness.deployment_id == self.connection.deployment_label() => {
                self.readiness_received_at = Some(self.clock);
                self.readiness_error = None;
                self.readiness = Load::Ready(readiness);
            }
            Ok(_) => {
                // Another deployment's checks are never kept.
                self.readiness_received_at = None;
                self.readiness_error = None;
                self.readiness =
                    Load::Failed("Gateway returned readiness for a different deployment".into());
            }
            Err(error) if kept => {
                // A transient failure keeps the last same-scope checks, now marked stale: with no
                // fresh observation every check reads as stale and repairs stay restricted.
                self.readiness_received_at = None;
                self.readiness_error = Some(error);
            }
            Err(error) => {
                self.readiness_error = None;
                self.readiness = Load::Failed(error);
            }
        }
        self.finish_dataset_preview();
    }

    pub fn connected(&self) -> bool {
        self.connection.status == ConnectionStatus::Connected
    }

    pub(crate) fn has_active_confirmation(&self) -> bool {
        self.stop_embedded_confirmation.is_some()
            || self.maintenance.actor_seed_wizard_open()
            || self.analysis.builds.draft.is_some()
            || self.confirm_maintenance_dialog
            || self.maintenance.confirmation.is_some()
            || self.configuration.confirmation.is_some()
            || self.job_actions.confirmation.is_some()
            || self.transfer.confirmation.is_some()
            || self.rebind.confirmation.is_some()
            || self.connection_profiles.confirmation.is_some()
            || self.workspaces.confirmation.is_some()
            || self
                .submissions
                .lane(SubmissionKind::Tool)
                .confirmation
                .is_some()
    }

    fn workstation_maintenance_visible(&self) -> bool {
        !self.setup_gateway
            && (matches!(self.page, Page::Seed | Page::Workstation)
                || (self.page == Page::Brain && self.maintenance.actor_seed_wizard_open()))
    }

    pub(crate) fn maintenance_checks_due(&self, now: f64) -> bool {
        let startup_checks = self.showing_embedded_health_checks();
        if !(self.workstation_maintenance_visible() || startup_checks)
            || !self.connected()
            || !self.scoped_logs.window_focused
            || self.readiness_request.is_some()
            || now < self.readiness_refresh_at
        {
            return false;
        }
        match &self.readiness {
            Load::Ready(_)
                if startup_checks && crate::startup_checks::scoped_readiness(self).is_none() =>
            {
                true
            }
            Load::Ready(readiness) => readiness.checks.iter().any(|check| {
                self.readiness_check_applies(check)
                    && (check.state == ReadinessState::Running
                        || !self.readiness_check_fresh_at(check, now))
            }),
            Load::Idle | Load::Failed(_) => true,
            Load::Pending | Load::Loading => false,
        }
    }

    pub(crate) fn job_list_has_active(&self) -> bool {
        matches!(
            &self.backend.jobs,
            Load::Ready(jobs)
                if jobs
                    .rows
                    .iter()
                    .any(|job| crate::backend::job_is_active(&job.state))
        )
    }

    pub(crate) fn selected_job_is_active(&self) -> bool {
        if let Load::Ready(detail) = &self.backend.detail {
            if self.backend.selected_job.as_deref() == Some(detail.job.id.as_str()) {
                return crate::backend::job_is_active(&detail.job.state);
            }
        }
        if let (Some(id), Load::Ready(jobs)) = (&self.backend.selected_job, &self.backend.jobs) {
            return jobs
                .rows
                .iter()
                .any(|job| job.id == *id && crate::backend::job_is_active(&job.state));
        }
        false
    }

    fn selected_job_needs_status_refresh(&self) -> bool {
        self.selected_job_is_active()
            || matches!(
                &self.backend.detail,
                Load::Ready(detail)
                    if self.backend.selected_job.as_deref() == Some(detail.job.id.as_str())
                        && (detail.job.state == "paused"
                            || detail.job.action_reason_code == "actor_index_settling")
            )
    }

    pub(crate) fn jobs_poll_due(&self, now: f64) -> bool {
        self.page == Page::Jobs
            && !self.fixture
            && self.connected()
            && self.scoped_logs.window_focused
            && (self.job_list_has_active() || self.selected_job_needs_status_refresh())
            && now >= self.jobs_refresh_at
    }

    /// Re-reads the registered workstation's current Jobs page without touching the selection,
    /// the page, or an in-flight read.
    pub(crate) fn discover_registered_jobs(&mut self, now: f64) {
        self.jobs_discovery_at = now + JOBS_DISCOVERY_SECS;
        if self.registration.context.is_some() && !self.scoped_jobs.busy() {
            self.request_jobs(crate::jobs_query::JobsEvent::Poll);
        }
    }

    pub(crate) fn refresh_active_job_status(&mut self, now: f64) {
        self.jobs_refresh_at = now + JOBS_ACTIVE_POLL_SECS;
        if let Some(id) = self.backend.selected_job.clone() {
            if self.selected_job_needs_status_refresh()
                && !self.backend.in_flight(crate::backend::ReadKind::JobDetail)
            {
                self.backend_read(crate::backend::ReadRequest::JobDetail { id });
            }
        }
        if !self.scoped_jobs.busy()
            && (self.job_list_has_active() || self.backend.selected_job.is_none())
        {
            self.request_jobs(crate::jobs_query::JobsEvent::Poll);
        }
        self.sync_operational_logs_with_selected_job(false);
    }

    pub fn search_available(&self) -> bool {
        self.connected()
            && self
                .connection
                .capabilities
                .as_ref()
                .is_some_and(|capabilities| capabilities.require_actor_search().is_ok())
    }

    pub fn query_edited(&mut self, tx: &mut Tx) {
        if !self.actor_search_open() {
            return;
        }
        self.brain.edited(tx.clock());
        tx.scroll_to_y("search-category-results", 0.0);
        self.dossier_request = None;
        if self.brain.pending_at.is_some() {
            tx.wake_after(Duration::from_millis(200));
        }
    }

    pub fn search_now(&mut self) {
        if !self.actor_search_open() {
            return;
        }
        if self.brain.query.text.trim().is_empty() {
            self.brain.results = Load::Idle;
            self.brain.pending_at = None;
            return;
        }
        if !self.search_available() {
            self.brain.results = Load::Failed(
                "This gateway does not provide the required actor discovery contract".into(),
            );
            self.brain.pending_at = None;
            return;
        }
        if self.brain.in_flight {
            return;
        }
        let query = match ActorSearchQuery::new(self.brain.query.text.trim().to_owned(), 20) {
            Ok(query) => query,
            Err(error) => {
                self.brain.results = Load::Failed(error.to_string());
                self.brain.pending_at = None;
                return;
            }
        };
        self.brain.pending_at = None;
        if !self.fixture && (self.services.is_none() || self.client.is_none()) {
            self.brain.results = Load::Failed("Gateway search services are unavailable".into());
            return;
        }
        self.brain.results = Load::Loading;
        self.brain.in_flight = true;
        self.record(Intent::Search {
            query: query.query.clone(),
        });
        if let (Some(services), Some(client)) = (&self.services, &self.client) {
            self.search_request = services.search(
                client.clone(),
                query,
                self.connection.epoch,
                self.brain.query_revision,
            );
        }
    }

    /// Open one result at a time; collapsing fences any pending dossier response.
    pub fn toggle_actor(&mut self, index: usize) {
        let Load::Ready(response) = &self.brain.results else {
            return;
        };
        if let Some(hit) = response.rows.get(index) {
            self.toggle_actor_record(hit.actor_id.clone(), Some(index));
        }
    }

    pub(crate) fn toggle_actor_record(&mut self, id: String, index: Option<usize>) {
        if self.brain.showing_detail && self.brain.selected_actor.as_deref() == Some(id.as_str()) {
            self.close_actor_record();
        } else {
            self.open_actor_record(id, index);
        }
    }

    fn close_actor_record(&mut self) {
        self.brain.showing_detail = false;
        self.brain.selected_actor = None;
        self.brain.dossier = Load::Idle;
        self.brain.detail_revision = self.brain.detail_revision.wrapping_add(1);
        self.dossier_request = None;
    }

    pub(crate) fn close_actor_catalog(&mut self) {
        self.actor_catalog_open = false;
        self.actor_catalog.reset();
        self.search_request = None;
        self.brain.cancel_pending_search();
        self.brain.highlighted = None;
        self.close_actor_record();
    }

    pub fn retry_dossier(&mut self) {
        if let Some(id) = self
            .brain
            .selected_actor
            .clone()
            .filter(|_| self.brain.showing_detail)
        {
            self.open_actor_record(id, self.brain.highlighted);
        }
    }

    pub fn select_actor(&mut self, index: usize) {
        let Load::Ready(response) = &self.brain.results else {
            return;
        };
        if let Some(hit) = response.rows.get(index) {
            self.open_actor_record(hit.actor_id.clone(), Some(index));
        }
    }

    fn open_actor_record(&mut self, id: String, index: Option<usize>) {
        self.brain.highlighted = index;
        self.brain.selected_actor = Some(id.clone());
        self.brain.detail_revision = self.brain.detail_revision.wrapping_add(1);
        self.brain.showing_detail = true;
        self.brain_facet = DossierFacet::Overview;
        if !self.fixture && (self.services.is_none() || self.client.is_none()) {
            self.brain.dossier = Load::Failed("Gateway dossier services are unavailable".into());
            return;
        }
        self.brain.dossier = Load::Loading;
        self.dossier_request = None;
        self.record(Intent::Dossier {
            actor_id: id.clone(),
        });
        if let (Some(services), Some(client)) = (&self.services, &self.client) {
            self.dossier_request = services.dossier(
                client.clone(),
                id,
                self.connection.epoch,
                self.brain.detail_revision,
            );
        }
    }

    pub fn search_key(&mut self, event: &KeyEvent, repeat: bool) -> bool {
        if !self.actor_search_open() {
            return false;
        }
        match event.key {
            Key::Down => self.brain.move_highlight(true),
            Key::Up => self.brain.move_highlight(false),
            Key::Enter if repeat => {}
            Key::Enter => {
                if let Some(index) = self.brain.highlighted {
                    self.toggle_actor(index);
                } else {
                    self.search_now();
                }
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn record(&mut self, intent: Intent) {
        if self.fixture {
            self.intents.push(intent.clone());
            if let Some(effect) = self.fixture_effect {
                effect(self, &intent);
            }
        }
    }
}

/// Seconds between discovery reads when no active job is known on the Jobs page.
const JOBS_DISCOVERY_SECS: f64 = 5.0;
/// Low-cadence registered aggregate refresh while focused on another page.
pub(crate) const JOBS_BACKGROUND_DISCOVERY_SECS: f64 = 15.0;
pub(crate) const JOBS_ACTIVE_POLL_SECS: f64 = 2.0;

/// Jobs scheduling. On the Jobs page, two independent loops share the tick:
/// - follow known active work and recover its unavailable logs;
/// - discover newly admitted work for the registered workstation.
///
/// Off the Jobs page, refresh the shared registered job aggregate at a bounded low cadence
/// while focused without changing the current list query or scroll position.
pub(crate) fn poll_jobs(state: &mut State, now: f64, tx: &mut Tx) -> bool {
    if state.fixture
        || !state.connected()
        || !state.scoped_logs.window_focused
        || state.setup_gateway
    {
        return false;
    }
    if state.page != Page::Jobs {
        if state.registration.context.is_some()
            && state.permission(fleetworks_contracts::context::Permission::ReadWorkstationActivity)
        {
            let mut changed = false;
            if now >= state.jobs_discovery_at {
                state.jobs_discovery_at = now + JOBS_BACKGROUND_DISCOVERY_SECS;
                if !state.scoped_jobs.busy() {
                    state.request_jobs(crate::jobs_query::JobsEvent::Poll);
                    changed = true;
                }
            }
            tx.wake_after(Duration::from_secs(5));
            return changed;
        }
        return false;
    }
    let mut changed = false;
    if state.job_list_has_active() || state.selected_job_needs_status_refresh() {
        if state.jobs_poll_due(now) {
            state.refresh_active_job_status(now);
            changed = true;
        }
        tx.wake_after(Duration::from_secs(1));
    }
    // A list with active rows is already re-read by the active path above.
    if state.registration.context.is_some() && !state.job_list_has_active() {
        if now >= state.jobs_discovery_at {
            state.discover_registered_jobs(now);
            changed = true;
        }
        tx.wake_after(Duration::from_secs(1));
    }
    changed
}

fn poll(state: &mut State, now: f64, tx: &mut Tx) -> bool {
    state.clock = now;
    let mut changed = false;
    if state.startup.active() && !state.setup_gateway && !state.connected() {
        return state.poll_startup_default(tx);
    }
    changed |= state.poll_startup_wiring(now, tx);
    changed |= state.observe_inbox();
    changed |= state.poll_inbox_qa(now, tx);
    if !state.startup.active() && crate::views::shows_workstation_status(state) {
        changed |= state.sync_workstation_status_disclosure();
    }
    changed |= state.poll_resource_settings(now, tx);
    changed |= state.sync_assistant();
    changed |= state.poll_scoped_logs();
    changed |= state.sync_jobs_binding();
    changed |= crate::workstation_activity::observe(state, tx);
    let maintenance_visible = state.workstation_maintenance_visible();
    if (maintenance_visible || state.showing_embedded_health_checks())
        && !state.fixture
        && state.connected()
        && state.scoped_logs.window_focused
    {
        if state.maintenance_checks_due(now) {
            state.refresh_readiness();
            changed = true;
        }
        if maintenance_visible
            && !state.maintenance.active_receipt_jobs().is_empty()
            && now >= state.maintenance_jobs_refresh_at
        {
            state.maintenance_jobs_refresh_at = now + 2.0;
            if state.poll_maintenance_receipt_jobs() > 0 {
                changed = true;
            }
        }
        tx.wake_after(Duration::from_secs(2));
    }
    changed |= poll_jobs(state, now, tx);
    changed |= state.poll_bbk(now, tx);
    changed |= state.poll_analysis(now, tx);
    changed |= state.poll_workstation_active_jobs(now, tx);
    changed |= state.poll_workstation_folder_size(now, tx);
    if state.page == Page::Workstation
        && !state.fixture
        && state.connected()
        && state.scoped_logs.window_focused
        && state.permission(fleetworks_contracts::context::Permission::ReadBackend)
    {
        if now >= state.host_metrics_refresh_at && state.host_metrics_request.is_none() {
            state.host_metrics_refresh_at = now + 5.0;
            state.refresh_host_metrics();
            changed = true;
        }
        tx.wake_after(Duration::from_secs_f64(
            (state.host_metrics_refresh_at - now).max(1.0),
        ));
    }
    if let Some(key) = state.reveal.take() {
        tx.scroll_into_view(key);
        changed = true;
    }
    state.restore_workstation_index_focus(tx);
    if state.actor_search_open()
        && !state.brain.in_flight
        && state
            .brain
            .pending_at
            .is_some_and(|deadline| deadline <= now)
    {
        state.search_now();
        changed = true;
    }
    changed
}

fn on_key(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if state.analysis.builds.draft.is_some() {
        if event.key == Key::Escape {
            if !tx.key_repeat() {
                state.dismiss_product_build(tx);
            }
            return true;
        }
        return false;
    }
    if state.startup.distributed_dialog_open() || state.stop_embedded_confirmation.is_some() {
        return false;
    }
    if state.startup.active() {
        if event.key == Key::Escape && state.connection_profiles.embedded_folder.open {
            state.close_embedded_folder(tx);
            return true;
        }
        if event.key == Key::Escape && state.setup_gateway {
            state.return_to_startup_choice(tx);
            return true;
        }
        if event.key == Key::Escape && !tx.key_repeat() {
            return state.dismiss_workstation_setup(tx);
        }
        return false;
    }
    if state.maintenance.actor_seed_wizard_open() {
        if event.key == Key::Escape {
            if !tx.key_repeat() {
                state.dismiss_actor_seed_wizard(tx);
            }
            return true;
        }
        return false;
    }
    if state.inbox_modal_visible() {
        if event.key == Key::Escape {
            if !tx.key_repeat() {
                state.dismiss_inbox(tx);
            }
            return true;
        }
        return false;
    }
    if event.is_command('k') && !event.mods.shift {
        if state.commands.open {
            state.commands.close();
            tx.focus(state.shell_focus_anchor(), false);
        } else if !state.has_active_confirmation() {
            state.open_command_panel();
        }
        return true;
    }
    if event.key == Key::Escape {
        if state.commands.open {
            state.commands.close();
            tx.focus(state.shell_focus_anchor(), false);
            return true;
        }
        if state.confirm_maintenance_dialog || state.maintenance.confirmation.is_some() {
            state.dismiss_maintenance_confirmation(tx);
            return true;
        }
        if state.page == Page::Apps && state.bbk_board_escape() {
            tx.focus("bbk-board", false);
            return true;
        }
        if state.settings_open {
            state.close_workstation_settings();
            tx.focus("open-workstation-settings", false);
            return true;
        }
        if state.setup_gateway {
            if state.pairing.busy() || state.pairing.paused {
                state.disconnect();
            }
            state.setup_gateway = false;
            tx.focus(state.shell_focus_anchor(), false);
            return true;
        }
        if !tx.key_repeat() && state.dismiss_workstation_actions(tx) {
            return true;
        }
        if state.dismiss_docked_inbox_on_escape(event, tx) {
            return true;
        }
    }
    if shell::is_sidebar_toggle(event) {
        state.sidebar.toggle();
        return true;
    }
    if state.connected() {
        if let Some(page) = Page::ALL
            .into_iter()
            .chain(state.apps_supported().then_some(Page::Apps))
            .find(|page| page.shortcut().is_some_and(|digit| event.is_command(digit)))
        {
            state.navigate_destination(page, tx);
            return true;
        }
    }
    if event.is_command('f') && !state.settings_open && !state.tool_key_dialog {
        if let Some(input) = match state.page {
            Page::Brain if state.actor_search_open() => Some(crate::search_catalog::ACTOR_SEARCH),
            Page::Brain if state.data_catalog_open() => Some(crate::data_catalog::FILTER),
            Page::Tools => Some("tool-search/value/input"),
            Page::Vault => Some("vault-search/value/input"),
            _ => None,
        } {
            tx.focus(input, true);
            return true;
        }
    }
    false
}

/// The actual production app specification; fixture scenes are added only by the example.
pub fn spec() -> AppSpec<State> {
    AppSpec {
        min_size: Some((640.0, 480.0)),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new(
            crate::workstation_settings::PRODUCT_NAME,
            (1440.0, 860.0),
            State::default,
            view,
        )
    }
}

/// Keep the surface readable and its input available during the brief entrance.
pub(crate) fn surface_transition(reduced_motion: bool, mut transition: Transition) -> Transition {
    if reduced_motion {
        return Transition::none();
    }
    transition.insertion.opacity = 0.8;
    transition.springs(SpringPair::new(
        Spring::new(0.16, 0.0),
        Spring::new(0.12, 0.0),
    ))
}

pub(crate) fn workspace_header_bottom(cx: &Cx<State>) -> f32 {
    cx.layout_with("route-tabs-bar", |rect| rect[1] + rect[3])
        .or_else(|| cx.layout_with("toolbar", |rect| rect[1] + rect[3]))
        .unwrap_or(TOOLBAR_HEIGHT)
}

/// Shared view used unchanged by the production executable and native fixture example.
pub fn view(state: &State, cx: &mut Cx<State>) -> El {
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    if preferences.reduced_motion {
        cx.reduced_motion(true);
    }
    let mut kit = theme::kit();
    let mut layers = Vec::new();
    crate::material::configure_kit(&mut kit, preferences);
    if state.startup.active() && !state.startup.distributed_dialog_open() {
        let startup = crate::startup::view(state, cx, preferences, &kit);
        return native_canvas(mark_fixture(state, &kit, startup), cx, preferences);
    }
    let shell_width = cx.layout_size("app-shell").map(|size| size[0]);
    let compact_shell = shell_width.is_some_and(|width| width < 820.0);
    let main_width = cx.layout_size("main-area").map(|size| size[0]);
    let gateway_page = state.showing_gateway_setup_page();
    let connected_routes = state.connected() && !gateway_page;
    // Leave room for the tabs, three metric icons and Inbox badge.
    let route_status_density = main_width
        .filter(|width| {
            *width >= 600.0 && shell_width.is_some_and(|width| width >= 860.0) && connected_routes
        })
        .map(TelemetryDensity::for_route_width);
    let show_compact_rail = compact_shell
        || (connected_routes && !state.sidebar.is_open() && route_status_density.is_none());
    let mut selected_rail_kit = kit.clone();
    selected_rail_kit.c.pressed = theme::hex(theme::MOLTEN_SELECTION);
    selected_rail_kit.c.text_base = theme::hex(theme::MOLTEN_ACCENT);
    selected_rail_kit.c.icon_base = theme::hex(theme::MOLTEN_ACCENT);
    selected_rail_kit.radius.md = 999.0;

    let connection_tone = match &state.connection.status {
        ConnectionStatus::Connected => StatusTone::Ok,
        ConnectionStatus::Connecting => StatusTone::Warn,
        ConnectionStatus::Failed(_) => StatusTone::Err,
        ConnectionStatus::Disconnected => StatusTone::Neutral,
    };
    let sidebar_el = (!compact_shell).then(|| {
        if show_compact_rail {
            // Keep the pane's Show sidebar toggle while the rail owns the destinations.
            return rune::el();
        }
        let row_kit = |selected| if selected { &selected_rail_kit } else { &kit };
        let mut sidebar = Sidebar::new()
            .label("Fleetworks pages")
            .header_gap(6.0)
            .header_padding(4.0, 12.0)
            .header(
                rune::row()
                    .w_full()
                    .px(8.0)
                    .py(10.0)
                    .gap(8.0)
                    .center_y()
                    .child(workstation_home(state, 34.0, &kit))
                    .child(rune::spacer())
                    .child(ui_components::status_dot(connection_tone, preferences)),
            );

        if state.connected() {
            for page in destinations(state) {
                let selected = !gateway_page && state.page == page;
                let mut row_builder = SidebarRow::new(page.title())
                    .icon(page.icon())
                    .selected(selected)
                    .on_select(move |state: &mut State, tx| state.navigate_destination(page, tx));
                if let Some(status) = sidebar_row_status(state, page) {
                    row_builder = row_builder.status(status);
                }
                if let Some(badge) = sidebar_row_badge(state, page) {
                    row_builder = row_builder.badge(badge);
                }
                sidebar = sidebar.child(
                    row_builder
                        .build(row_kit(selected))
                        .shortcut_hint(page.shortcut_hint())
                        .key(format!("nav-{}", page.key())),
                );
            }
        } else {
            sidebar = sidebar.child(
                SidebarRow::new("Workstation Setup")
                    .icon(&icons::SERVER)
                    .on_select(State::open_workstation_setup)
                    .build(&kit)
                    .key("nav-setup"),
            );
        }
        sidebar
            .footer(
                Button::new("Settings")
                    .variant(ButtonVariant::Ghost)
                    .icon(&icons::SETTINGS)
                    .on_press(State::open_workstation_settings)
                    .build(&kit)
                    .key("open-workstation-settings"),
            )
            .build(&kit)
    });

    let inbox_docked = state.inbox.is_docked() && !state.has_active_confirmation();
    let workspace_room = main_width.map(|width| {
        if inbox_docked {
            width - crate::inbox::DRAWER_WIDTH
        } else {
            width
        }
    });
    let assistant_room = if state.assistant.enabled && state.connected() && !gateway_page {
        workspace_room
    } else {
        None
    };
    // A floating Assistant would intercept workspace input next to an open Inbox.
    let inbox_limits_assistant = inbox_docked
        && assistant_room
            .is_some_and(|room| room < crate::assistant::MIN_CENTER + crate::assistant::DOCK_WIDTH);
    let assistant_placement = if inbox_limits_assistant {
        crate::assistant::Placement::Hidden
    } else {
        assistant_room.map_or(crate::assistant::Placement::Hidden, |room| {
            state.assistant.preference.placement(room)
        })
    };
    let any_busy = state.connection.status == ConnectionStatus::Connecting
        || state.pairing.busy()
        || matches!(state.readiness, Load::Pending | Load::Loading)
        || matches!(state.host_metrics, Load::Pending | Load::Loading)
        || state.brain.in_flight
        || state.maintenance.busy()
        || state.configuration.request.is_some()
        || state.backend.busy();

    let mut content = rune::col()
        .key("page-content")
        .h_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0);
    let toolbar = workstation_toolbar(
        state,
        &kit,
        preferences,
        assistant_placement,
        inbox_limits_assistant,
        route_status_density.is_none(),
    );
    let mut route_tabs_band: Option<El> = None;
    if connected_routes {
        let shows_resource_scope = !matches!(
            state.page,
            Page::Workstation | Page::Brain | Page::Vault | Page::Models
        );
        let activity_slot = || {
            rune::row()
                .key("activity-slot")
                .w(13.0)
                .h(13.0)
                .a11y_hidden()
                .children(any_busy.then(|| {
                    rune_kit::Spinner::new()
                        .size(13.0)
                        .color(theme::hex(theme::TEXT_MUTED))
                        .build(&kit)
                }))
        };

        let scope = || {
            let label = if state.page.is_backend() {
                "Backend-wide"
            } else if state.registration.context.is_some() {
                "Workstation activity"
            } else {
                "Workstation activity: registration required"
            };
            rune::text(label)
                .key("resource-scope")
                .font(kit.ty.small_medium)
                .color(kit.c.text_accent)
        };
        if let Some(density) = route_status_density {
            // The navigation band spans the workspace and docks. Keep route-specific scope
            // inside the page so either rail can resize without moving the destination buttons.
            route_tabs_band = Some(
                rune::row()
                    .key("route-tabs-bar")
                    .w_full()
                    .h(48.0)
                    .pl(20.0)
                    .pr(12.0)
                    .gap(8.0)
                    .center_y()
                    .child(floating_route_tabs(state, &kit, preferences))
                    .child(activity_slot())
                    .child(rune::spacer())
                    .child(workstation_status_controls(
                        state,
                        &kit,
                        preferences,
                        density,
                    )),
            );
            if shows_resource_scope {
                content = content.child(
                    rune::row()
                        .w_full()
                        .transition(Transition::none())
                        .px(20.0)
                        .pt(2.0)
                        .pb(6.0)
                        .center_y()
                        .child(scope()),
                );
            }
        } else if shows_resource_scope {
            let scope_bar = rune::row()
                .w_full()
                .transition(Transition::none())
                .px(20.0)
                .py(10.0)
                .gap(10.0)
                .center_y()
                .child(scope())
                .child(rune::spacer())
                .child(activity_slot())
                .child(ui_components::status_pill(
                    "Online",
                    None,
                    connection_tone,
                    &kit,
                ));
            content = content.child(
                material::glass(scope_bar, GlassSurface::Chrome, preferences).backdrop_blur(0.0),
            );
        }
    }

    let screen_key = if gateway_page {
        "screen-setup".to_owned()
    } else if !state.connected() {
        format!("screen-{}", Page::Workstation.key())
    } else {
        format!("screen-{}", state.page.key())
    };
    let page_body = views::page(state, cx, &kit, &mut layers);
    crate::analysis_views::published_dialog(state, cx, preferences, &kit, &mut layers);
    crate::analysis_views::build::dialog(state, cx, preferences, &kit, &mut layers);
    // Keep the shell chrome's tint and rim without continuously blurring the backdrop.
    let chrome = |el| material::glass(el, GlassSurface::Chrome, preferences).backdrop_blur(0.0);

    // Only the content changes identity on navigation. Keep the shell, toolbar and canvas in place.
    let page_transition = if gateway_page {
        let mut transition =
            surface_transition(preferences.reduced_motion, Transition::offset(0.0, 5.0));
        transition.springs.exit = Spring::NONE;
        transition
    } else if preferences.reduced_motion {
        Transition::none()
    } else {
        let mut transition = Transition::opacity();
        transition.insertion.opacity = 0.88;
        transition.springs(SpringPair::new(Spring::new(0.08, 0.0), Spring::NONE))
    };
    let screen = rune::col()
        .key(screen_key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .transition(page_transition)
        .child(page_body);
    let screen = if preferences.reduced_motion {
        screen.instant_changes()
    } else {
        screen
    };
    let content = content.child(screen);
    let mut main = rune::row()
        .key("main-area")
        .w_full()
        .h_full()
        .min_h(0.0)
        .on_layout_tx(State::track_inbox_dock_room);
    if show_compact_rail {
        main = main.child(chrome(compact_icon_rail(
            state,
            &kit,
            &selected_rail_kit,
            connection_tone,
            preferences,
        )));
    }
    let mut workspace_body = rune::row()
        .key("workspace-body")
        .w_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(content);
    match assistant_placement {
        crate::assistant::Placement::Docked => {
            workspace_body = workspace_body.child(crate::assistant::dock(state, &kit, preferences));
        }
        crate::assistant::Placement::Overlay => {
            // Float the dock below the shell controls.
            let header_bottom = workspace_header_bottom(cx);
            layers.push(
                rune::row()
                    .key("assistant-overlay")
                    .transition(if preferences.reduced_motion {
                        Transition::none()
                    } else {
                        Transition::identity()
                    })
                    .pin(Some(0.0), Some(header_bottom), Some(0.0), Some(0.0))
                    .child(
                        rune::el()
                            .key("assistant-scrim")
                            .grow(1.0)
                            .h_full()
                            .on_press(|state: &mut State| {
                                state.assistant.preference = crate::assistant::Preference::Closed;
                            }),
                    )
                    .child(
                        crate::assistant::dock(state, &kit, preferences)
                            .focus_return("assistant-toggle")
                            .transition(surface_transition(
                                preferences.reduced_motion,
                                Transition::offset(6.0, 0.0),
                            ))
                            .instant_changes(),
                    ),
            );
        }
        crate::assistant::Placement::Hidden => {}
    }
    if inbox_docked {
        workspace_body = workspace_body.child(crate::inbox::dock(state, cx, &kit, preferences));
    }
    let mut workspace_shell = rune::col()
        .key("workspace-shell")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0);
    if let Some(top_band) = route_tabs_band {
        workspace_shell = workspace_shell.child(top_band);
    }
    workspace_shell = workspace_shell.child(workspace_body);
    main = main.child(workspace_shell);

    if state.connected() && state.page == Page::Brain {
        crate::seed_wizard::view(state, cx, &kit, preferences, &mut layers);
    }
    if state.settings_open {
        let width = cx
            .layout_size("main-area")
            .map(|size| (size[0] - 24.0).clamp(420.0, 940.0))
            .unwrap_or(760.0);
        layers.extend(crate::ui_components::glass_dialog(
            "workstation-settings",
            "Settings",
            width,
            crate::workstation_settings::page(state, cx, &kit),
            true,
            |state: &mut State, _| state.close_workstation_settings(),
            preferences,
            &kit,
        ));
    }

    if !state.has_active_confirmation() {
        crate::command_panel::view(state, &kit, preferences, compact_shell, &mut layers);
    }

    if let Some(drawer) = crate::inbox::drawer(state, cx, &kit, preferences) {
        layers.push(drawer);
    }
    views::workstation_backend_dialogs(state, cx, &kit, preferences, &mut layers);

    let mut split = SplitView::new(main)
        .toolbar(toolbar)
        .titlebar_inset(cx.titlebar_inset())
        .reduced_motion(cx.is_reduced_motion());
    if let Some(sidebar_el) = sidebar_el {
        split = split.sidebar(
            &state.sidebar,
            |state: &mut State| &mut state.sidebar,
            chrome(sidebar_el),
        );
    }
    // The split shell owns the controls, window drag region, and sidebar grip. Paint its
    // full-width top band as a sibling underlay so those hit regions stay in place.
    let toolbar_glass = chrome(
        rune::el()
            .key("toolbar-glass")
            .absolute(0.0, 0.0)
            .w_full()
            .h(TOOLBAR_HEIGHT)
            .paint_order(-1)
            .a11y_hidden(),
    );
    let mut shell_kit = kit.clone();
    shell_kit.c.bg_base = rune::Color::TRANSPARENT;
    shell_kit.c.bg_deep = rune::Color::TRANSPARENT;
    let base = split
        .build(&shell_kit)
        .key("app-shell")
        .child(toolbar_glass);
    let base = mark_fixture(state, &kit, base);
    let shell = rune_kit::root(base, layers).on_layout_tx(State::track_inbox_popout_room);
    native_canvas(shell, cx, preferences)
}

fn native_canvas(content: El, cx: &Cx<State>, preferences: ViewPreferences) -> El {
    let [width, height] = cx.layout_size("native-canvas").unwrap_or([1180.0, 780.0]);
    rune::el()
        .key("native-canvas")
        .w_full()
        .h_full()
        .fill(theme::hex(theme::BACKGROUND))
        .transition(Transition::none())
        .child(crate::orbit::space_backdrop(
            !preferences.reduced_motion,
            width,
            height,
        ))
        .child(content)
        .on_window_focus(State::log_window_focus)
}

fn mark_fixture(state: &State, kit: &rune_kit::Kit, view: El) -> El {
    if !state.fixture {
        return view;
    }
    rune::col()
        .w_full()
        .h_full()
        .child(
            rune::text("Fixture — synthetic data, boundary effects disabled")
                .key("fixture-marker")
                .font(kit.ty.small)
                .color(kit.c.info.fg)
                .padding(6.0),
        )
        .child(view.grow(1.0).min_h(0.0))
}

fn workstation_toolbar(
    state: &State,
    kit: &rune_kit::Kit,
    preferences: ViewPreferences,
    assistant_placement: crate::assistant::Placement,
    inbox_limits_assistant: bool,
    show_status_controls: bool,
) -> Toolbar {
    let show_assistant =
        state.assistant.enabled && state.connected() && !state.showing_gateway_setup_page();
    let mut trailing = rune::row().gap(6.0).center_y();
    if show_assistant {
        let toggle = if inbox_limits_assistant {
            let reason = "Close Inbox to show Assistant";
            IconButton::new(&icons::ASSISTANT)
                .variant(IconButtonVariant::Ghost)
                .label(reason)
                .help(reason)
                .disabled(true)
                .build(kit)
                .key("assistant-toggle")
        } else {
            crate::assistant::toggle(
                assistant_placement != crate::assistant::Placement::Hidden,
                kit,
            )
        };
        trailing = trailing.child(material::glass_control(toggle.w(24.0), preferences));
    }
    Toolbar::new().trailing(trailing.children(
        show_status_controls.then(|| {
            workstation_status_controls(state, kit, preferences, TelemetryDensity::Labeled)
        }),
    ))
}

#[derive(Clone, Copy)]
enum TelemetryDensity {
    Labeled,
    Values,
    Icons,
}

impl TelemetryDensity {
    fn for_route_width(width: f32) -> Self {
        // Account for the tab group and the widest Inbox badge.
        if width >= 980.0 {
            Self::Labeled
        } else if width >= 812.0 {
            Self::Values
        } else {
            Self::Icons
        }
    }
}

fn workstation_status_controls(
    state: &State,
    kit: &rune_kit::Kit,
    preferences: ViewPreferences,
    density: TelemetryDensity,
) -> El {
    let band = rune::row()
        .key("workstation-status-controls")
        .gap(6.0)
        .center_y();
    let telemetry = state.connected().then(|| {
        material::glass(
            toolbar_telemetry(state, kit, density),
            GlassSurface::Control,
            preferences,
        )
    });
    let bell = state.inbox_available().then(|| {
        let width = if state.inbox.unread() == 0 {
            38.0
        } else {
            66.0
        };
        crate::inbox::bell(state, kit, preferences).w(width)
    });
    band.children(telemetry).children(bell)
}

fn toolbar_telemetry(state: &State, kit: &rune_kit::Kit, density: TelemetryDensity) -> El {
    let readings = state.host_resource_readings();
    let [cpu, memory, disk] = readings;
    let samples = [
        ("CPU", &icons::CPU, cpu),
        ("MEM", &icons::MEMORY, memory),
        ("DSK", &icons::DISK, disk),
    ];
    let stale = state.host_metrics_error.is_some();
    let freshness = if stale { ", stale" } else { "" };
    let description = format!(
        "Gateway telemetry, CPU {}, memory {}, disk {}{freshness}",
        cpu.percentage(),
        memory.percentage(),
        disk.percentage()
    );
    let help = state.host_metrics_stale_notice().map_or_else(
        || description.clone(),
        |notice| format!("{description}. {notice}"),
    );
    let (width, padding, gap) = match density {
        TelemetryDensity::Labeled => (244.0, 8.0, 9.0),
        TelemetryDensity::Values => (164.0, 8.0, 7.0),
        TelemetryDensity::Icons => (60.0, 7.0, 5.0),
    };
    rune::row()
        .key("toolbar-telemetry")
        .label(description)
        .description(crate::workstation_dashboard::host_pressure_description(
            readings,
        ))
        .help(help)
        .role("group")
        .w(width)
        .h(28.0)
        .px(padding)
        .gap(gap)
        .center_y()
        .motion(Spring::NONE)
        .radius(999.0)
        .children(samples.into_iter().map(|(key, icon, reading)| {
            let label = match density {
                TelemetryDensity::Labeled => Some(format!("{key} {}", reading.percentage())),
                TelemetryDensity::Values => Some(reading.percentage()),
                TelemetryDensity::Icons => None,
            };
            let color = reading.color();
            rune::row()
                .key(key)
                .gap(4.0)
                .center_y()
                .a11y_hidden()
                .child(rune::icon(icon, 12.0).color(color))
                .children(label.map(|label| {
                    rune::text(label)
                        .key(format!("{key}-value"))
                        .font(kit.ty.small_medium)
                        .color(color)
                }))
        }))
}

fn floating_route_tabs(state: &State, kit: &rune_kit::Kit, preferences: ViewPreferences) -> El {
    let mut pill = rune::row()
        .key("floating-route-tabs")
        .role("navigation")
        .label("Primary destinations")
        .px(4.0)
        .py(3.0)
        .gap(2.0)
        .center_y()
        .radius(12.0);

    for page in destinations(state) {
        let label = page.title();
        let active = state.page == page;
        let tab = rune::row()
            .key(format!("top-tab-{}", page.key()))
            .focus_return(format!("nav-{}", page.key()))
            .role("button")
            .label(label)
            .focusable(true)
            .focus_selected(active)
            .focus_ring(2.0, 2.0, kit.c.border_focus)
            .px(10.0)
            .py(5.0)
            .radius(8.0)
            .center()
            .fill(if active {
                theme::hex(theme::MOLTEN_SELECTION)
            } else {
                rune::Color::TRANSPARENT
            })
            .hover(if active {
                theme::hex(theme::MOLTEN_SELECTION)
            } else {
                kit.c.layer_02
            })
            .on_press_tx(move |state: &mut State, tx| state.navigate_destination(page, tx))
            .on_key(move |state: &mut State, event, tx| {
                let activate =
                    event.key == Key::Enter || matches!(&event.key, Key::Text(text) if text == " ");
                if activate && event.mods == rune::Mods::default() {
                    if !tx.key_repeat() {
                        state.navigate_destination(page, tx);
                    }
                    return true;
                }
                false
            })
            .child(
                rune::text(label)
                    .font(kit.ty.small_medium)
                    .color(if active {
                        theme::hex(theme::MOLTEN_ACCENT)
                    } else {
                        kit.c.text_muted
                    })
                    .a11y_hidden(),
            );
        // Rune exposes selection only for item roles. Keep the destination a button.
        pill = pill.child(if active {
            tab.description("Current destination")
        } else {
            tab
        });
    }

    material::glass(pill, GlassSurface::Control, preferences)
}

fn workstation_home(state: &State, mark_height: f32, kit: &rune_kit::Kit) -> El {
    let selected = !state.showing_gateway_setup_page()
        && (!state.connected()
            || matches!(
                state.page,
                Page::Workstation | Page::Profile | Page::Workspaces
            ));
    let go_home =
        |state: &mut State, tx: &mut Tx| state.navigate_destination(Page::Workstation, tx);
    rune::row()
        .key("nav-workstation")
        .role("button")
        .label("Home")
        .description(if selected {
            "Fleetworks Workstation Status. Current destination"
        } else {
            "Fleetworks Workstation Status"
        })
        .help("Workstation Status")
        .focusable(true)
        .focus_selected(selected)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .size(mark_height + 8.0, mark_height + 8.0)
        .center()
        .radius(999.0)
        .fill(if selected {
            theme::hex(theme::MOLTEN_SELECTION)
        } else {
            rune::Color::TRANSPARENT
        })
        .hover(kit.c.pressed)
        .child(crate::startup::rail_mark(mark_height).a11y_hidden())
        .on_press_tx(go_home)
        .on_key(move |state: &mut State, event, tx| {
            if event.key != Key::Enter || event.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                go_home(state, tx);
            }
            true
        })
}

fn compact_icon_rail(
    state: &State,
    kit: &rune_kit::Kit,
    selected_kit: &rune_kit::Kit,
    connection_tone: StatusTone,
    preferences: ViewPreferences,
) -> El {
    let nav_icon = |icon, label: &'static str, selected| {
        let palette = if selected { selected_kit } else { kit };
        let fill = if selected {
            palette.c.pressed
        } else {
            rune::Color::TRANSPARENT
        };
        IconButton::new(icon)
            .variant(if selected {
                IconButtonVariant::Ghost
            } else {
                IconButtonVariant::GhostMuted
            })
            .control_size(ControlSize::Large)
            .label(label)
            .help(label)
            .build(palette)
            .fill(fill)
            .focus_selected(selected)
    };
    let mut rail = rune::col()
        .key("compact-icon-rail")
        .w(52.0)
        .h_full()
        .py(10.0)
        .px(6.0)
        .gap(6.0)
        .items_center()
        .child(workstation_home(state, 28.0, kit))
        .child(
            rune::col()
                .py(4.0)
                .items_center()
                .child(ui_components::status_dot(connection_tone, preferences)),
        );
    if state.connected() {
        for page in destinations(state) {
            let active = !state.showing_gateway_setup_page() && state.page == page;
            let destination = nav_icon(page.icon(), page.title(), active)
                .on_press_tx(move |state: &mut State, tx| state.navigate_destination(page, tx))
                .shortcut_hint(page.shortcut_hint())
                .key(format!("nav-{}", page.key()))
                .focus_return(format!("top-tab-{}", page.key()));
            rail = rail.child(if active {
                destination.description("Current destination")
            } else {
                destination
            });
        }
    } else {
        rail = rail.child(
            nav_icon(
                &icons::SERVER,
                "Workstation Setup",
                state.showing_gateway_setup_page(),
            )
            .on_press_tx(State::open_workstation_setup)
            .key("nav-setup"),
        );
    }
    rail.child(rune::spacer()).child(
        nav_icon(&icons::SETTINGS, "Settings", state.settings_open)
            .on_press(State::open_workstation_settings)
            .key("open-workstation-settings"),
    )
}

fn sidebar_row_status(state: &State, page: Page) -> Option<RowStatus> {
    let busy = match page {
        Page::Seed => state.maintenance.busy(),
        Page::Brain => state.brain.in_flight,
        Page::Tools => state.backend.in_flight(ReadKind::Tools),
        Page::Vault => {
            state.backend.in_flight(ReadKind::Profile) || state.configuration.request.is_some()
        }
        Page::Models => state.configuration.request.is_some(),
        Page::Jobs => state.scoped_jobs.busy() || state.backend.busy(),
        Page::Apps => state.bbk.busy || state.analysis.submitting || state.analysis.job_reading,
        Page::Profile | Page::Workstation | Page::Workspaces => false,
    };
    if busy {
        Some(RowStatus::Busy)
    } else {
        None
    }
}

pub(crate) fn sidebar_row_badge(state: &State, page: Page) -> Option<String> {
    match page {
        Page::Jobs => state
            .scoped_jobs
            .in_progress_count()
            .filter(|&count| count > 0)
            .map(|count| count.to_string()),
        _ => None,
    }
}
