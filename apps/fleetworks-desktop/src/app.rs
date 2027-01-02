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
use fleetworks_ui::shell as chrome_ui;
use fleetworks_ui::shell::Destination;
use fleetworks_ui::shell::Glyph;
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
use rune_kit::shell::SidebarRow;
use rune_kit::shell::TOOLBAR_HEIGHT;
use rune_kit::Button;
use rune_kit::ButtonVariant;
use rune_kit::Kit;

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
use crate::transfer::Transfer;
use crate::transfer::TransferAction;
use crate::ui_components;
use crate::views;
use crate::workspace_navigation::{self, ReturnRoute, WorkspaceRoute};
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
        }
    }

    pub fn is_backend(self) -> bool {
        matches!(
            self,
            Self::Seed | Self::Brain | Self::Tools | Self::Vault | Self::Models | Self::Profile
        )
    }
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
    Timeline,
    Compare,
    Brief,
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
    pub(crate) cloud: crate::cloud::Cloud,
    pub(crate) venture: crate::venture::Venture,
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
    /// Registered observations shared by Studio and the standalone Vigil bridge.
    pub(crate) watch: crate::watch::WatchState,
    pub(crate) analysis: crate::analysis::AnalysisState,
    pub(crate) data_catalog: crate::data_catalog::DataCatalog,
    /// Cmd/Ctrl+K command panel over a fixed list of known actions.
    pub commands: crate::command_panel::CommandPanel,
    pub page: Page,
    pub(crate) workspace_destination: Option<WorkspaceRoute>,
    pub(crate) workspace_return: Option<ReturnRoute>,
    pub(crate) workspace_areas_open: bool,
    pub(crate) workspace_shortcuts_open: bool,
    pub(crate) host_pulse_open: bool,
    pub(crate) studio_workspace: crate::studio_workspace::Workspace,
    pub(crate) settings_window: crate::settings_window::SettingsWindow,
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
            watch: Default::default(),
            analysis: crate::analysis::AnalysisState::default(),
            data_catalog: Default::default(),
            commands: crate::command_panel::CommandPanel::default(),
            page: Page::Workstation,
            venture: crate::venture::Venture::default(),
            cloud: Default::default(),
            workspace_destination: None,
            workspace_return: None,
            workspace_areas_open: false,
            workspace_shortcuts_open: false,
            host_pulse_open: false,
            studio_workspace: Default::default(),
            settings_window: Default::default(),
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
            sidebar: PaneState::new(200.0).range(188.0, 216.0),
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
        "workspace-command-trigger"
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
        self.reset_studio_app_data();
        let previous = self.page;
        self.workspace_destination = None;
        self.workspace_areas_open = false;
        self.host_pulse_open = false;
        self.discard_actor_seed_wizard();
        if self.connection_setup_active() && (self.pairing.busy() || self.pairing.paused) {
            self.disconnect();
        }
        if self.startup.distributed_dialog_open() {
            self.startup.finish();
        }
        self.setup_gateway = false;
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
        // Route changes preserve same-authority results and drafts. Registration and
        // connection invalidation still clear them through cancel_requests.
        self.page = page;
        if self.page == Page::Jobs {
            self.back_to_jobs();
        }
        self.backend.animate_jobs_pane = false;
        if self.actor_catalog_open {
            self.close_actor_catalog();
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
        if page == Page::Workstation {
            self.restore_workstation_scroll(tx);
        }
        // Land the new layout on this frame while the center pane runs its entrance.
        tx.motion(Spring::NONE);
    }

    /// Drop ephemeral reads only. Accepted backend work has an independent lifetime.
    pub fn cancel_requests(&mut self) {
        self.watch = Default::default();
        self.inbox_qa.detach();
        self.pairing.cancel();
        self.connection_request = None;
        self.host_metrics_request = None;
        self.host_metrics_revision = self.host_metrics_revision.wrapping_add(1);
        self.connection_profiles.cancel_tests();
        self.readiness_request = None;
        self.close_actor_catalog();
        self.analysis = crate::analysis::AnalysisState::default();
        self.studio_workspace = Default::default();
        self.workspace_return = None;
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
        if self.resource_save_pending() || self.nightly_without_embedded() {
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
        if self.nightly_without_embedded() {
            self.connection.status =
                ConnectionStatus::Failed(crate::startup::EMBEDDED_UNAVAILABLE.into());
            return;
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
                self.refresh_host_metrics();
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
            || (self.page == Page::Brain && self.analysis.builds.draft.is_some())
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
                || self.actor_search_open()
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

    pub(crate) fn open_actor_record(&mut self, id: String, index: Option<usize>) {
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
    let previous_clock = state.clock;
    state.clock = now;
    let mut changed = state.poll_venture(tx) | state.poll_workstation_menu(now);
    changed |= state.poll_vigil(tx);
    state.publish_settings_window();
    if state.startup.active() && !state.setup_gateway && !state.connected() {
        changed |= state.poll_cloud(now, tx);
        return state.poll_startup_default(tx) || changed;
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
    changed |= crate::backend_views::sync_jobs_row_focus(state, tx);
    changed |= state.sync_triage_focus(tx);
    changed |= state.sync_jobs_binding();
    changed |= crate::workstation_activity::observe(state, tx);
    changed |= state.poll_cloud(now, tx);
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
    changed |= state.poll_watch(now, tx);
    changed |= state.poll_analysis(now, tx);
    changed |= state.poll_workstation_active_jobs(now, tx);
    changed |= state.poll_workstation_folder_size(now, tx);
    changed |= state.poll_host_metrics(previous_clock, now, tx);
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
    if state.cloud.open
        && event.key == Key::Escape
        && !state.commands.open
        && !state.has_active_confirmation()
        && state.workstation_menu.is_none()
        && !state.host_pulse_open
        && !state.settings_modal_open()
        && !state.venture_search_blocked()
        && !state.inbox_modal_visible()
        && !state.startup.distributed_dialog_open()
    {
        if !tx.key_repeat() {
            state.escape_cloud(tx);
        }
        return true;
    }
    if state.venture.open {
        return state.application_key(event, tx);
    }
    if state.page == Page::Brain && state.analysis.builds.draft.is_some() {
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
    if event.is_command('k') && !event.mods.shift {
        if state.commands.open {
            state.dismiss_command_panel(tx);
        } else if !state.has_active_confirmation() {
            state.open_command_panel_from(tx);
        }
        return true;
    }
    if state.inbox_modal_visible() && !state.general_assistant_inline() {
        if event.key == Key::Escape {
            if !tx.key_repeat() {
                state.dismiss_inbox(tx);
            }
            return true;
        }
        return false;
    }
    if event.mods.alt
        && (event.is_command('i')
            || ((event.mods.cmd || event.mods.ctrl) && tx.key_base() == Some('i')))
        && !state.has_active_confirmation()
        && !state.commands.open
        && state.workspace_can_inspect()
    {
        if !tx.key_repeat() {
            state.toggle_workspace_inspector(tx);
        }
        return true;
    }
    if event.key == Key::Escape {
        if state.commands.open {
            state.dismiss_command_panel(tx);
            return true;
        }
        if state.confirm_maintenance_dialog || state.maintenance.confirmation.is_some() {
            state.dismiss_maintenance_confirmation(tx);
            return true;
        }
        if state.settings_open && !state.settings_window.installed() {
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
        if state.workspace_shortcuts_open {
            state.workspace_shortcuts_open = false;
            tx.focus(state.shell_focus_anchor(), tx.focus_visible());
            return true;
        }
        if !tx.key_repeat() && state.dismiss_workstation_actions(tx) {
            return true;
        }
        if state.workspace_areas_open || state.host_pulse_open {
            let focus = if state.workspace_areas_open {
                "workspace-areas"
            } else if state.inbox_is_docked() {
                "toolbar-telemetry"
            } else {
                views::WORKSTATION_FOLDER_TOGGLE
            };
            state.workspace_areas_open = false;
            state.host_pulse_open = false;
            tx.focus(focus, tx.focus_visible());
            return true;
        }
        if state.workspace_inspector_open() && !state.has_active_confirmation() {
            state.toggle_workspace_inspector(tx);
            return true;
        }
        if state.dismiss_docked_inbox_on_escape(event, tx) {
            return true;
        }
        if !tx.key_repeat()
            && state.workspace_route() == WorkspaceRoute::Studio
            && !state.has_active_confirmation()
            && state.close_studio_app_data(tx)
        {
            return true;
        }
        if state.actor_search_open()
            && state.brain.showing_detail
            && !state.has_active_confirmation()
            && !state.brain.query.is_composing()
        {
            if !tx.key_repeat() {
                let actor = state.brain.selected_actor.clone();
                state.close_actor_record();
                if let Some(id) = actor {
                    let key = format!("actor-hit-{id}");
                    tx.focus(&key, true);
                    tx.scroll_into_view(&key);
                }
            }
            return true;
        }
        if state.page == Page::Brain
            && state.analysis.data == Some(crate::analysis::DataPage::Import)
        {
            if !tx.key_repeat() {
                state.close_analysis_data(tx);
            }
            return true;
        }
    }
    if shell::is_sidebar_toggle(event) && !state.has_active_confirmation() && !state.commands.open {
        if !tx.key_repeat() {
            state.toggle_workspace_system(tx);
        }
        return true;
    }
    if !state.has_active_confirmation() && !state.commands.open {
        if let Some(route) = WorkspaceRoute::WORK.into_iter().find(|route| {
            route
                .shortcut()
                .is_some_and(|digit| event.is_command(digit))
        }) {
            state.open_workspace_route(route, tx);
            return true;
        }
        if matches!(&event.key, Key::Text(value) if value == "?")
            && tx.focused().is_none_or(|key| {
                key.starts_with("nav-")
                    || key == "workspace-command-trigger"
                    || key == "workspace-areas"
            })
        {
            state.workspace_shortcuts_open = true;
            return true;
        }
    }
    if event.is_command('f') && !state.settings_modal_open() && !state.tool_key_dialog {
        if let Some(input) = match state.page {
            Page::Brain if state.actor_search_open() => Some(crate::search_catalog::ACTOR_SEARCH),
            Page::Brain if state.data_catalog_open() => Some(crate::data_catalog::FILTER),
            Page::Tools => Some("tool-search/value/input"),
            Page::Vault => Some("vault-search/value/input"),
            _ => None,
        } {
            if input == crate::data_catalog::FILTER {
                tx.scroll_into_view(input);
            }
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
    cx.layout_with("toolbar", |rect| rect[1] + rect[3])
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
    if state.venture.open {
        crate::cloud::overlay(state, cx, &kit, preferences, &mut layers);
        let library = crate::venture::view(state, cx, &kit, preferences, &mut layers);
        workstation_action_overlays(state, cx, preferences, &kit, &mut layers);
        workstation_settings_fallback(state, cx, &kit, preferences, &mut layers);
        let [width, height] = cx.layout_size("native-canvas").unwrap_or([640.0, 480.0]);
        crate::command_panel::view(state, &kit, preferences, width < 960.0, height, &mut layers);
        views::workstation_backend_dialogs(state, cx, &kit, preferences, &mut layers);
        let shell = rune_kit::root(mark_fixture(state, &kit, library), layers);
        return native_canvas(shell, cx, preferences, false);
    }
    if state.startup.active() && !state.startup.distributed_dialog_open() {
        let startup = crate::startup::view(state, cx, preferences, &kit);
        return native_canvas(mark_fixture(state, &kit, startup), cx, preferences, false);
    }
    crate::cloud::overlay(state, cx, &kit, preferences, &mut layers);
    let shell_width = cx.layout_size("app-shell").map_or(1440.0, |size| size[0]);
    let compact_shell = shell_width < workspace_navigation::COMPACT_WIDTH || state.guided_canvas();
    let workspace_width = cx.layout_size("workspace-shell").map(|size| size[0]);
    let gateway_page = state.showing_gateway_setup_page();
    let inbox_dock_width = state
        .inbox_dock_width()
        .filter(|_| !state.has_active_confirmation() && !state.general_assistant_inline());
    let workspace_room = workspace_width.map(|width| width - CONTEXT_RAIL_WIDTH);
    let assistant_room = if state.assistant.enabled && state.connected() && !gateway_page {
        workspace_room
    } else {
        None
    };
    // A floating Assistant would intercept workspace input next to an open Inbox.
    let inbox_limits_assistant = state.inbox.open;
    let assistant_placement = if inbox_limits_assistant {
        crate::assistant::Placement::Hidden
    } else {
        assistant_room.map_or(crate::assistant::Placement::Hidden, |room| {
            state.assistant.preference.placement(room)
        })
    };
    let mut content = rune::col()
        .key("page-content")
        .h_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .children(workstation_page_actions(state, &kit));
    let route = state.workspace_route();
    if state.connected() && !gateway_page {
        let scope = match route {
            WorkspaceRoute::Tools
            | WorkspaceRoute::Roles
            | WorkspaceRoute::Vault
            | WorkspaceRoute::Actors => Some("Backend-wide"),
            WorkspaceRoute::Jobs if state.registration.context.is_some() => {
                Some("Workstation activity")
            }
            WorkspaceRoute::Jobs => Some("Workstation activity · Registration required"),
            _ => None,
        };
        if let Some(scope) = scope {
            content = content.child(
                views::quiet(scope, &kit)
                    .key("resource-scope")
                    .px(20.0)
                    .pt(6.0),
            );
        }
    }
    let screen_key = if gateway_page {
        "screen-setup".to_owned()
    } else if matches!(route, WorkspaceRoute::Inbox | WorkspaceRoute::Assistant) {
        format!("screen-{}", route.key())
    } else {
        format!("screen-{}", state.page.key())
    };
    workstation_action_overlays(state, cx, preferences, &kit, &mut layers);
    let page_body = views::page(state, cx, &kit, &mut layers);
    crate::analysis_views::published_dialog(state, cx, preferences, &kit, &mut layers);
    if state.page == Page::Brain {
        crate::analysis_views::build::dialog(state, cx, preferences, &kit, &mut layers);
    }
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
    let main = rune::row().key("main-area").w_full().h_full().min_h(0.0);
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
                    .pin(
                        Some(0.0),
                        Some(header_bottom),
                        Some(CONTEXT_RAIL_WIDTH),
                        Some(0.0),
                    )
                    .child(
                        rune::el()
                            .key("assistant-scrim")
                            .label("Close Assistant")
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
    workspace_body = workspace_body.child(workstation_context_rail(
        state,
        cx,
        &kit,
        preferences,
        inbox_dock_width,
    ));
    let workspace_shell = rune::col()
        .key("workspace-shell")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .on_layout_tx(State::track_inbox_dock_room)
        .child(workspace_body);
    let main = main.child(workspace_shell);

    if state.connected() && state.page == Page::Brain {
        crate::seed_wizard::view(state, cx, &kit, preferences, &mut layers);
    }
    workstation_settings_fallback(state, cx, &kit, preferences, &mut layers);

    if !state.has_active_confirmation() {
        workspace_overlays(state, cx, preferences, &kit, &mut layers);
        let height = cx
            .layout_size("native-canvas")
            .map_or(480.0, |size| size[1]);
        crate::command_panel::view(state, &kit, preferences, compact_shell, height, &mut layers);
    }

    if !state.general_assistant_inline() {
        layers.extend(crate::inbox::drawer(state, cx, &kit, preferences));
    }
    views::workstation_backend_dialogs(state, cx, &kit, preferences, &mut layers);

    let rail_width = chrome_ui::rail_width(shell_width);
    let base = rune::col()
        .key("app-shell")
        .w_full()
        .h_full()
        .child(venture_shell_header(
            "toolbar",
            workstation_tabs(state, &kit),
            state,
            cx.titlebar_inset(),
            &kit,
            preferences,
        ))
        .child(
            rune::row()
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .child(chrome_ui::product_rail::<State>(
                    Destination::Workstation,
                    rail_width,
                    &kit,
                    State::select_suite_destination,
                ))
                .child(main.w(0.0).grow(1.0)),
        );
    let base = mark_fixture(state, &kit, base);
    let shell = rune_kit::root(base, layers).on_layout_tx(|state: &mut State, rect, tx| {
        state.track_inbox_popout_room(rect, tx);
    });
    let analysis = route == WorkspaceRoute::Assistant;
    native_canvas(shell, cx, preferences, analysis)
}

fn workstation_settings_fallback(
    state: &State,
    cx: &mut Cx<State>,
    kit: &rune_kit::Kit,
    preferences: ViewPreferences,
    layers: &mut Vec<El>,
) {
    if state.settings_open && !state.settings_window.installed() {
        let width = cx
            .layout_size("native-canvas")
            .map_or(640.0, |size| size[0])
            .min(964.0)
            - 24.0;
        layers.extend(crate::ui_components::glass_dialog(
            "workstation-settings",
            "Settings",
            width,
            crate::workstation_settings::page(state, cx, kit),
            true,
            |state: &mut State, _| state.close_workstation_settings(),
            preferences,
            kit,
        ));
    }
}

fn native_canvas(content: El, cx: &Cx<State>, preferences: ViewPreferences, analysis: bool) -> El {
    let [width, height] = cx.layout_size("native-canvas").unwrap_or([1180.0, 780.0]);
    rune::el()
        .key("native-canvas")
        .w_full()
        .h_full()
        .fill(theme::hex(theme::BACKGROUND))
        .transition(Transition::none())
        .child(crate::orbit::workspace_backdrop(
            !preferences.reduced_motion,
            width,
            height,
            analysis && !preferences.matte(),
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
        .child(view.grow(1.0).min_h(0.0))
        .child(
            rune::text("Fixture — synthetic data, boundary effects disabled")
                .key("fixture-marker")
                .font(kit.ty.small)
                .color(kit.c.info.fg)
                .absolute(96.0, 1.0)
                .inert(),
        )
}

pub(crate) const CONTEXT_RAIL_WIDTH: f32 = 54.0;

pub(crate) fn venture_shell_header(
    key: &'static str,
    tabs: El,
    state: &State,
    titlebar_inset: f32,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let side = (titlebar_inset + 12.0).max(56.0);
    let drag_space = || rune::el().min_w(side).grow(1.0).h_full().window_drag();
    let header = rune::row()
        .key(key)
        .h(TOOLBAR_HEIGHT)
        .min_h(TOOLBAR_HEIGHT)
        .w_full()
        .center_y()
        .child(drag_space())
        .child(tabs)
        .child(
            drag_space().child(
                chrome_ui::settings_control::<State>(
                    "open-workstation-settings",
                    state.settings_open,
                    kit,
                    |state, tx| {
                        state.dismiss_workstation_actions(tx);
                        state.host_pulse_open = false;
                        state.open_workstation_settings();
                    },
                )
                .pin(None, Some((TOOLBAR_HEIGHT - 44.0) / 2.0), Some(12.0), None),
            ),
        );
    material::glass(header, GlassSurface::Chrome, preferences).backdrop_blur(0.0)
}

fn workstation_tabs(state: &State, kit: &Kit) -> El {
    let current = state.workspace_route();
    rune::row()
        .key("workspace-navigation")
        .role("navigation")
        .label("Workstation areas")
        .gap(4.0)
        .center_y()
        .children(
            [
                (WorkspaceRoute::Today, "Today"),
                (WorkspaceRoute::Studio, "Data"),
                (WorkspaceRoute::Actors, "Actors"),
                (WorkspaceRoute::Jobs, "Jobs"),
            ]
            .map(|(route, label)| workspace_route_button(state, route, label, kit)),
        )
        .child(
            fleetworks_ui::button::<State>("workspace-areas", "System", kit, |state, tx| {
                state.toggle_workspace_system(tx);
            })
            .expanded(state.workspace_areas_open)
            .focus_selected(WorkspaceRoute::SYSTEM.contains(&current)),
        )
}

fn workstation_page_actions(state: &State, kit: &Kit) -> Option<El> {
    let current = state.workspace_route();
    let mut actions = Vec::new();
    if let Some(point) = state
        .workspace_return
        .as_ref()
        .filter(|point| point.authority == state.origin_revision() && point.route != current)
    {
        actions.push(chrome_ui::icon_button::<State>(
            "workspace-route-return",
            &format!("Back to {}", point.route.title()),
            Glyph::Back,
            false,
            Destination::Workstation.accent(),
            kit,
            State::return_to_workspace_route,
        ));
    }
    if current == WorkspaceRoute::Actors && crate::readiness_cards::actor_catalog_needs_data(state)
    {
        actions.push(workspace_action_button(
            crate::seed_wizard::TRIGGER,
            "Seed actors",
            &icons::SEED,
            crate::readiness_cards::can_seed_actor_catalog(state),
            kit,
            State::open_actor_seed_wizard,
        ));
    }
    if state.workspace_can_inspect() {
        actions.push(
            workspace_action_button(
                "toolbar-inspector",
                "Inspector",
                &icons::OBSERVE,
                true,
                kit,
                State::toggle_workspace_inspector,
            )
            .expanded(state.workspace_inspector_open())
            .shortcut_hint(if cfg!(target_os = "macos") {
                "⌘⌥I"
            } else {
                "Ctrl+Alt+I"
            }),
        );
    }
    (!actions.is_empty()).then(|| {
        rune::row()
            .key("workspace-page-actions")
            .w_full()
            .px(12.0)
            .gap(4.0)
            .justify_end()
            .children(actions)
    })
}

fn workspace_action_button(
    key: &str,
    label: &str,
    glyph: &'static rune::Icon,
    enabled: bool,
    kit: &rune_kit::Kit,
    activate: fn(&mut State, &mut Tx),
) -> El {
    rune_kit::IconButton::new(glyph)
        .control_size(rune_kit::ControlSize::ExtraLarge)
        .variant(rune_kit::IconButtonVariant::Ghost)
        .label(label)
        .help(label)
        .disabled(!enabled)
        .on_press_tx(activate)
        .build(kit)
        .size(44.0, 44.0)
        .key(key.to_owned())
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .on_key(move |state: &mut State, event, tx| {
            if !enabled || event.key != Key::Enter || event.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                activate(state, tx);
            }
            true
        })
}

pub(crate) fn venture_action_caption(control: El, caption: &'static str, kit: &Kit) -> El {
    rune::col().items_center().child(control).child(
        rune::text(caption)
            .font(kit.ty.small)
            .color(kit.c.text_muted)
            .inert()
            .a11y_hidden(),
    )
}

pub(crate) fn venture_action_rail(
    state: &State,
    kit: &Kit,
    preferences: ViewPreferences,
    width: f32,
    inbox: El,
) -> El {
    let search = workspace_action_button(
        "workspace-command-trigger",
        "Search",
        kit.glyph.search,
        true,
        kit,
        State::open_command_panel_from,
    )
    .expanded(state.commands.open)
    .shortcut_hint(if cfg!(target_os = "macos") {
        "⌘K"
    } else {
        "Ctrl+K"
    });
    let controls = rune::col()
        .key("venture-actions")
        .role("complementary")
        .label("Venture actions")
        .padding(4.0)
        .gap(3.0)
        .radius(16.0)
        .items_center()
        .child(inbox)
        .child(venture_action_caption(search, "Search", kit))
        .child(
            rune::el()
                .w(36.0)
                .h(1.0)
                .fill(theme::divider())
                .inert()
                .a11y_hidden(),
        )
        .child(crate::cloud::avatar(state, kit, preferences))
        .child(views::workstation_switcher(state, preferences, kit));
    rune::col()
        .w(width)
        .min_w(width)
        .h_full()
        .pb(TOOLBAR_HEIGHT)
        .center()
        .child(material::glass(controls, GlassSurface::Chrome, preferences).backdrop_blur(0.0))
}

fn workstation_context_rail(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    preferences: ViewPreferences,
    dock_width: Option<f32>,
) -> El {
    let mut rail = rune::row()
        .key("context-rail")
        // The dock needs its final viewport before mounting or restoring content.
        .motion(Spring::NONE)
        .transition(Transition::none())
        .instant_changes()
        .w(dock_width.unwrap_or(0.0) + CONTEXT_RAIL_WIDTH)
        .min_w(dock_width.unwrap_or(0.0) + CONTEXT_RAIL_WIDTH)
        .h_full()
        .min_h(0.0);
    if let Some(width) = dock_width {
        let assistant_health = (state.inbox.tab == crate::inbox::DrawerTab::Assistant)
            .then(|| state.assistant_health())
            .flatten();
        let footer = rune::row()
            .w_full()
            .px(9.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::divider())
            .center_y()
            .gap(6.0)
            .child(host_pulse(state, kit, preferences))
            .child(views::quiet(backend_label(state), kit).grow(1.0).min_w(0.0))
            .children(assistant_health.map(|health| {
                rune::text(health.caption())
                    .label(format!("Assistant {}", health.caption()))
                    .font(kit.ty.text_xsmall_medium)
                    .color(health.tone().fg())
            }));
        rail = rail.child(
            material::glass(
                rune::col()
                    .w(width)
                    .min_w(width)
                    .h_full()
                    .child(
                        crate::inbox::dock(state, cx, kit, preferences, width)
                            .h(0.0)
                            .grow(1.0)
                            .animated_changes(),
                    )
                    .child(footer),
                GlassSurface::Chrome,
                preferences,
            )
            .backdrop_blur(0.0),
        );
    }
    rail.child(venture_action_rail(
        state,
        kit,
        preferences,
        CONTEXT_RAIL_WIDTH,
        venture_action_caption(crate::inbox::bell(state, kit, preferences), "Inbox", kit),
    ))
}

fn workstation_action_overlays(
    state: &State,
    cx: &Cx<State>,
    preferences: ViewPreferences,
    kit: &Kit,
    layers: &mut Vec<El>,
) {
    if state.commands.open || state.venture_search_blocked() {
        return;
    }
    const MENU_WIDTH: f32 = 234.0;
    let [width, height] = cx.layout_size("native-canvas").unwrap_or([640.0, 480.0]);
    let [x, y, _, h] = cx
        .layout_with(views::WORKSTATION_FOLDER_TOGGLE, |rect| rect)
        .unwrap_or([width - 50.0, height / 2.0, 44.0, 44.0]);
    if let Some(panel) = views::workstation_switcher_options(state, preferences, kit) {
        let menu_height = if state.connected() && !state.is_local_backend() {
            206.0
        } else {
            166.0
        };
        let panel = panel.w(MENU_WIDTH).absolute(
            (x - MENU_WIDTH - 8.0).max(8.0),
            (y + h - menu_height).clamp(8.0, (height - menu_height - 12.0).max(8.0)),
        );
        layers.push(
            if state
                .workstation_menu
                .is_some_and(views::WorkstationMenu::pinned)
            {
                panel
                    .modal_tx(true, |state: &mut State, tx| {
                        state.dismiss_workstation_actions(tx);
                    })
                    .modal_click_outside(true)
            } else {
                panel
            },
        );
    }
    if !state.has_active_confirmation() && !state.settings_modal_open() {
        let pulse_top = cx
            .layout_with("toolbar-telemetry", |rect| (rect[1] - 298.0).max(4.0))
            .unwrap_or((y - 210.0).max(4.0));
        host_pulse_overlay(state, pulse_top, preferences, kit, layers);
    }
}

impl State {
    fn workspace_can_inspect(&self) -> bool {
        self.workspace_route() == WorkspaceRoute::Studio
            && !self.studio_app_data_open()
            && self.studio_inspector_available()
    }

    fn workspace_inspector_open(&self) -> bool {
        self.workspace_route() == WorkspaceRoute::Studio
            && !self.studio_app_data_open()
            && self.studio_inspector_open()
    }

    fn toggle_workspace_inspector(&mut self, tx: &mut Tx) {
        if self.workspace_route() == WorkspaceRoute::Studio && !self.studio_app_data_open() {
            self.studio_inspector_toggle(tx);
        }
    }
}

pub(crate) fn backend_label(state: &State) -> String {
    let backend = if state.is_local_backend() {
        "Embedded"
    } else {
        "Gateway"
    };
    let status = match state.connection.status {
        ConnectionStatus::Connected => "online",
        ConnectionStatus::Connecting => "connecting",
        ConnectionStatus::Failed(_) => "unavailable",
        ConnectionStatus::Disconnected => "offline",
    };
    format!("{backend} {status}")
}

pub(crate) fn host_pulse(state: &State, kit: &rune_kit::Kit, preferences: ViewPreferences) -> El {
    let label = backend_label(state);
    let tone = match state.connection.status {
        ConnectionStatus::Connected => theme::StatusTone::Ok,
        ConnectionStatus::Connecting => theme::StatusTone::Warn,
        ConnectionStatus::Failed(_) => theme::StatusTone::Err,
        ConnectionStatus::Disconnected => theme::StatusTone::Neutral,
    };
    let indicator = rune::row()
        .key("workstation-backend-indicator")
        .center_y()
        .gap(6.0)
        .role("status")
        .label(label.clone())
        .help(label.clone())
        .child(ui_components::status_dot(tone, preferences));
    if !state.connected() {
        return indicator.center().size(44.0, 44.0);
    }
    let readings = state.host_resource_readings();
    let description = readings
        .iter()
        .zip(["CPU", "Memory", "Disk"])
        .map(|(reading, label)| {
            format!(
                "{label} {} ({})",
                reading.percentage(),
                reading.pressure().1
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let toggle_pulse = |state: &mut State| {
        state.host_pulse_open = !state.host_pulse_open;
        state.workspace_areas_open = false;
        state.workstation_menu = None;
    };
    let pulse = rune::row()
        .key("toolbar-telemetry")
        .role("button")
        .label("Host Pulse")
        .description(crate::workstation_dashboard::host_pressure_description(
            readings,
        ))
        .help(format!("{label} · {description}"))
        .expanded(state.host_pulse_open)
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .size(44.0, 44.0)
        .gap(3.0)
        .center()
        .radius(12.0)
        .hover(kit.c.layer_03)
        .on_press(toggle_pulse)
        .on_key(move |state: &mut State, event, tx| {
            if event.key != Key::Enter || event.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                toggle_pulse(state);
            }
            true
        })
        .child(indicator)
        .child(chrome_ui::glyph(Glyph::HostPulse, 16.0, kit.c.icon_base));
    material::toolbar_action(pulse, preferences)
}

pub(crate) fn host_pulse_overlay(
    state: &State,
    header: f32,
    preferences: ViewPreferences,
    kit: &rune_kit::Kit,
    layers: &mut Vec<El>,
) {
    if state.host_pulse_open && state.connected() {
        let labels = ["CPU", "Memory", "Disk"];
        let rows =
            labels
                .into_iter()
                .zip(state.host_resource_readings())
                .map(|(label, reading)| {
                    let value = reading
                        .value
                        .map_or_else(|| "Unavailable".to_owned(), |value| format!("{value:.1}%"));
                    views::line(format!("{label} · {value} · {}", reading.pressure().1), kit)
                });
        let snapshot_age = state.host_metrics_observed_at.map_or_else(
            || "No successful host reading".to_owned(),
            |at| format!("Last reading {}", crate::inbox::age_label(state.clock, at)),
        );
        let panel = rune::col()
            .key("host-pulse-details")
            .role("dialog")
            .label("Host Pulse")
            .w(270.0)
            .padding(14.0)
            .gap(8.0)
            .radius(12.0)
            .child(views::heading("Host Pulse", kit))
            .child(views::line(backend_label(state), kit))
            .children(rows)
            .child(views::quiet(snapshot_age, kit))
            .children(
                state
                    .host_metrics_stale_notice()
                    .map(|notice| views::quiet(notice, kit)),
            )
            .child(views::quiet(
                format!(
                    "Connection · {}",
                    crate::readiness_cards::connect_health(state).0
                ),
                kit,
            ))
            .child(views::quiet(
                format!(
                    "Assistant · {}",
                    state
                        .assistant_health()
                        .map_or("Unavailable", |health| health.caption())
                ),
                kit,
            ))
            .child(
                Button::new("Workstation health")
                    .variant(ButtonVariant::Ghost)
                    .on_press_tx(|state: &mut State, tx| {
                        state.venture.open = false;
                        state.open_workspace_route(WorkspaceRoute::Today, tx);
                        state.expand_today_health(tx);
                    })
                    .build(kit),
            )
            .child(
                Button::new("Assistant readiness")
                    .variant(ButtonVariant::Ghost)
                    .on_press(|state: &mut State| {
                        state.host_pulse_open = false;
                        state.open_workstation_settings();
                    })
                    .build(kit),
            );
        layers.push(
            material::glass(panel, GlassSurface::Overlay, preferences)
                .pin(None, Some(header + 4.0), Some(10.0), None)
                .focus_return(if state.inbox_is_docked() && !state.venture.open {
                    "toolbar-telemetry"
                } else {
                    views::WORKSTATION_FOLDER_TOGGLE
                })
                .modal(true, |state: &mut State| state.host_pulse_open = false)
                .modal_click_outside(true),
        );
    }
}

fn workspace_overlays(
    state: &State,
    cx: &Cx<State>,
    preferences: ViewPreferences,
    kit: &rune_kit::Kit,
    layers: &mut Vec<El>,
) {
    if state.commands.open {
        return;
    }
    if state.workspace_areas_open {
        let [width, _] = cx.layout_size("native-canvas").unwrap_or([640.0, 480.0]);
        let left = cx
            .layout_with("workspace-areas", |rect| rect[0])
            .unwrap_or(chrome_ui::rail_width(width) + 12.0)
            .min(width - 214.0);
        let system = rune::col()
            .key("workspace-areas-menu")
            .role("dialog")
            .label("Workstation System")
            .w(206.0)
            .padding(8.0)
            .gap(4.0)
            .children(
                WorkspaceRoute::SYSTEM
                    .into_iter()
                    .map(|route| workspace_route_button(state, route, route.title(), kit)),
            )
            .child(fleetworks_ui::button::<State>(
                "nav-logs",
                "Logs",
                kit,
                |state, tx| {
                    if state.page != Page::Jobs {
                        state.open_workspace_route(WorkspaceRoute::Jobs, tx);
                    }
                    state.workspace_areas_open = false;
                    state.reveal_operational_logs();
                    tx.focus("nav-jobs", tx.focus_visible());
                },
            ));
        layers.push(
            material::glass(system, GlassSurface::Overlay, preferences)
                .absolute(left, workspace_header_bottom(cx) + 4.0)
                .radius(12.0)
                .focus_return("workspace-areas")
                .modal_tx(true, |state: &mut State, tx| {
                    state.workspace_areas_open = false;
                    tx.focus("workspace-areas", tx.focus_visible());
                })
                .modal_click_outside(true),
        );
    }
    if state.workspace_shortcuts_open {
        let content = rune::col()
            .gap(8.0)
            .padding(16.0)
            .children(WorkspaceRoute::WORK.into_iter().map(|route| {
                views::line(
                    format!("{} · {}", route.shortcut_hint(), route.title()),
                    kit,
                )
            }))
            .child(views::quiet(
                "Inbox list · J/K move · Enter inspect · E review",
                kit,
            ));
        layers.extend(ui_components::glass_dialog(
            "workspace-shortcuts",
            "Keyboard shortcuts",
            350.0,
            content,
            true,
            |state: &mut State, _| state.workspace_shortcuts_open = false,
            preferences,
            kit,
        ));
    }
}

impl State {
    fn toggle_workspace_system(&mut self, tx: &mut Tx) {
        self.dismiss_workstation_actions(tx);
        self.host_pulse_open = false;
        self.workspace_areas_open = !self.workspace_areas_open;
        let focus = if self.workspace_areas_open {
            "nav-tools"
        } else {
            "workspace-areas"
        };
        tx.focus(focus, tx.by_keys() || tx.focus_visible());
    }
}

fn workspace_route_button(
    state: &State,
    target: WorkspaceRoute,
    label: &str,
    kit: &rune_kit::Kit,
) -> El {
    let active = state.workspace_route() == target && !state.showing_gateway_setup_page();
    let mut selected = kit.clone();
    selected.c.pressed = theme::hex("#25334b");
    selected.c.text_base = theme::hex(theme::NAV_INK);
    selected.c.icon_base = theme::hex(theme::NAV_MARK);
    let mut builder = SidebarRow::new(label)
        .selected(active)
        .on_select(move |state: &mut State, tx| state.open_workspace_route(target, tx));
    if let Some(status) = sidebar_row_status(state, target.page()) {
        builder = builder.status(status);
    }
    if let Some(badge) = sidebar_row_badge(state, target.page()) {
        builder = builder.badge(badge);
    }
    builder
        .build(if active { &selected } else { kit })
        .w(if WorkspaceRoute::SYSTEM.contains(&target) {
            188.0
        } else {
            74.0
        })
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .key(format!("nav-{}", target.key()))
        .shortcut_hint(target.shortcut_hint())
        .on_key(move |state: &mut State, event, tx| {
            if event.key != Key::Enter || event.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                state.open_workspace_route(target, tx);
            }
            true
        })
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
