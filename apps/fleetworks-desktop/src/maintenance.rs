//! Explicit dataset transfer and confirmed backend maintenance admission.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::sync::OnceLock;

use fleetworks_contracts::context::JobRequestAssociation;
use fleetworks_contracts::context::MutationContext;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::context::ResourceScope;
use fleetworks_contracts::context::WorkstationRequestDetailQuery;
use fleetworks_contracts::readiness::DatasetKind;
use fleetworks_contracts::readiness::DatasetRef;
use fleetworks_contracts::readiness::MaintenanceOperation;
use fleetworks_contracts::readiness::MaintenanceReceipt;
use fleetworks_contracts::readiness::MaintenanceRequest;
use fleetworks_contracts::readiness::ReadinessActionId;
use fleetworks_contracts::readiness::ReadinessCheckId;
use fleetworks_contracts::readiness::ReadinessState;
use fleetworks_contracts::readiness::ACTOR_REINDEX_OPERATION;
use fleetworks_contracts::readiness::ACTOR_SEED_PATH;
use fleetworks_contracts::search::ACTOR_REINDEX_PATH;
use fleetworks_contracts::Client;
use fleetworks_contracts::ClientError;
use fleetworks_contracts::DatasetUpload;
use fleetworks_workstation::native::AcceptedActorReindex;
use fleetworks_workstation::native::NativeContainer;
use fleetworks_workstation::native::PendingActorReindex;
use rune::FileDialogOptions;
use rune::TextEdit;
use rune::Tx;
use serde::Deserialize;
use sha2::Digest;
use sha2::Sha256;

use crate::app::Intent;
use crate::app::Load;
use crate::app::Page;
use crate::app::SeedStage;
use crate::app::State;
use crate::backend;
use crate::backend::JobDetail;
use crate::backend::ReadRequest;
use crate::bundled_datasets;
use crate::bundled_datasets::DatasetPin;
use crate::connection::GatewayEffects;
use crate::connection::RequestTask;
use crate::platform;
use crate::theme::StatusTone;

#[derive(Clone, Debug)]
pub struct LocalDataset {
    pub path: PathBuf,
    pub kind: DatasetKind,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DatasetList {
    pub rows: Vec<DatasetRef>,
    pub truncated: bool,
}

#[derive(Clone, Debug)]
pub struct MaintenanceConfirmation {
    pub operation: MaintenanceOperation,
    pub context: RegisteredContext,
    pub origin_revision: u64,
    pub configuration_revision: u64,
    pub dataset: Option<DatasetRef>,
}

/// Entry for a path on this workstation. The same code validates and uploads a typed or picked
/// file and keeps the source path on this workstation.
pub struct CsvPathPrompt {
    pub kind: DatasetKind,
    pub input: TextEdit,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum CsvSource {
    #[default]
    Local,
    Bundled,
    Github,
}

/// Typed preflight verdict for a maintenance operation, derived from readiness and authority state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MaintenancePreflight {
    Ready,
    Uploading,
    RequestPending,
    PermissionRequired,
    RegistrationRequired,
    ReadinessUnobserved,
    RegistrationContextMismatch,
    ChecksStale,
    ActionDisabled(Option<String>),
    ConfigurationRevisionMissing,
    UnresolvedReindexAttempt,
    ActorCatalogNotSeeded,
    ActorSeedInProgress,
    ActorSeedPaused,
    ActorIndexInProgress,
    ConsumerUnavailable,
    UnsupportedOperation,
}

impl MaintenancePreflight {
    /// Human-readable explanation when an operation cannot start yet.
    #[must_use]
    pub fn disabled_reason(&self) -> Option<String> {
        match self {
            Self::Ready => None,
            Self::PermissionRequired => Some("Backend maintenance permission required".into()),
            Self::RegistrationRequired => Some("Register this workstation first".into()),
            Self::ReadinessUnobserved => {
                Some("Refresh backend checks to observe operation availability".into())
            }
            Self::RegistrationContextMismatch => {
                Some("Refresh checks for the current registered context".into())
            }
            Self::UnsupportedOperation => Some("This maintenance operation is unsupported".into()),
            Self::ChecksStale => Some("The operation observation is stale; refresh checks".into()),
            Self::ActionDisabled(reason) => Some(
                reason
                    .clone()
                    .unwrap_or_else(|| "Backend has not enabled this operation".into()),
            ),
            Self::ConfigurationRevisionMissing => Some(
                "Refresh Profile or Models to confirm the backend configuration revision".into(),
            ),
            Self::UnresolvedReindexAttempt => Some(
                "An unresolved actor index request exists; check request status or clear stale attempt"
                    .into(),
            ),
            Self::ActorCatalogNotSeeded => {
                Some("Complete actor seeding with actors in the database before building the index".into())
            }
            Self::ActorSeedInProgress => Some("An actor seed is already queued or running.".into()),
            Self::ActorSeedPaused => Some("Resume or cancel the paused actor seed in Jobs.".into()),
            Self::ActorIndexInProgress => Some("Actor indexing is already in progress.".into()),
            Self::Uploading => Some("Validating and uploading the selected CSV…".into()),
            Self::RequestPending => {
                Some("A maintenance request is awaiting its acceptance receipt".into())
            }
            Self::ConsumerUnavailable => {
                Some("This gateway has not advertised a durable consumer for this operation".into())
            }
        }
    }

    /// Short status label and semantic tone for action controls, derived from typed state.
    #[must_use]
    pub fn status_label(&self) -> (&'static str, StatusTone) {
        match self {
            Self::Ready => ("Ready", StatusTone::Ok),
            Self::Uploading => ("Upload active", StatusTone::Info),
            Self::RequestPending => ("Request active", StatusTone::Info),
            Self::PermissionRequired => ("No permission", StatusTone::Err),
            Self::RegistrationRequired => ("Register first", StatusTone::Warn),
            Self::ReadinessUnobserved | Self::RegistrationContextMismatch | Self::ChecksStale => {
                ("Refresh checks", StatusTone::Warn)
            }
            Self::ConfigurationRevisionMissing => ("Sync config", StatusTone::Warn),
            Self::UnresolvedReindexAttempt => ("Resolve attempt", StatusTone::Warn),
            Self::ActorCatalogNotSeeded => ("Seed actors first", StatusTone::Warn),
            Self::ActorSeedInProgress => ("Seed in progress", StatusTone::Info),
            Self::ActorSeedPaused => ("Seed paused", StatusTone::Warn),
            Self::ActorIndexInProgress => ("Indexing", StatusTone::Info),
            Self::ActionDisabled(_) => ("Unavailable", StatusTone::Warn),
            Self::ConsumerUnavailable | Self::UnsupportedOperation => {
                ("Unavailable", StatusTone::Err)
            }
        }
    }
}

/// Bounded per-operation current/last accepted job association for the active registered scope.
#[derive(Clone, Debug)]
pub struct OperationJobRecord {
    pub operation: MaintenanceOperation,
    pub job_id: String,
    pub reused: bool,
    pub detail: Option<JobDetail>,
    pub poll_error: Option<String>,
}

const OPERATION_SLOTS: usize = 2;
pub(crate) const SEED_ACTION_KEY: &str = "maintenance-seed";
pub(crate) const BUNDLED_CSV_KEY: &str = "maintenance-bundled-csv";
pub(crate) const GITHUB_CSV_KEY: &str = "maintenance-github-csv";
pub(crate) const GITHUB_CSV_URL_KEY: &str = "maintenance-github-csv-url";
pub(crate) const REINDEX_ACTION_KEY: &str = "maintenance-reindex";
pub(crate) const WORKSTATION_REINDEX_ACTION_KEY: &str = "workstation-build-actor-index";
pub(crate) const CSV_PATH_KEY: &str = "maintenance-csv-path";

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum ActorSeedWizard {
    #[default]
    Closed,
    Draft,
    Submitted,
}

fn operation_slot(operation: MaintenanceOperation) -> Option<usize> {
    match operation {
        MaintenanceOperation::SeedActors => Some(0),
        MaintenanceOperation::ReindexActors => Some(1),
        _ => None,
    }
}

pub struct Maintenance {
    actor_seed_wizard: ActorSeedWizard,
    pub csv_path_prompt: Option<CsvPathPrompt>,
    pub(crate) github_csv_url: Option<TextEdit>,
    csv_source: CsvSource,
    pub local_dataset: Option<LocalDataset>,
    pub datasets: Load<DatasetList>,
    pub upload: Load<DatasetUpload>,
    pub(crate) github_downloading: bool,
    pub selected_dataset: Option<DatasetRef>,
    pub confirmation: Option<MaintenanceConfirmation>,
    pub receipt: Load<MaintenanceReceipt>,
    pub operation_jobs: [Option<OperationJobRecord>; OPERATION_SLOTS],
    pub message: Option<String>,
    pub(crate) active_operation: Option<MaintenanceOperation>,
    pub(crate) pending_preview: Option<MaintenanceOperation>,
    restore_workstation_index_focus: bool,
    pub(crate) seed_accepted_at: Option<String>,
    pub(crate) last_request: Option<MaintenanceRequest>,
    pub(crate) pending_reindex: Option<PendingActorReindex>,
    pub(crate) reindex_association: Option<JobRequestAssociation>,
    pub(crate) upload_revision: u64,
    pub(crate) datasets_revision: u64,
    pub(crate) operation_revision: u64,
    pub(crate) receipt_poll_revisions: [u64; OPERATION_SLOTS],
    pub(crate) upload_request: Option<RequestTask>,
    pub(crate) datasets_request: Option<RequestTask>,
    pub(crate) operation_request: Option<RequestTask>,
    pub(crate) receipt_poll_requests: [Option<RequestTask>; OPERATION_SLOTS],
    pub(crate) reindex_journal_request: Option<RequestTask>,
    pub(crate) reindex_reconcile_request: Option<RequestTask>,
}

impl Default for Maintenance {
    fn default() -> Self {
        Self {
            actor_seed_wizard: ActorSeedWizard::Closed,
            csv_path_prompt: None,
            github_csv_url: None,
            csv_source: CsvSource::default(),
            local_dataset: None,
            datasets: Load::Idle,
            upload: Load::Idle,
            github_downloading: false,
            selected_dataset: None,
            confirmation: None,
            receipt: Load::Idle,
            operation_jobs: [None, None],
            message: None,
            active_operation: None,
            pending_preview: None,
            restore_workstation_index_focus: false,
            seed_accepted_at: None,
            last_request: None,
            pending_reindex: None,
            reindex_association: None,
            upload_revision: 0,
            datasets_revision: 0,
            operation_revision: 0,
            receipt_poll_revisions: [0; OPERATION_SLOTS],
            upload_request: None,
            datasets_request: None,
            operation_request: None,
            receipt_poll_requests: [None, None],
            reindex_journal_request: None,
            reindex_reconcile_request: None,
        }
    }
}

impl Maintenance {
    pub(crate) fn actor_seed_wizard_open(&self) -> bool {
        self.actor_seed_wizard != ActorSeedWizard::Closed
    }

    pub(crate) fn actor_seed_wizard_submitted(&self) -> bool {
        self.actor_seed_wizard == ActorSeedWizard::Submitted
    }

    pub(crate) fn dataset_validation_label(&self, upload: &DatasetUpload) -> String {
        let file_name = match self.csv_source {
            CsvSource::Bundled => "Bundled CSV".into(),
            CsvSource::Github => "GitHub CSV".into(),
            CsvSource::Local => self
                .local_dataset
                .as_ref()
                .and_then(|selection| selection.path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Selected CSV".into()),
        };
        if let Some(rows) = upload.row_count {
            let mut count = rows.to_string();
            let mut separator = count.len();
            while separator > 3 {
                separator -= 3;
                count.insert(separator, ',');
            }
            format!("{file_name} · {count} rows validated")
        } else {
            format!(
                "{file_name} · {} validated bytes",
                upload.dataset.size_bytes
            )
        }
    }

    #[must_use]
    pub fn operation_job(&self, operation: MaintenanceOperation) -> Option<&OperationJobRecord> {
        let slot = operation_slot(operation)?;
        self.operation_jobs[slot].as_ref()
    }

    pub fn set_operation_job(
        &mut self,
        operation: MaintenanceOperation,
        job_id: String,
        reused: bool,
    ) {
        let Some(slot) = operation_slot(operation) else {
            return;
        };
        let keep_detail = self.operation_jobs[slot]
            .as_ref()
            .filter(|existing| existing.job_id == job_id)
            .and_then(|existing| existing.detail.clone());
        self.operation_jobs[slot] = Some(OperationJobRecord {
            operation,
            job_id,
            reused,
            detail: keep_detail,
            poll_error: None,
        });
        self.receipt_poll_requests[slot] = None;
        self.receipt_poll_revisions[slot] = self.receipt_poll_revisions[slot].wrapping_add(1);
    }

    pub(crate) fn forget_operation_job(&mut self, job_id: &str) {
        let Some(slot) = self.operation_jobs.iter().position(|record| {
            record
                .as_ref()
                .is_some_and(|record| record.job_id == job_id)
        }) else {
            return;
        };
        self.operation_jobs[slot] = None;
        self.receipt_poll_requests[slot] = None;
        self.receipt_poll_revisions[slot] = self.receipt_poll_revisions[slot].wrapping_add(1);
    }

    fn observed_after_seed_acceptance(&self, observed_at: &str) -> bool {
        self.seed_accepted_at.as_ref().is_none_or(|accepted| {
            chrono::DateTime::parse_from_rfc3339(observed_at)
                .ok()
                .zip(chrono::DateTime::parse_from_rfc3339(accepted).ok())
                .is_some_and(|(observed, accepted)| observed > accepted)
        })
    }

    pub(crate) fn update_operation_job_detail(
        &mut self,
        operation: MaintenanceOperation,
        job_id: &str,
        detail: JobDetail,
    ) -> bool {
        let Some(slot) = operation_slot(operation) else {
            return false;
        };
        let Some(record) = self.operation_jobs[slot].as_mut() else {
            return false;
        };
        if record.job_id != job_id || detail.job.id != job_id {
            return false;
        }
        let was_active = record
            .detail
            .as_ref()
            .is_none_or(|prev| crate::backend::job_is_active(&prev.job.state));
        let now_active = crate::backend::job_is_active(&detail.job.state);
        record.detail = Some(detail);
        record.poll_error = None;
        was_active && !now_active
    }

    /// Track accepted maintenance jobs until they settle. A paused seed can resume or cancel.
    #[must_use]
    pub fn active_receipt_jobs(&self) -> Vec<(MaintenanceOperation, String)> {
        self.operation_jobs
            .iter()
            .flatten()
            .filter(|record| {
                record.detail.as_ref().is_none_or(|detail| {
                    crate::backend::job_is_active(&detail.job.state)
                        || (record.operation == MaintenanceOperation::SeedActors
                            && detail.job.state == "paused")
                })
            })
            .map(|record| (record.operation, record.job_id.clone()))
            .collect()
    }

    pub(crate) fn busy(&self) -> bool {
        self.upload_request.is_some()
            || self.datasets_request.is_some()
            || self.operation_request.is_some()
            || self.reindex_reconcile_request.is_some()
    }
    pub(crate) fn discard_csv_draft(&mut self) {
        self.csv_path_prompt = None;
        self.pending_preview = None;
        self.upload_request = None;
        self.upload_revision = self.upload_revision.wrapping_add(1);
        self.upload = Load::Idle;
        self.github_downloading = false;
    }

    fn clear_actor_seed_wizard_draft(&mut self) {
        self.discard_csv_draft();
        self.github_csv_url = None;
        self.csv_source = CsvSource::default();
        self.local_dataset = None;
        self.selected_dataset = None;
        if self
            .confirmation
            .as_ref()
            .is_some_and(|confirmation| confirmation.operation == MaintenanceOperation::SeedActors)
        {
            self.confirmation = None;
        }
        self.message = None;
    }

    pub(crate) fn invalidate_origin(&mut self) {
        self.actor_seed_wizard = ActorSeedWizard::Closed;
        self.csv_path_prompt = None;
        self.github_csv_url = None;
        self.csv_source = CsvSource::default();
        self.local_dataset = None;
        self.selected_dataset = None;
        self.datasets = Load::Idle;
        self.upload = Load::Idle;
        self.github_downloading = false;
        self.upload_request = None;
        self.datasets_request = None;
        self.datasets_revision = self.datasets_revision.wrapping_add(1);
        self.active_operation = None;
        self.pending_preview = None;
        self.restore_workstation_index_focus = false;
        self.seed_accepted_at = None;
        self.confirmation = None;
        self.last_request = None;
        self.pending_reindex = None;
        self.reindex_association = None;
        self.operation_request = None;
        self.receipt_poll_requests = [None, None];
        for revision in &mut self.receipt_poll_revisions {
            *revision = revision.wrapping_add(1);
        }
        self.reindex_journal_request = None;
        self.reindex_reconcile_request = None;
        self.operation_revision = self.operation_revision.wrapping_add(1);
        self.receipt = Load::Idle;
        self.operation_jobs = [None, None];
    }
    pub(crate) fn cancel_requests(&mut self) {
        self.upload_request = None;
        self.github_downloading = false;
        self.datasets_request = None;
        self.operation_request = None;
        self.receipt_poll_requests = [None, None];
        self.reindex_journal_request = None;
        self.reindex_reconcile_request = None;
    }
}

impl State {
    pub(crate) fn open_actor_seed_wizard(&mut self, tx: &mut Tx) {
        if self.maintenance.actor_seed_wizard_open()
            || self
                .maintenance_disabled_reason(MaintenanceOperation::SeedActors)
                .is_some()
        {
            return;
        }
        if self.workspace_route() != crate::workspace_navigation::WorkspaceRoute::Actors {
            self.open_workspace_route(crate::workspace_navigation::WorkspaceRoute::Actors, tx);
        }
        if !self.actor_catalog_open {
            return;
        }
        self.maintenance.clear_actor_seed_wizard_draft();
        self.maintenance.actor_seed_wizard = ActorSeedWizard::Draft;
        tx.focus(SEED_ACTION_KEY, tx.by_keys() || tx.focus_visible());
    }

    /// Close during navigation without sending or aborting an admitted maintenance operation.
    pub(crate) fn discard_actor_seed_wizard(&mut self) {
        if !self.maintenance.actor_seed_wizard_open() {
            return;
        }
        self.maintenance.actor_seed_wizard = ActorSeedWizard::Closed;
        self.maintenance.clear_actor_seed_wizard_draft();
    }

    pub(crate) fn dismiss_actor_seed_wizard(&mut self, tx: &mut Tx) {
        if self.maintenance.actor_seed_wizard_open() {
            self.discard_actor_seed_wizard();
            tx.focus(
                if crate::readiness_cards::can_seed_actor_catalog(self) {
                    crate::seed_wizard::TRIGGER
                } else {
                    crate::search_catalog::ACTOR_SEARCH
                },
                tx.by_keys() || tx.focus_visible(),
            );
        }
    }

    pub(crate) fn back_to_actor_seed_source(&mut self, tx: &mut Tx) {
        if !self.maintenance.actor_seed_wizard_open()
            || matches!(self.maintenance.receipt, Load::Loading)
        {
            return;
        }
        self.maintenance.clear_actor_seed_wizard_draft();
        self.maintenance.actor_seed_wizard = ActorSeedWizard::Draft;
        tx.focus(SEED_ACTION_KEY, tx.by_keys() || tx.focus_visible());
    }

    pub(crate) fn enter_actor_seed_csv_path(&mut self, tx: &mut Tx) {
        if !self.actor_seed_wizard_choosing_source() {
            return;
        }
        self.maintenance.clear_actor_seed_wizard_draft();
        self.enter_csv_path(DatasetKind::ActorCatalog, tx);
    }

    pub(crate) fn refresh_actor_seed_checks(&mut self) {
        if matches!(self.maintenance.upload, Load::Ready(_)) {
            self.maintenance.pending_preview = Some(MaintenanceOperation::SeedActors);
        }
        self.refresh_readiness();
        self.backend_read(ReadRequest::Profile);
        self.finish_dataset_preview();
    }

    /// Render the guided dialog around synthetic source or validation state.
    #[doc(hidden)]
    pub fn fixture_show_actor_seed_wizard(&mut self) {
        if self.fixture {
            self.fixture_show_actor_search();
            self.setup_gateway = false;
            self.maintenance.actor_seed_wizard = ActorSeedWizard::Draft;
        }
    }

    pub(crate) fn enter_csv_path(&mut self, kind: DatasetKind, tx: &mut Tx) {
        self.prepare_csv_path_prompt(kind);
        tx.focus(CSV_PATH_KEY, true);
        tx.scroll_into_view(CSV_PATH_KEY);
    }

    fn prepare_csv_path_prompt(&mut self, kind: DatasetKind) {
        if kind != DatasetKind::ActorCatalog {
            return;
        }
        if self
            .maintenance
            .csv_path_prompt
            .as_ref()
            .is_none_or(|prompt| prompt.kind != kind)
        {
            self.maintenance.csv_path_prompt = Some(CsvPathPrompt {
                kind,
                input: TextEdit::new(String::new()),
                error: None,
            });
        }
    }

    pub fn choose_dataset(&mut self, kind: DatasetKind, tx: &mut Tx) {
        if self.maintenance.actor_seed_wizard_open() && !self.actor_seed_wizard_choosing_source() {
            return;
        }
        let Some(operation) = dataset_operation(kind) else {
            return;
        };
        if let Some(reason) = self.maintenance_disabled_reason(operation) {
            self.maintenance.message = Some(reason);
            return;
        }
        if self.maintenance.actor_seed_wizard_open() {
            self.maintenance.github_csv_url = None;
            self.maintenance.upload_revision = self.maintenance.upload_revision.wrapping_add(1);
        }
        self.record(Intent::ChooseDataset { kind });
        if self.fixture {
            return;
        }
        let epoch = self.connection.epoch;
        let origin_revision = self.origin_revision;
        let upload_revision = self.maintenance.upload_revision;
        tx.open_file(
            FileDialogOptions {
                title: format!("Select {} CSV", dataset_kind_label(kind)),
                ..Default::default()
            }
            .filter("CSV", &["csv"]),
            move |state: &mut State, result, tx| {
                if state.connection.epoch != epoch
                    || state.origin_revision != origin_revision
                    || state.maintenance.upload_revision != upload_revision
                {
                    return;
                }
                match result {
                    Ok(Some(path)) => {
                        state.maintenance.csv_path_prompt = None;
                        state.select_local_dataset(path, kind);
                        state.upload_selected_dataset();
                    }
                    Ok(None) => {}
                    Err(_) => state.open_csv_path_prompt(kind, tx),
                }
            },
        );
    }

    /// The chooser is unavailable: let the operator type the path of a local CSV instead.
    pub(crate) fn open_csv_path_prompt(&mut self, kind: DatasetKind, tx: &mut Tx) {
        self.enter_csv_path(kind, tx);
        if let Some(prompt) = &mut self.maintenance.csv_path_prompt {
            prompt.error = Some(
                "The dataset chooser could not open a file. Enter the path of a local CSV instead."
                    .into(),
            );
        }
    }

    pub(crate) fn cancel_csv_path_prompt(&mut self, tx: &mut Tx) {
        let Some(prompt) = self.maintenance.csv_path_prompt.take() else {
            return;
        };
        let opener = match prompt.kind {
            DatasetKind::ActorCatalog => SEED_ACTION_KEY,
            _ => return,
        };
        if self.maintenance.actor_seed_wizard_open() {
            self.maintenance.upload_revision = self.maintenance.upload_revision.wrapping_add(1);
        }
        tx.focus(opener, tx.focus_visible());
        tx.scroll_into_view(opener);
    }

    /// Reuses the picker's selection, validation, upload and confirmation flow for a typed path.
    pub fn submit_csv_path(&mut self) {
        let Some(prompt) = &self.maintenance.csv_path_prompt else {
            return;
        };
        let kind = prompt.kind;
        let Some(operation) = dataset_operation(kind) else {
            return;
        };
        let path = parse_local_csv_path(&prompt.input.text, std::env::var_os("HOME").as_deref())
            .and_then(|path| match self.maintenance_disabled_reason(operation) {
                Some(reason) => Err(reason),
                None => Ok(path),
            });
        match path {
            Ok(path) => {
                self.maintenance.csv_path_prompt = None;
                self.select_local_dataset(path, kind);
                self.upload_selected_dataset();
            }
            Err(error) => {
                if let Some(prompt) = &mut self.maintenance.csv_path_prompt {
                    prompt.error = Some(error);
                }
            }
        }
    }

    pub fn select_local_dataset(&mut self, path: PathBuf, kind: DatasetKind) {
        self.maintenance.csv_source = CsvSource::Local;
        self.maintenance.github_csv_url = None;
        self.maintenance.local_dataset = Some(LocalDataset { path, kind });
        self.maintenance.upload = Load::Idle;
        self.maintenance.selected_dataset = None;
        self.maintenance.pending_preview = None;
        self.maintenance.confirmation = None;
        self.maintenance.message = None;
    }

    fn bundled_dataset_path(&self, kind: DatasetKind) -> Option<PathBuf> {
        if self.fixture {
            let pin = bundled_datasets::pin(kind)?;
            return self
                .fixture_bundled_csv
                .then(|| PathBuf::from("/fixture/datasets").join(&pin.filename));
        }
        bundled_datasets::installed_path(kind)
    }

    fn actor_seed_screen_active(&self) -> bool {
        !self.setup_gateway
            && (self.page == Page::Seed && self.seed_stage == SeedStage::Seed
                || self.actor_seed_wizard_choosing_source())
    }

    fn actor_seed_wizard_choosing_source(&self) -> bool {
        self.page == Page::Brain
            && self.maintenance.actor_seed_wizard == ActorSeedWizard::Draft
            && !matches!(self.maintenance.upload, Load::Loading | Load::Ready(_))
    }

    pub(crate) fn stage_bundled_actor_csv(&mut self) {
        if !self.actor_seed_screen_active() {
            return;
        }
        if let Some(reason) = self.maintenance_disabled_reason(MaintenanceOperation::SeedActors) {
            self.maintenance.message = Some(reason);
            return;
        }
        let kind = DatasetKind::ActorCatalog;
        let Some((path, pin)) = self
            .bundled_dataset_path(kind)
            .zip(bundled_datasets::pin(kind))
        else {
            self.maintenance.message =
                Some("The bundled actor CSV is unavailable. Choose a local CSV.".into());
            return;
        };
        if self.maintenance.actor_seed_wizard_open() {
            self.maintenance.discard_csv_draft();
        } else {
            self.maintenance.csv_path_prompt = None;
        }
        self.select_local_dataset(path, kind);
        self.maintenance.csv_source = CsvSource::Bundled;
        self.request_dataset_upload(Some(pin));
    }

    pub(crate) fn open_github_actor_csv(&mut self, tx: &mut Tx) {
        if !cfg!(any(test, feature = "native-github-dataset")) || !self.actor_seed_screen_active() {
            return;
        }
        if self.maintenance.actor_seed_wizard_open() && self.maintenance.github_csv_url.is_none() {
            self.maintenance.clear_actor_seed_wizard_draft();
        }
        self.maintenance.csv_path_prompt = None;
        self.maintenance.github_csv_url.get_or_insert_with(|| {
            TextEdit::new(
                crate::github_dataset::default_url(DatasetKind::ActorCatalog).unwrap_or_default(),
            )
        });
        tx.scroll_into_view(GITHUB_CSV_URL_KEY);
        tx.focus(GITHUB_CSV_URL_KEY, tx.focus_visible());
    }

    pub(crate) fn github_actor_csv_edited(&mut self) {
        if self.maintenance.csv_source == CsvSource::Github {
            self.maintenance.discard_csv_draft();
            self.maintenance.selected_dataset = None;
            self.cancel_maintenance_confirmation();
        }
    }

    pub(crate) fn download_github_dataset(&mut self, kind: DatasetKind, url: String) {
        let Some(operation) = dataset_operation(kind) else {
            return;
        };
        if !cfg!(any(test, feature = "native-github-dataset")) || !self.actor_seed_screen_active() {
            return;
        }
        if let Some(reason) = self.maintenance_disabled_reason(operation) {
            self.maintenance.message = Some(reason);
            return;
        }
        self.maintenance.discard_csv_draft();
        self.maintenance.csv_source = CsvSource::Github;
        self.maintenance.local_dataset = None;
        self.maintenance.selected_dataset = None;
        self.maintenance.confirmation = None;
        self.maintenance.message = None;
        self.record(Intent::DownloadGithubDataset { kind });
        if self.fixture {
            if self.maintenance.actor_seed_wizard_open()
                && matches!(self.maintenance.upload, Load::Idle)
            {
                self.maintenance.upload = Load::Loading;
            }
            self.finish_fixture_actor_seed_upload();
            return;
        }
        let Some(client) = self.registered_dataset_client() else {
            return;
        };
        let Some(services) = self.services.as_ref() else {
            return;
        };
        self.maintenance.upload = Load::Loading;
        self.maintenance.github_downloading = true;
        self.maintenance.upload_request = services.download_dataset(
            client,
            kind,
            url,
            self.connection.epoch,
            self.maintenance.upload_revision,
            self.origin_revision,
        );
    }

    fn registered_dataset_client(&mut self) -> Option<Client> {
        let client = self.client.as_ref()?;
        let context = self.registration.context.as_ref()?;
        match client.with_registered_context(context) {
            Ok(client) => Some(client),
            Err(error) => {
                self.maintenance.message = Some(error.to_string());
                None
            }
        }
    }

    pub fn upload_selected_dataset(&mut self) {
        self.request_dataset_upload(None);
    }

    fn finish_fixture_actor_seed_upload(&mut self) {
        if self.maintenance.actor_seed_wizard_open()
            && matches!(self.maintenance.upload, Load::Ready(_))
        {
            self.maintenance.pending_preview = Some(MaintenanceOperation::SeedActors);
            self.finish_dataset_preview();
        }
    }

    fn request_dataset_upload(&mut self, pin: Option<&'static DatasetPin>) -> bool {
        if !self.permission(Permission::MaintainBackend)
            || matches!(self.maintenance.upload, Load::Loading)
        {
            return false;
        }
        let Some(selection) = self
            .maintenance
            .local_dataset
            .as_ref()
            .filter(|selection| selection.kind == DatasetKind::ActorCatalog)
            .cloned()
        else {
            return false;
        };
        let intent = Intent::UploadDataset {
            kind: selection.kind,
        };
        if self.fixture {
            if pin.is_some() || self.maintenance.actor_seed_wizard_open() {
                self.maintenance.upload = Load::Loading;
                self.maintenance.upload_revision = self.maintenance.upload_revision.wrapping_add(1);
            }
            self.record(intent);
            self.finish_fixture_actor_seed_upload();
            return true;
        }
        let Some(client) = self.registered_dataset_client() else {
            return false;
        };
        let Some(services) = self.services.as_ref() else {
            return false;
        };
        self.maintenance.upload = Load::Loading;
        self.maintenance.upload_revision = self.maintenance.upload_revision.wrapping_add(1);
        self.maintenance.upload_request = services.upload_dataset(
            client,
            selection,
            pin,
            self.connection.epoch,
            self.maintenance.upload_revision,
            self.origin_revision,
        );
        true
    }

    pub fn refresh_datasets(&mut self) {
        if !self.permission(Permission::ReadBackend) {
            return;
        }
        self.record(Intent::Datasets);
        if self.fixture {
            return;
        }
        let (Some(services), Some(client)) = (&self.services, &self.client) else {
            return;
        };
        if !matches!(self.maintenance.datasets, Load::Ready(_)) {
            self.maintenance.datasets = Load::Loading;
        }
        self.maintenance.datasets_revision = self.maintenance.datasets_revision.wrapping_add(1);
        self.maintenance.datasets_request = services.datasets(
            client.clone(),
            self.connection.epoch,
            self.maintenance.datasets_revision,
        );
    }

    pub fn select_backend_dataset(&mut self, id: &str) {
        let Load::Ready(list) = &self.maintenance.datasets else {
            return;
        };
        let Some(dataset) = list.rows.iter().find(|dataset| dataset.id == id).cloned() else {
            return;
        };
        if dataset.validate().is_err() {
            return;
        }
        self.maintenance.selected_dataset = Some(dataset);
        self.maintenance.confirmation = None;
        self.maintenance.last_request = None;
    }

    #[must_use]
    pub fn maintenance_preflight(&self, operation: MaintenanceOperation) -> MaintenancePreflight {
        let Some(action_id) = action_id(operation) else {
            return MaintenancePreflight::UnsupportedOperation;
        };
        if !self.permission(Permission::MaintainBackend) {
            return MaintenancePreflight::PermissionRequired;
        }
        let Some(context) = &self.registration.context else {
            return MaintenancePreflight::RegistrationRequired;
        };
        let Load::Ready(readiness) = &self.readiness else {
            return MaintenancePreflight::ReadinessUnobserved;
        };
        if readiness.registration.as_ref().is_none_or(|receipt| {
            receipt.registration_id != context.registration_id
                || receipt.revision != context.registration_revision
        }) {
            return MaintenancePreflight::RegistrationContextMismatch;
        }
        for check in &readiness.checks {
            if let Some(action) = check.actions.iter().find(|action| action.id == action_id) {
                let fresh = self.readiness_check_fresh(check);
                if !fresh {
                    return MaintenancePreflight::ChecksStale;
                }
                if !action.allowed {
                    return match (operation, action.disabled_reason.as_deref()) {
                        (MaintenanceOperation::SeedActors, Some("actor_seed_in_progress")) => {
                            MaintenancePreflight::ActorSeedInProgress
                        }
                        (MaintenanceOperation::SeedActors, Some("actor_seed_paused")) => {
                            MaintenancePreflight::ActorSeedPaused
                        }
                        (MaintenanceOperation::ReindexActors, Some("actor_seed_required")) => {
                            MaintenancePreflight::ActorCatalogNotSeeded
                        }
                        _ => MaintenancePreflight::ActionDisabled(action.disabled_reason.clone()),
                    };
                }
                if operation == MaintenanceOperation::SeedActors
                    && !self
                        .maintenance
                        .observed_after_seed_acceptance(&check.observed_at)
                {
                    if let Some(record) = self.maintenance.operation_job(operation) {
                        match record
                            .detail
                            .as_ref()
                            .map(|detail| detail.job.state.as_str())
                        {
                            Some("paused") => return MaintenancePreflight::ActorSeedPaused,
                            Some(state) if !crate::backend::job_is_active(state) => {}
                            _ => return MaintenancePreflight::ActorSeedInProgress,
                        }
                    }
                }
                if self.configuration_revision().is_none() {
                    return MaintenancePreflight::ConfigurationRevisionMissing;
                }
                if operation == MaintenanceOperation::ReindexActors {
                    if self.maintenance.pending_reindex.is_some() {
                        return MaintenancePreflight::UnresolvedReindexAttempt;
                    }
                    let catalog_ready = readiness.checks.iter().any(|check| {
                        check.id == ReadinessCheckId::ActorCatalog
                            && check.state == ReadinessState::Ready
                            && self.readiness_check_fresh(check)
                            && self
                                .maintenance
                                .observed_after_seed_acceptance(&check.observed_at)
                    });
                    if !catalog_ready {
                        return MaintenancePreflight::ActorCatalogNotSeeded;
                    }
                    if check.state == ReadinessState::Running
                        || crate::views::active_actor_reindex(self).is_some()
                        || crate::views::queued_actor_reindex_id(self).is_some()
                    {
                        return MaintenancePreflight::ActorIndexInProgress;
                    }
                }
                if matches!(self.maintenance.upload, Load::Loading) {
                    return MaintenancePreflight::Uploading;
                }
                if self.maintenance.operation_request.is_some()
                    || matches!(self.maintenance.receipt, Load::Loading)
                {
                    return MaintenancePreflight::RequestPending;
                }
                return MaintenancePreflight::Ready;
            }
        }
        MaintenancePreflight::ConsumerUnavailable
    }

    pub fn maintenance_disabled_reason(&self, operation: MaintenanceOperation) -> Option<String> {
        self.maintenance_preflight(operation).disabled_reason()
    }

    pub(crate) fn finish_dataset_preview(&mut self) {
        if let Some(operation) = self.maintenance.pending_preview {
            if self.maintenance_disabled_reason(operation).is_none() {
                self.preview_maintenance(operation);
                self.maintenance.pending_preview = None;
            }
        }
    }

    pub(crate) fn complete_dataset_upload(
        &mut self,
        epoch: u64,
        revision: u64,
        origin_revision: u64,
        kind: DatasetKind,
        result: Result<DatasetUpload, String>,
    ) {
        if self.connection.epoch != epoch
            || self.origin_revision != origin_revision
            || self.maintenance.upload_revision != revision
        {
            return;
        }
        let Some(operation) = dataset_operation(kind) else {
            return;
        };
        self.maintenance.upload_request = None;
        self.maintenance.github_downloading = false;
        match result {
            Ok(upload) if upload.dataset.kind == kind && upload.dataset.validate().is_ok() => {
                self.maintenance.selected_dataset = Some(upload.dataset.clone());
                self.maintenance.upload = Load::Ready(upload);
                self.maintenance.last_request = None;
                self.maintenance.pending_preview = Some(operation);
                self.refresh_readiness();
                self.finish_dataset_preview();
            }
            Ok(_) => {
                self.maintenance.upload =
                    Load::Failed("Gateway returned a dataset for a different purpose".into())
            }
            Err(error) => self.maintenance.upload = Load::Failed(error),
        }
    }

    pub fn preview_maintenance(&mut self, operation: MaintenanceOperation) {
        if let Some(reason) = self.maintenance_disabled_reason(operation) {
            self.maintenance.message = Some(reason);
            return;
        }
        let (Some(context), Some(configuration_revision)) =
            (&self.registration.context, self.configuration_revision())
        else {
            return;
        };
        let dataset = match dataset_kind(operation) {
            Some(kind) => {
                let Some(dataset) = self
                    .maintenance
                    .selected_dataset
                    .as_ref()
                    .filter(|dataset| dataset.kind == kind && dataset.validate().is_ok())
                else {
                    self.maintenance.message =
                        Some("Select and upload a valid CSV for this operation first".into());
                    return;
                };
                Some(dataset.clone())
            }
            None => None,
        };
        self.maintenance.message = None;
        self.maintenance.confirmation = Some(MaintenanceConfirmation {
            operation,
            context: context.clone(),
            origin_revision: self.origin_revision,
            configuration_revision,
            dataset,
        });
        if self.page == Page::Workstation
            && !self.setup_gateway
            && operation == MaintenanceOperation::ReindexActors
        {
            self.confirm_maintenance_dialog = true;
        }
        self.reveal_control("maintenance-confirmation");
    }

    pub fn cancel_maintenance_confirmation(&mut self) {
        self.maintenance.confirmation = None;
        self.confirm_maintenance_dialog = false;
    }

    pub(crate) fn dismiss_maintenance_confirmation(&mut self, tx: &mut Tx) {
        let opener = self
            .maintenance
            .confirmation
            .as_ref()
            .and_then(|confirmation| match confirmation.operation {
                MaintenanceOperation::SeedActors => Some(match self.maintenance.csv_source {
                    CsvSource::Bundled => BUNDLED_CSV_KEY,
                    CsvSource::Github => GITHUB_CSV_KEY,
                    CsvSource::Local => SEED_ACTION_KEY,
                }),
                MaintenanceOperation::ReindexActors if self.confirm_maintenance_dialog => {
                    Some(WORKSTATION_REINDEX_ACTION_KEY)
                }
                MaintenanceOperation::ReindexActors => Some(REINDEX_ACTION_KEY),
                _ => None,
            });
        self.cancel_maintenance_confirmation();
        if let Some(opener) = opener {
            tx.focus(opener, true);
            tx.scroll_into_view(opener);
        }
    }

    /// RuneKit's modal Escape and close callbacks do not receive a transaction.
    pub(crate) fn close_workstation_index_confirmation(&mut self) {
        self.cancel_maintenance_confirmation();
        self.maintenance.restore_workstation_index_focus = true;
        if let Some(ui) = self
            .services
            .as_ref()
            .and_then(|services| services.ui.get())
        {
            ui.wake();
        }
    }

    pub(crate) fn restore_workstation_index_focus(&mut self, tx: &mut Tx) {
        if std::mem::take(&mut self.maintenance.restore_workstation_index_focus)
            && self.page == Page::Workstation
            && !self.setup_gateway
            && !self.has_active_confirmation()
        {
            tx.focus(WORKSTATION_REINDEX_ACTION_KEY, true);
            tx.scroll_into_view(WORKSTATION_REINDEX_ACTION_KEY);
        }
    }

    pub(crate) fn maintenance_confirmation_matches(
        &self,
        confirmation: &MaintenanceConfirmation,
    ) -> bool {
        confirmation.origin_revision == self.origin_revision
            && self.registration.context.as_ref() == Some(&confirmation.context)
            && self
                .configuration_revision()
                .is_none_or(|revision| revision == confirmation.configuration_revision)
            && confirmation.dataset.as_ref().map(|dataset| dataset.kind)
                == dataset_kind(confirmation.operation)
            && confirmation.dataset.as_ref().is_none_or(|dataset| {
                self.maintenance.selected_dataset.as_ref() == Some(dataset)
                    && dataset.validate().is_ok()
            })
    }

    pub(crate) fn maintenance_confirmation_preflight(
        &self,
        operation: MaintenanceOperation,
    ) -> Option<String> {
        if self.configuration_read_pending() {
            return Some("Checking the backend configuration revision…".into());
        }
        self.maintenance_disabled_reason(operation)
    }

    pub fn confirm_maintenance(&mut self) {
        self.submit_confirmed_maintenance();
    }

    pub(crate) fn confirm_actor_seed_wizard(&mut self, tx: &mut Tx) {
        if self.maintenance.actor_seed_wizard != ActorSeedWizard::Draft
            || !self
                .maintenance
                .confirmation
                .as_ref()
                .is_some_and(|confirmation| {
                    confirmation.operation == MaintenanceOperation::SeedActors
                })
        {
            return;
        }
        if self.submit_confirmed_maintenance() {
            self.maintenance.actor_seed_wizard = ActorSeedWizard::Submitted;
            tx.focus(
                crate::seed_wizard::CANCEL,
                tx.by_keys() || tx.focus_visible(),
            );
        }
    }

    fn submit_confirmed_maintenance(&mut self) -> bool {
        if self.maintenance.operation_request.is_some()
            || matches!(self.maintenance.receipt, Load::Loading)
        {
            return false;
        }
        let Some(confirmation) = self.maintenance.confirmation.as_ref() else {
            return false;
        };
        if !self.maintenance_confirmation_matches(confirmation) {
            self.cancel_maintenance_confirmation();
            self.maintenance.message =
                Some("Origin or backend configuration changed; review the operation again".into());
            return false;
        }
        if let Some(reason) = self.maintenance_confirmation_preflight(confirmation.operation) {
            self.maintenance.message = Some(reason);
            return false;
        }
        let confirmation = confirmation.clone();
        self.cancel_maintenance_confirmation();
        self.maintenance.message = None;
        self.submit_maintenance(confirmation, None)
    }

    fn submit_maintenance(
        &mut self,
        confirmation: MaintenanceConfirmation,
        replay: Option<MaintenanceRequest>,
    ) -> bool {
        self.record(Intent::Maintenance {
            operation: confirmation.operation,
        });
        if self.fixture {
            return true;
        }
        let (Some(services), Some(client)) = (&self.services, &self.client) else {
            return false;
        };
        if confirmation.operation == MaintenanceOperation::ReindexActors
            && self.workspaces.container.is_none()
        {
            self.maintenance.message = Some(
                "Protected workstation storage is unavailable; cannot persist actor index attempt"
                    .into(),
            );
            return false;
        }
        let client = match client.with_registered_context(&confirmation.context) {
            Ok(client) => client,
            Err(error) => {
                self.maintenance.message = Some(error.to_string());
                return false;
            }
        };
        self.maintenance.message = None;
        if confirmation.operation == MaintenanceOperation::ReindexActors {
            self.maintenance.reindex_association = None;
        }
        self.maintenance.active_operation = Some(confirmation.operation);
        self.maintenance.receipt = Load::Loading;
        self.maintenance.operation_revision = self.maintenance.operation_revision.wrapping_add(1);
        self.maintenance.operation_request = services.maintenance(
            client,
            self.workspaces.container.clone(),
            self.connection.origin.text.clone(),
            confirmation,
            self.maintenance.last_request.clone(),
            replay,
            self.connection.epoch,
            self.maintenance.operation_revision,
        );
        if self.maintenance.operation_request.is_some() {
            true
        } else {
            self.maintenance.active_operation = None;
            self.maintenance.receipt =
                Load::Failed("Could not submit maintenance. Try again.".into());
            false
        }
    }

    pub(crate) fn restore_actor_reindex(&mut self) {
        if self.fixture
            || self.maintenance.pending_reindex.is_some()
            || self.maintenance.reindex_association.is_some()
            || self.maintenance.reindex_journal_request.is_some()
        {
            return;
        }
        let (Some(services), Some(container), Some(_context)) = (
            &self.services,
            self.workspaces.container.clone(),
            self.registration.context.clone(),
        ) else {
            return;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return;
        };
        let origin = self.connection.origin.text.clone();
        let epoch = self.connection.epoch;
        let origin_revision = self.origin_revision;
        let revision = self.maintenance.operation_revision;
        let task = services.runtime.spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                let pending = container.pending_actor_reindex(&origin)?;
                let accepted = container.accepted_actor_reindex(&origin)?;
                Ok::<_, anyhow::Error>((pending, accepted))
            })
            .await;
            ui.update(move |state, _| {
                if state.connection.epoch != epoch
                    || state.origin_revision != origin_revision
                    || state.maintenance.operation_revision != revision
                {
                    return;
                }
                state.maintenance.reindex_journal_request = None;
                match result {
                    Ok(Ok((pending, accepted))) => {
                        state.apply_restored_actor_reindex_journal(pending, accepted);
                    }
                    _ => {
                        state.maintenance.message = Some(
                            "Could not read protected actor index journal; resolve storage before building the index"
                                .into(),
                        );
                    }
                }
            });
        });
        self.maintenance.reindex_journal_request = Some(RequestTask(task.abort_handle()));
    }

    pub(crate) fn apply_restored_actor_reindex_journal(
        &mut self,
        pending: Option<PendingActorReindex>,
        accepted: Option<AcceptedActorReindex>,
    ) {
        if let Some(pending) = pending {
            self.recover_pending_actor_reindex(pending);
        } else if let Some(accepted) = accepted {
            self.recover_accepted_actor_reindex(accepted);
        }
    }

    pub(crate) fn recover_accepted_actor_reindex(&mut self, accepted: AcceptedActorReindex) {
        if self.registration.context.as_ref() != Some(&accepted.context) {
            return;
        }
        self.maintenance.pending_reindex = None;
        self.maintenance.reindex_association = Some(accepted.association.clone());
        self.maintenance.set_operation_job(
            MaintenanceOperation::ReindexActors,
            accepted.association.job_id.clone(),
            true,
        );
        self.maintenance.message = Some(format!(
            "Recovered accepted job {} for actor index request {}",
            accepted.association.job_id, accepted.request.request_id
        ));
        self.refresh_readiness();
    }

    pub(crate) fn recover_pending_actor_reindex(&mut self, pending: PendingActorReindex) {
        if let Some(job_id) = pending.accepted_job_id.clone() {
            if self.registration.context.as_ref() != Some(&pending.context) {
                return;
            }
            let recovered_origin = fleetworks_contracts::context::JobOrigin::new(
                &pending.context,
                fleetworks_contracts::context::OriginSource::Native,
                pending.request.request_id.clone(),
                String::new(),
                pending
                    .request
                    .context
                    .expected_configuration_revision
                    .unwrap_or_default(),
                Vec::new(),
            );
            let origin = pending.origin;
            let context = pending.context;
            let request = pending.request;
            let association =
                JobRequestAssociation::new(job_id.clone(), recovered_origin, String::new());
            self.maintenance.pending_reindex = None;
            self.maintenance.reindex_association = Some(association.clone());
            self.maintenance.set_operation_job(
                MaintenanceOperation::ReindexActors,
                job_id.clone(),
                true,
            );
            self.maintenance.message = Some(format!(
                "Recovered accepted job {job_id} for actor index request {}",
                request.request_id
            ));
            self.refresh_readiness();
            if !self.fixture {
                if let (Some(services), Some(container)) =
                    (&self.services, self.workspaces.container.clone())
                {
                    services.runtime.spawn(async move {
                        let _ = tokio::task::spawn_blocking(move || {
                            container.record_accepted_actor_reindex_association(
                                &origin,
                                &context,
                                &request,
                                &association,
                            )
                        })
                        .await;
                    });
                }
            }
            return;
        }
        let context_matches = self.registration.context.as_ref() == Some(&pending.context);
        self.maintenance.pending_reindex = Some(pending);
        if context_matches {
            self.reconcile_actor_reindex();
        }
    }

    pub(crate) fn pending_actor_reindex_matches_current(&self) -> bool {
        let Some(pending) = &self.maintenance.pending_reindex else {
            return false;
        };
        let Ok(current_origin) =
            fleetworks_workstation::native::canonical_target_origin(&self.connection.origin.text)
        else {
            return false;
        };
        pending.origin == current_origin
            && self.registration.context.as_ref() == Some(&pending.context)
            && self.configuration_revision()
                == pending.request.context.expected_configuration_revision
    }

    pub fn reconcile_actor_reindex(&mut self) {
        if self.fixture || self.maintenance.reindex_reconcile_request.is_some() {
            return;
        }
        let Some(pending) = self.maintenance.pending_reindex.clone() else {
            return;
        };
        let (Some(services), Some(client), Some(context)) = (
            &self.services,
            &self.client,
            self.registration.context.clone(),
        ) else {
            return;
        };
        let Ok(client) = client.with_registered_context(&context) else {
            return;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return;
        };
        let query = WorkstationRequestDetailQuery::new(
            pending.request.request_id.clone(),
            ACTOR_REINDEX_OPERATION.to_owned(),
            Some(pending.context.registration_id.clone()),
        );
        if query.validate().is_err() {
            self.maintenance.message = Some(
                "Persisted actor index request ID is malformed; clear the stale attempt".into(),
            );
            return;
        }
        let container = self.workspaces.container.clone();
        let origin = self.connection.origin.text.clone();
        let epoch = self.connection.epoch;
        let origin_revision = self.origin_revision;
        let revision = self.maintenance.operation_revision;
        let task = services.runtime.spawn(async move {
            let outcome = client.request_detail(&query).await;
            let cleared = if let Ok(association) = &outcome {
                if valid_reindex_association(&pending, association) {
                    if let Some(container) = container {
                        let origin = origin.clone();
                        let context = pending.context.clone();
                        let request = pending.request.clone();
                        let association = association.clone();
                        tokio::task::spawn_blocking(move || {
                            container.record_accepted_actor_reindex_association(
                                &origin,
                                &context,
                                &request,
                                &association,
                            )
                        })
                        .await
                        .ok()
                        .and_then(|result| result.ok())
                        .is_some()
                    } else {
                        true
                    }
                } else {
                    false
                }
            } else {
                false
            };
            ui.update(move |state, _| {
                if state.connection.epoch != epoch
                    || state.origin_revision != origin_revision
                    || state.maintenance.operation_revision != revision
                {
                    return;
                }
                state.maintenance.reindex_reconcile_request = None;
                match outcome {
                    Ok(association) if cleared => {
                        state.maintenance.pending_reindex = None;
                        state.maintenance.reindex_association = Some(association.clone());
                        state.maintenance.set_operation_job(
                            MaintenanceOperation::ReindexActors,
                            association.job_id.clone(),
                            true,
                        );
                        state.maintenance.message = Some(format!(
                            "Recovered accepted job {} for actor index request {}",
                            association.job_id, association.origin.request_id
                        ));
                        state.refresh_readiness();
                    }
                    Ok(_) => {
                        state.maintenance.message = Some(
                            "Gateway returned a mismatched request-detail record".into(),
                        );
                    }
                    Err(ClientError::Status(404)) => {
                        state.maintenance.message = Some(
                            "Previous actor index request is not recorded on this gateway. Retry the exact request if current, or clear this stale attempt."
                                .into(),
                        );
                    }
                    Err(error) => {
                        state.maintenance.message = Some(format!(
                            "Could not confirm previous actor index request ({error}). Retry checking or clear the stale attempt."
                        ));
                    }
                }
            });
        });
        self.maintenance.reindex_reconcile_request = Some(RequestTask(task.abort_handle()));
    }

    pub fn retry_pending_actor_reindex(&mut self) {
        if self.maintenance.busy() || matches!(self.maintenance.receipt, Load::Loading) {
            return;
        }
        let Some(pending) = self.maintenance.pending_reindex.clone() else {
            return;
        };
        if !self.pending_actor_reindex_matches_current() {
            self.maintenance.message = Some(
                "Unresolved attempt came from an earlier registration or configuration; check request status or clear the stale attempt"
                    .into(),
            );
            return;
        }
        let Some(config_rev) = pending.request.context.expected_configuration_revision else {
            return;
        };
        let confirmation = MaintenanceConfirmation {
            operation: MaintenanceOperation::ReindexActors,
            context: pending.context.clone(),
            origin_revision: self.origin_revision,
            configuration_revision: config_rev,
            dataset: None,
        };
        self.submit_maintenance(confirmation, Some(pending.request));
    }

    pub fn clear_pending_actor_reindex(&mut self) {
        let Some(pending) = self.maintenance.pending_reindex.take() else {
            return;
        };
        self.maintenance.reindex_association = None;
        self.maintenance.message = None;
        if let Load::Failed(_) = self.maintenance.receipt {
            self.maintenance.receipt = Load::Idle;
        }
        if self.fixture {
            return;
        }
        if let (Some(services), Some(container)) =
            (&self.services, self.workspaces.container.clone())
        {
            let origin = pending.origin;
            let request_id = pending.request.request_id;
            services.runtime.spawn(async move {
                let _ = tokio::task::spawn_blocking(move || {
                    container.clear_stale_actor_reindex(&origin, &request_id)
                })
                .await;
            });
        }
    }
}

impl GatewayEffects {
    fn download_dataset(
        &self,
        client: Client,
        kind: DatasetKind,
        url: String,
        epoch: u64,
        revision: u64,
        origin_revision: u64,
    ) -> Option<RequestTask> {
        let ui = self.ui.get()?.clone();
        let task = self.runtime.spawn(async move {
            let result = match crate::github_dataset::download(&url, kind).await {
                Ok(file) => {
                    ui.update(move |state, _| {
                        if state.connection.epoch == epoch
                            && state.origin_revision == origin_revision
                            && state.maintenance.upload_revision == revision
                        {
                            state.maintenance.github_downloading = false;
                        }
                    });
                    let selection = LocalDataset {
                        path: file.path().to_owned(),
                        kind,
                    };
                    let result = upload(&client, selection, None).await;
                    drop(file);
                    result
                }
                Err(error) => Err(error),
            };
            ui.update(move |state, _| {
                state.complete_dataset_upload(epoch, revision, origin_revision, kind, result);
            });
        });
        Some(RequestTask(task.abort_handle()))
    }

    fn upload_dataset(
        &self,
        client: Client,
        selection: LocalDataset,
        pin: Option<&'static DatasetPin>,
        epoch: u64,
        revision: u64,
        origin_revision: u64,
    ) -> Option<RequestTask> {
        let ui = self.ui.get()?.clone();
        let task = self.runtime.spawn(async move {
            let kind = selection.kind;
            let result = upload(&client, selection, pin).await;
            ui.update(move |state, _| {
                state.complete_dataset_upload(epoch, revision, origin_revision, kind, result);
            });
        });
        Some(RequestTask(task.abort_handle()))
    }

    fn datasets(&self, client: Client, epoch: u64, revision: u64) -> Option<RequestTask> {
        let ui = self.ui.get()?.clone();
        let task = self.runtime.spawn(async move {
            let result: Result<DatasetList, _> = client.get("/api/v1/workstation/datasets").await;
            ui.update(move |state, _| {
                if state.connection.epoch != epoch
                    || state.maintenance.datasets_revision != revision
                {
                    return;
                }
                state.maintenance.datasets_request = None;
                match result {
                    Ok(list)
                        if list.rows.len() <= 100
                            && list.rows.iter().all(|dataset| dataset.validate().is_ok()) =>
                    {
                        state.maintenance.datasets = Load::Ready(list);
                    }
                    Ok(_) => {
                        if !matches!(state.maintenance.datasets, Load::Ready(_)) {
                            state.maintenance.datasets = Load::Failed(
                                "Gateway returned an invalid dataset inventory".into(),
                            );
                        } else {
                            state.maintenance.message =
                                Some("Gateway returned an invalid dataset inventory".into());
                        }
                    }
                    Err(error) => {
                        if !matches!(state.maintenance.datasets, Load::Ready(_)) {
                            state.maintenance.datasets = Load::Failed(error.to_string());
                        } else {
                            state.maintenance.message = Some(error.to_string());
                        }
                    }
                };
            });
        });
        Some(RequestTask(task.abort_handle()))
    }

    #[allow(clippy::too_many_arguments)]
    fn maintenance(
        &self,
        client: Client,
        container: Option<Arc<NativeContainer>>,
        origin: String,
        confirmation: MaintenanceConfirmation,
        previous: Option<MaintenanceRequest>,
        replay: Option<MaintenanceRequest>,
        epoch: u64,
        revision: u64,
    ) -> Option<RequestTask> {
        let ui = self.ui.get()?.clone();
        let task = self.runtime.spawn(async move {
            let origin_revision = confirmation.origin_revision;
            let operation = confirmation.operation;
            let origin_for_ui = origin.clone();
            let result = admit_maintenance_request(
                &client,
                container.as_ref(),
                &origin,
                &confirmation,
                previous,
                replay,
            )
            .await;
            ui.update(move |state, _| {
                if state.connection.epoch != epoch
                    || state.origin_revision != origin_revision
                    || state.maintenance.operation_revision != revision
                {
                    return;
                }
                state.maintenance.operation_request = None;
                state.maintenance.active_operation = None;
                match result {
                    Ok(admitted) => {
                        state.apply_maintenance_outcome(operation, admitted, &origin_for_ui)
                    }
                    Err(error) => {
                        state.maintenance.receipt = Load::Failed(error);
                    }
                }
            });
        });
        Some(RequestTask(task.abort_handle()))
    }
}

impl State {
    /// An accepted maintenance job must show up in Jobs without waiting for a UI selection.
    /// This re-reads the current Jobs page under the same registration.
    pub(crate) fn refresh_jobs_after_admission(&mut self) {
        if self.fixture || self.services.is_none() || self.registration.context.is_none() {
            return;
        }
        if self.scoped_jobs.busy() {
            // The read in flight may predate the admission; let the next poll repeat it.
            self.jobs_discovery_at = 0.0;
        } else {
            self.request_jobs(crate::jobs_query::JobsEvent::Poll);
        }
    }

    /// Refresh the bounded set of active actor maintenance receipt job IDs independently of the Jobs
    /// page filter or selection.
    pub(crate) fn poll_maintenance_receipt_jobs(&mut self) -> usize {
        if !self.connected() || !self.permission(Permission::ReadWorkstationActivity) {
            return 0;
        }
        let Some(context) = self.registration.context.clone() else {
            return 0;
        };
        let active = self.maintenance.active_receipt_jobs();
        if active.is_empty() {
            return 0;
        }
        let mut started = 0;
        for (operation, job_id) in active {
            let Some(slot) = operation_slot(operation) else {
                continue;
            };
            if self.maintenance.receipt_poll_requests[slot].is_some() {
                continue;
            }
            if self.fixture {
                self.record(Intent::MaintenanceJobStatus { job_id });
                started += 1;
                continue;
            }
            let (Some(services), Some(client)) = (&self.services, &self.client) else {
                break;
            };
            let Ok(client) = client.with_registered_context(&context) else {
                break;
            };
            let Some(ui) = services.ui.get().cloned() else {
                break;
            };
            let epoch = self.connection.epoch;
            let origin_revision = self.origin_revision;
            self.maintenance.receipt_poll_revisions[slot] =
                self.maintenance.receipt_poll_revisions[slot].wrapping_add(1);
            let revision = self.maintenance.receipt_poll_revisions[slot];
            let context = context.clone();
            let task = services.runtime.spawn(async move {
                let result = backend::read_job_detail(&client, &job_id).await;
                ui.update(move |state, _| {
                    if !state.permission(Permission::ReadWorkstationActivity)
                        || !state
                            .registration
                            .context
                            .as_ref()
                            .is_some_and(|current| current.same_request_context(&context))
                    {
                        if state.maintenance.receipt_poll_revisions[slot] == revision {
                            state.maintenance.receipt_poll_requests[slot] = None;
                        }
                        return;
                    }
                    state.complete_maintenance_job_detail(
                        epoch,
                        origin_revision,
                        operation,
                        revision,
                        &job_id,
                        result,
                    );
                });
            });
            self.maintenance.receipt_poll_requests[slot] = Some(RequestTask(task.abort_handle()));
            started += 1;
        }
        started
    }

    pub(crate) fn complete_maintenance_job_detail(
        &mut self,
        epoch: u64,
        origin_revision: u64,
        operation: MaintenanceOperation,
        revision: u64,
        job_id: &str,
        result: Result<JobDetail, ClientError>,
    ) {
        let Some(slot) = operation_slot(operation) else {
            return;
        };
        if self.connection.epoch != epoch
            || self.origin_revision != origin_revision
            || self.maintenance.receipt_poll_revisions[slot] != revision
        {
            return;
        }
        self.maintenance.receipt_poll_requests[slot] = None;
        match result {
            Ok(detail) => {
                let became_terminal = self
                    .maintenance
                    .update_operation_job_detail(operation, job_id, detail);
                if became_terminal && !self.fixture {
                    self.refresh_readiness();
                    self.refresh_jobs_after_admission();
                }
            }
            Err(ClientError::Status(404)) if operation == MaintenanceOperation::SeedActors => {
                self.maintenance.forget_operation_job(job_id);
                if !self.fixture {
                    self.refresh_readiness();
                }
            }
            Err(error) => {
                if let Some(record) = self.maintenance.operation_jobs[slot].as_mut() {
                    if record.job_id == job_id {
                        record.poll_error = Some(error.to_string());
                    }
                }
            }
        }
    }

    pub(crate) fn apply_maintenance_outcome(
        &mut self,
        operation: MaintenanceOperation,
        admitted: AdmittedMaintenance,
        origin: &str,
    ) {
        self.maintenance.active_operation = None;
        self.maintenance.last_request = admitted.saved_request.clone();
        if operation == MaintenanceOperation::ReindexActors {
            self.maintenance.pending_reindex = admitted.pending_entry;
        }
        match admitted.outcome {
            MaintenanceOutcome::Receipt(receipt) if receipt.already_completed => {
                self.maintenance.message = Some(
                    match receipt.operation {
                        MaintenanceOperation::SeedActors => "This actor dataset is already seeded.",
                        MaintenanceOperation::ReindexActors => {
                            "The actor search index is already built."
                        }
                        _ => "This maintenance operation is already complete.",
                    }
                    .into(),
                );
                self.maintenance.receipt = Load::Ready(receipt);
                self.refresh_readiness();
            }
            MaintenanceOutcome::Receipt(receipt) => {
                if receipt.operation == MaintenanceOperation::SeedActors {
                    self.maintenance.seed_accepted_at = Some(receipt.origin.submitted_at.clone());
                }
                let persisted_association =
                    if receipt.operation == MaintenanceOperation::ReindexActors {
                        self.maintenance.pending_reindex = None;
                        let association = JobRequestAssociation::new(
                            receipt.job_id.clone(),
                            receipt.origin.clone(),
                            String::new(),
                        );
                        self.maintenance.reindex_association = Some(association.clone());
                        Some(association)
                    } else {
                        None
                    };
                self.maintenance.set_operation_job(
                    receipt.operation,
                    receipt.job_id.clone(),
                    receipt.reused,
                );
                self.maintenance.receipt = Load::Ready(receipt.clone());
                self.refresh_readiness();
                self.refresh_jobs_after_admission();
                self.poll_maintenance_receipt_jobs();
                // Promote the pending guard into the bounded accepted-job record only after UI state holds the receipt.
                if let (
                    Some(association),
                    false,
                    Some(services),
                    Some(container),
                    Some(context),
                    Some(request),
                ) = (
                    persisted_association,
                    self.fixture,
                    &self.services,
                    self.workspaces.container.clone(),
                    admitted.saved_context,
                    admitted.saved_request,
                ) {
                    let origin = origin.to_owned();
                    services.runtime.spawn(async move {
                        let _ = tokio::task::spawn_blocking(move || {
                            container.record_accepted_actor_reindex_association(
                                &origin,
                                &context,
                                &request,
                                &association,
                            )
                        })
                        .await;
                    });
                }
            }
            MaintenanceOutcome::Reconciled(association) => {
                self.maintenance.reindex_association = Some(association.clone());
                self.maintenance.set_operation_job(
                    MaintenanceOperation::ReindexActors,
                    association.job_id.clone(),
                    true,
                );
                self.maintenance.message = Some(format!(
                    "Recovered accepted job {} for actor index request {}",
                    association.job_id, association.origin.request_id
                ));
                self.maintenance.receipt = Load::Idle;
                self.refresh_readiness();
                self.poll_maintenance_receipt_jobs();
            }
            MaintenanceOutcome::Failed(error) => {
                self.maintenance.receipt = Load::Failed(error);
            }
        }
    }
}

pub(crate) struct AdmittedMaintenance {
    saved_request: Option<MaintenanceRequest>,
    saved_context: Option<RegisteredContext>,
    pending_entry: Option<PendingActorReindex>,
    outcome: MaintenanceOutcome,
}

async fn admit_maintenance_request(
    client: &Client,
    container: Option<&Arc<NativeContainer>>,
    origin: &str,
    confirmation: &MaintenanceConfirmation,
    previous: Option<MaintenanceRequest>,
    replay: Option<MaintenanceRequest>,
) -> Result<AdmittedMaintenance, String> {
    let prepared = tokio::task::spawn_blocking({
        let confirmation = confirmation.clone();
        let container = container.cloned();
        let origin = origin.to_owned();
        move || {
            prepare_maintenance_attempt(
                &confirmation,
                container.as_deref(),
                &origin,
                previous,
                replay,
            )
        }
    })
    .await
    .map_err(|_| "Maintenance request worker stopped".to_owned())
    .and_then(|result| result);
    let (saved_request, mut pending_entry, request, exact_retry) = match prepared {
        Ok(prepared) => (
            Some(prepared.request.clone()),
            prepared.pending,
            prepared.request,
            prepared.exact_retry,
        ),
        Err(error) => return Err(error),
    };
    let route = match confirmation.operation {
        MaintenanceOperation::SeedActors => ACTOR_SEED_PATH,
        MaintenanceOperation::ReindexActors => ACTOR_REINDEX_PATH,
        _ => return Err("Unsupported maintenance operation".into()),
    };
    let outcome = match client.post::<MaintenanceReceipt>(route, &request).await {
        Ok(receipt) if valid_receipt(&receipt, confirmation, &request) => {
            if confirmation.operation == MaintenanceOperation::ReindexActors
                && receipt.already_completed
            {
                if let Some(container) = container.cloned() {
                    let origin_for_clear = origin.to_owned();
                    let req_for_clear = request.clone();
                    if matches!(
                        tokio::task::spawn_blocking(move || {
                            container.complete_actor_reindex(&origin_for_clear, &req_for_clear)
                        })
                        .await,
                        Ok(Ok(()))
                    ) {
                        pending_entry = None;
                    }
                }
            } else if confirmation.operation == MaintenanceOperation::ReindexActors {
                if let Some(container) = container.cloned() {
                    let origin_for_accept = origin.to_owned();
                    let req_for_accept = request.clone();
                    let job_id = receipt.job_id.clone();
                    if let Ok(Ok(updated)) = tokio::task::spawn_blocking(move || {
                        container.record_accepted_actor_reindex(
                            &origin_for_accept,
                            &req_for_accept,
                            &job_id,
                        )
                    })
                    .await
                    {
                        pending_entry = Some(updated);
                    } else if let Some(entry) = pending_entry.as_mut() {
                        entry.accepted_job_id = Some(receipt.job_id.clone());
                    }
                } else if let Some(entry) = pending_entry.as_mut() {
                    entry.accepted_job_id = Some(receipt.job_id.clone());
                }
            }
            MaintenanceOutcome::Receipt(receipt)
        }
        Ok(_) => MaintenanceOutcome::Failed(
            "Gateway returned an acceptance receipt for a different request".into(),
        ),
        Err(ClientError::Status(status))
            if is_definitive_client_rejection(status)
                && !(confirmation.operation == MaintenanceOperation::ReindexActors
                    && exact_retry
                    && matches!(status, 401 | 403)) =>
        {
            if confirmation.operation == MaintenanceOperation::ReindexActors {
                if let Some(container) = container.cloned() {
                    let origin_for_clear = origin.to_owned();
                    let req_for_clear = request.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        container.complete_actor_reindex(&origin_for_clear, &req_for_clear)
                    })
                    .await;
                }
                pending_entry = None;
            }
            MaintenanceOutcome::Failed(ClientError::Status(status).to_string())
        }
        Err(error) if confirmation.operation == MaintenanceOperation::ReindexActors => {
            reconcile_uncertain_reindex(client, container, origin, &mut pending_entry, error).await
        }
        Err(error) => MaintenanceOutcome::Failed(error.to_string()),
    };
    Ok(AdmittedMaintenance {
        saved_request,
        saved_context: Some(confirmation.context.clone()),
        pending_entry,
        outcome,
    })
}

enum MaintenanceOutcome {
    Receipt(MaintenanceReceipt),
    Reconciled(JobRequestAssociation),
    Failed(String),
}

struct PreparedMaintenance {
    request: MaintenanceRequest,
    pending: Option<PendingActorReindex>,
    exact_retry: bool,
}

#[cfg(test)]
fn prepare_maintenance_request(
    confirmation: &MaintenanceConfirmation,
    container: Option<&NativeContainer>,
    origin: &str,
    previous: Option<MaintenanceRequest>,
    replay: Option<MaintenanceRequest>,
) -> Result<(MaintenanceRequest, Option<PendingActorReindex>), String> {
    prepare_maintenance_attempt(confirmation, container, origin, previous, replay)
        .map(|prepared| (prepared.request, prepared.pending))
}

fn prepare_maintenance_attempt(
    confirmation: &MaintenanceConfirmation,
    container: Option<&NativeContainer>,
    origin: &str,
    previous: Option<MaintenanceRequest>,
    replay: Option<MaintenanceRequest>,
) -> Result<PreparedMaintenance, String> {
    let context = MutationContext::new(&confirmation.context)
        .with_configuration_revision(confirmation.configuration_revision);
    if confirmation.operation == MaintenanceOperation::ReindexActors {
        let container = container.ok_or_else(|| {
            "Protected workstation storage is unavailable; cannot persist actor index attempt"
                .to_owned()
        })?;
        if let Some(pending) = container
            .pending_actor_reindex(origin)
            .map_err(|error| error.to_string())?
        {
            if let Some(job_id) = &pending.accepted_job_id {
                return Err(format!(
                    "Actor index request {} was already accepted as job {job_id}; recover or clear it before starting another build",
                    pending.request.request_id
                ));
            }
            if let Some(replay_request) = replay {
                if pending.request == replay_request && pending.context == confirmation.context {
                    return Ok(PreparedMaintenance {
                        request: pending.request.clone(),
                        pending: Some(pending),
                        exact_retry: true,
                    });
                }
            }
            if pending.request.context == context
                && pending
                    .request
                    .validate(MaintenanceOperation::ReindexActors)
                    .is_ok()
            {
                return Ok(PreparedMaintenance {
                    request: pending.request.clone(),
                    pending: Some(pending),
                    exact_retry: true,
                });
            }
            return Err(
                "Unresolved actor index attempt exists for an earlier registration or configuration; check or clear it first"
                    .to_owned(),
            );
        }
        let exact_retry = replay.is_some();
        let request = match replay {
            Some(request) if request.context == context => {
                request
                    .validate(MaintenanceOperation::ReindexActors)
                    .map_err(|error| error.to_string())?;
                request
            }
            Some(_) => {
                return Err(
                    "Replay request does not match current workstation registration or configuration"
                        .to_owned(),
                );
            }
            None => {
                let id = platform::request_id().map_err(|error| error.to_string())?;
                MaintenanceRequest::for_reindex(id, context).map_err(|error| error.to_string())?
            }
        };
        let entry = container
            .begin_actor_reindex(origin, &confirmation.context, &request)
            .map_err(|error| error.to_string())?;
        return Ok(PreparedMaintenance {
            request,
            pending: Some(entry),
            exact_retry,
        });
    }
    if let Some(previous) = previous {
        if previous.context == context
            && previous.dataset == confirmation.dataset
            && previous.validate(confirmation.operation).is_ok()
        {
            return Ok(PreparedMaintenance {
                request: previous,
                pending: None,
                exact_retry: replay.is_some(),
            });
        }
    }
    let id = platform::request_id().map_err(|error| error.to_string())?;
    let request = match confirmation.operation {
        MaintenanceOperation::SeedActors => MaintenanceRequest::for_seed(
            id,
            context,
            confirmation
                .dataset
                .clone()
                .ok_or_else(|| "Actor catalog dataset required".to_owned())?,
        )
        .map_err(|error| error.to_string())?,
        _ => return Err("Unsupported maintenance operation".into()),
    };
    Ok(PreparedMaintenance {
        request,
        pending: None,
        exact_retry: replay.is_some(),
    })
}

fn valid_receipt(
    receipt: &MaintenanceReceipt,
    confirmation: &MaintenanceConfirmation,
    request: &MaintenanceRequest,
) -> bool {
    (if receipt.already_completed {
        receipt.reused && receipt.job_id.is_empty()
    } else {
        !receipt.job_id.is_empty()
    }) && receipt.operation == confirmation.operation
        && receipt.resource_scope == ResourceScope::Backend
        && receipt.dataset == request.dataset
        && receipt.origin.request_id == request.request_id
        && receipt.origin.registration_id == confirmation.context.registration_id
        && receipt.origin.workspace_id.is_none()
        && receipt.origin.workstation_id == confirmation.context.workstation_id
        && receipt.origin.deployment_id == confirmation.context.deployment_id
        && receipt.origin.configuration_revision == confirmation.configuration_revision
}

fn valid_reindex_association(
    pending: &PendingActorReindex,
    association: &JobRequestAssociation,
) -> bool {
    !association.job_id.is_empty()
        && association.origin.request_id == pending.request.request_id
        && association.origin.deployment_id == pending.context.deployment_id
        && association.origin.workstation_id == pending.context.workstation_id
        && association.origin.workspace_id.is_none()
}

fn is_definitive_client_rejection(status: u16) -> bool {
    (400..500).contains(&status) && !matches!(status, 408 | 409 | 429)
}

async fn reconcile_uncertain_reindex(
    client: &Client,
    container: Option<&Arc<NativeContainer>>,
    origin: &str,
    pending_entry: &mut Option<PendingActorReindex>,
    post_error: ClientError,
) -> MaintenanceOutcome {
    let Some(pending) = pending_entry.clone() else {
        return MaintenanceOutcome::Failed(post_error.to_string());
    };
    let query = WorkstationRequestDetailQuery::new(
        pending.request.request_id.clone(),
        ACTOR_REINDEX_OPERATION.to_owned(),
        Some(pending.context.registration_id.clone()),
    );
    if query.validate().is_ok() {
        if let Ok(association) = client.request_detail(&query).await {
            if valid_reindex_association(&pending, &association) {
                if let Some(container) = container.cloned() {
                    let origin = origin.to_owned();
                    let context = pending.context.clone();
                    let request = pending.request.clone();
                    let association_for_journal = association.clone();
                    let persisted = tokio::task::spawn_blocking(move || {
                        container.record_accepted_actor_reindex_association(
                            &origin,
                            &context,
                            &request,
                            &association_for_journal,
                        )
                    })
                    .await
                    .ok()
                    .and_then(|result| result.ok())
                    .is_some();
                    if persisted {
                        *pending_entry = None;
                    }
                } else {
                    *pending_entry = None;
                }
                return MaintenanceOutcome::Reconciled(association);
            }
        }
    }
    MaintenanceOutcome::Failed(format!(
        "Actor index delivery outcome uncertain ({post_error}). Use Check request or retry exact request."
    ))
}

async fn upload(
    client: &Client,
    selection: LocalDataset,
    pin: Option<&DatasetPin>,
) -> Result<DatasetUpload, String> {
    let kind = selection.kind;
    let cancel = Arc::new(AtomicBool::new(false));
    let _cancel = CancelPreparation(Arc::clone(&cancel));
    let permit = preparation_slots()
        .acquire_owned()
        .await
        .map_err(|_| "CSV preparation is unavailable".to_owned())?;
    let (file, sha256, size) = tokio::task::spawn_blocking(move || {
        // The blocking reader retains capacity even if its awaiting UI task is dropped.
        let _permit = permit;
        open_and_hash_cancellable(selection, &cancel)
    })
    .await
    .map_err(|_| "Dataset verification worker stopped".to_owned())??;
    if pin.is_some_and(|expected| expected.sha256 != sha256 || expected.size_bytes != size) {
        return Err(
            "The bundled CSV failed its integrity check. Choose Local CSV or reinstall Fleetworks."
                .into(),
        );
    }
    client
        .upload_dataset(kind, &sha256, tokio::fs::File::from_std(file), size)
        .await
        .map_err(|error| error.to_string())
}

fn preparation_slots() -> Arc<tokio::sync::Semaphore> {
    static SLOTS: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    Arc::clone(SLOTS.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(1))))
}

struct CancelPreparation(Arc<AtomicBool>);

impl Drop for CancelPreparation {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[cfg(test)]
fn open_and_hash(selection: LocalDataset) -> Result<(std::fs::File, String, u64), String> {
    open_and_hash_cancellable(selection, &AtomicBool::new(false))
}

fn open_and_hash_cancellable(
    selection: LocalDataset,
    cancel: &AtomicBool,
) -> Result<(std::fs::File, String, u64), String> {
    use std::io::Seek;
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::fs::OpenOptionsExt;
    check_preparation_cancelled(cancel)?;
    let metadata = std::fs::symlink_metadata(&selection.path)
        .map_err(|_| "Cannot inspect the selected CSV".to_owned())?;
    let limit = dataset_limit(selection.kind);
    if !selection.path.is_absolute()
        || !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.len() == 0
        || metadata.len() > limit
    {
        return Err("Select a non-empty regular CSV within its purpose's byte limit; symbolic links are rejected".into());
    }
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&selection.path)
        .map_err(|_| "Cannot open the selected CSV".to_owned())?;
    let opened = file
        .metadata()
        .map_err(|_| "Cannot inspect the opened CSV".to_owned())?;
    if metadata.dev() != opened.dev()
        || metadata.ino() != opened.ino()
        || metadata.len() != opened.len()
    {
        return Err("Selected CSV identity changed before it was opened".into());
    }
    fleetworks_contracts::dataset_upload::validate_csv_header(&mut file, selection.kind)
        .map_err(|error| error.to_string())?;
    check_preparation_cancelled(cancel)?;
    file.rewind()
        .map_err(|_| "Cannot rewind the validated CSV".to_owned())?;
    let (sha256, count) = hash_selected_bytes(&mut file, limit, opened.len(), cancel)?;
    file.rewind()
        .map_err(|_| "Cannot rewind the selected CSV".to_owned())?;
    Ok((file, sha256, count))
}

fn check_preparation_cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        return Err("CSV preparation was cancelled".into());
    }
    Ok(())
}

fn hash_selected_bytes(
    file: &mut impl std::io::Read,
    limit: u64,
    expected_size: u64,
    cancel: &AtomicBool,
) -> Result<(String, u64), String> {
    let mut sha = Sha256::new();
    let mut count = 0_u64;
    let mut bytes = vec![0; 64 * 1024];
    loop {
        check_preparation_cancelled(cancel)?;
        let read = file
            .read(&mut bytes)
            .map_err(|_| "Cannot read the selected CSV".to_owned())?;
        if read == 0 {
            break;
        }
        count += read as u64;
        if count > limit {
            return Err("Selected CSV grew beyond its byte limit".into());
        }
        sha.update(&bytes[..read]);
    }
    if count != expected_size {
        return Err("Selected CSV size changed while hashing".into());
    }
    let sha256 = format!("{:x}", sha.finalize());
    Ok((sha256, count))
}

/// Turns text typed by the operator into the local path of a CSV. This only normalizes and
/// rejects obviously wrong input. Existence, file type, symbolic links, size and column checks
/// stay in the shared preparation step, so a typed path gets no weaker treatment than a picked one.
pub(crate) fn parse_local_csv_path(
    raw: &str,
    home: Option<&std::ffi::OsStr>,
) -> Result<PathBuf, String> {
    let mut text = raw.trim();
    for quote in ['"', '\''] {
        if text.len() >= 2 && text.starts_with(quote) && text.ends_with(quote) {
            text = text[1..text.len() - 1].trim();
        }
    }
    if text.is_empty() {
        return Err("Enter the full path of a CSV file on this computer".into());
    }
    if text.contains('\0') || text.chars().any(char::is_control) {
        return Err("The path contains characters that cannot be used".into());
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("://") || lower.starts_with("file:") || lower.starts_with("data:") {
        return Err("Enter a path on this computer, not a URL".into());
    }
    let path = if let Some(rest) = text.strip_prefix("~/") {
        match home {
            Some(home) if !home.is_empty() => PathBuf::from(home).join(rest),
            _ => return Err("Cannot expand ~ here; enter the full path".into()),
        }
    } else {
        PathBuf::from(text)
    };
    if !path.is_absolute() {
        return Err("Enter the full path, starting with /".into());
    }
    let is_csv = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("csv"));
    if !is_csv {
        return Err("The file must end in .csv".into());
    }
    Ok(path)
}

pub fn dataset_kind_label(kind: DatasetKind) -> &'static str {
    match kind {
        DatasetKind::ActorCatalog => "actor catalog",
        _ => "unsupported dataset",
    }
}
pub fn dataset_limit(kind: DatasetKind) -> u64 {
    match kind {
        DatasetKind::ActorCatalog => 256 * 1024 * 1024,
        _ => 0,
    }
}
fn dataset_kind(operation: MaintenanceOperation) -> Option<DatasetKind> {
    match operation {
        MaintenanceOperation::SeedActors => Some(DatasetKind::ActorCatalog),
        _ => None,
    }
}

fn dataset_operation(kind: DatasetKind) -> Option<MaintenanceOperation> {
    match kind {
        DatasetKind::ActorCatalog => Some(MaintenanceOperation::SeedActors),
        _ => None,
    }
}
fn action_id(operation: MaintenanceOperation) -> Option<ReadinessActionId> {
    match operation {
        MaintenanceOperation::SeedActors => Some(ReadinessActionId::SeedActors),
        MaintenanceOperation::ReindexActors => Some(ReadinessActionId::RebuildActorIndex),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
