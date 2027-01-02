//! Native boundary state for the Embedded dataset-analysis service.

use std::collections::HashMap;
use std::collections::HashSet;
use std::future::Future;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use fleetworks_contracts::analysis::AnalysisRequest;
use fleetworks_contracts::analysis::AnalysisResponse;
use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::CsvDelimiter;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetProduct;
use fleetworks_contracts::analysis::DatasetProfile;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ProductStatus;
use fleetworks_contracts::analysis::RunMode;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::analysis::DATASET_ANALYSIS_FEATURE;
use fleetworks_contracts::analysis::MAX_ANALYSIS_FIELD_BYTES;
use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::chat::ChatSourceReference;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::Client;
use fleetworks_contracts::ClientError;
use fleetworks_ui::discovery::Session;
use rune::FileDialogOptions;
use rune::Tx;

use crate::app::Load;
use crate::app::Page;
use crate::app::State;
use crate::backend::ActivityJob;
use crate::cloud::Signal;
use crate::cloud::Source;
use crate::connection::RequestTask;
use crate::data_catalog::CatalogOpener;

const POLL_SECONDS: f64 = 1.0;

pub(crate) const JOB_OPERATION: &str = "dataset_analysis";
pub(crate) const ASK_PRODUCT: &str = "analysis-product-ask-assistant";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DataPage {
    Import,
    Profile,
    OpeningJob,
    Lens(Lens),
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum FieldRole {
    Group,
    Order,
    Target,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ProductView {
    #[default]
    Overview,
    Evidence,
}

#[derive(Default)]
pub(crate) struct CsvImport {
    pub(crate) path: Option<PathBuf>,
    pub(crate) delimiter: CsvDelimiter,
    pub(crate) uploading: bool,
    pub(crate) error: Option<String>,
    pub(crate) headers: Load<Vec<String>>,
    issue_revision: Option<u64>,
}

enum ImportReturn {
    Inbox(Page),
    Workstation(String),
}

pub(crate) struct ProductModal {
    pub(crate) title: String,
    pub(crate) run: Load<AnalysisRun>,
    pub(crate) view: ProductView,
    pub(crate) finding: Option<usize>,
    pub(crate) mark: Option<usize>,
    pub(crate) table: bool,
    pub(crate) compare_finding: Option<usize>,
    from_inbox: bool,
    require_publication: bool,
    job_id: String,
    scope: Option<AnalysisScope>,
    exact_scope: bool,
    lens: Option<Lens>,
    opener: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RunView {
    Analysis,
    Execution,
    Results,
}

/// Keep the path local to one authorized view. Merely painting the default
/// cloud never mutates state or submits a new analysis.
#[derive(Clone, Default)]
pub(crate) struct PatternView {
    pinned: Option<Box<(String, Session)>>,
    pub(crate) collapsed: bool,
}

impl PatternView {
    pub(crate) fn current(&self, pin: &str) -> Option<&Session> {
        self.pinned
            .as_deref()
            .filter(|(saved, _)| saved == pin)
            .map(|(_, session)| session)
    }

    pub(crate) fn edit(&mut self, pin: String) -> Option<&mut Session> {
        if self.collapsed {
            return None;
        }
        if self.current(&pin).is_none() {
            let mut next = self
                .pinned
                .take()
                .map_or_else(Session::default, |boxed| boxed.1);
            next.reset_visualization();
            self.pinned = Some(Box::new((pin, next)));
        }
        self.pinned.as_deref_mut().map(|(_, session)| session)
    }
}

#[derive(Default)]
pub(crate) struct AnalysisState {
    progress: trace::Progress,
    /// A local display preference pinned to the job that was inspected.
    pub(crate) run_view: Option<(String, RunView)>,
    pub(crate) builds: product_build::ProductBuilds,
    pub(crate) exploration: Option<exploration::Exploration>,
    exploration_generation: u64,
    pub(crate) data: Option<DataPage>,
    pub(crate) datasets: Load<Vec<DatasetRef>>,
    pub(crate) profile: Load<DatasetRef>,
    pub(crate) profile_refresh_error: Option<String>,
    pub(crate) workspace: Load<DatasetProfile>,
    pub(crate) workspace_error: Option<String>,
    pub(crate) field_patterns: PatternView,
    pub(crate) field_opener: Option<&'static str>,
    pub(crate) guide_step: usize,
    pub(crate) guide_field: usize,
    pub(crate) other_products_expanded: bool,
    pub(crate) show_all_products: bool,
    pub(crate) product_modal: Option<ProductModal>,
    pub(crate) scope: Option<AnalysisScope>,
    pub(crate) run: Option<AnalysisRun>,
    pub(crate) csv: CsvImport,
    pub(crate) picker: Option<String>,
    pub(crate) fields_open: bool,
    pub(crate) confirmation: bool,
    target_confirmed: bool,
    pub(crate) error: Option<String>,
    pub(crate) job_reading: bool,
    pub(crate) submitting: bool,
    pub(crate) verification_filter: Option<Verification>,
    pub(crate) lens_filter: Option<Lens>,
    pub(crate) expanded: HashSet<usize>,
    pub(crate) evidence: HashMap<String, Load<AnalysisRow>>,
    catalog_request: Option<RequestTask>,
    profile_request: Option<RequestTask>,
    profile_key: Option<DatasetKey>,
    import_request: Option<RequestTask>,
    preview_request: Option<RequestTask>,
    workspace_request: Option<RequestTask>,
    product_request: Option<RequestTask>,
    product_generation: u64,
    product_pin: Option<String>,
    product_inline: bool,
    product_route: Option<crate::workspace_navigation::WorkspaceRoute>,
    restore_product_focus: Option<String>,
    command_request: Option<RequestTask>,
    retry_run: Option<AnalysisRequest>,
    status_request: Option<RequestTask>,
    evidence_requests: HashMap<String, RequestTask>,
    profile_generation: u64,
    workspace_generation: u64,
    run_generation: u64,
    import_generation: u64,
    upload_generation: u64,
    import_issue_revision: u64,
    import_return: Option<ImportReturn>,
    preview_generation: u64,
    next_status_at: f64,
    next_profile_at: f64,
    #[cfg(test)]
    pub(crate) last_request: Option<AnalysisRequest>,
}

impl AnalysisState {
    pub(crate) fn profile_pending(&self) -> bool {
        self.profile_request.is_some()
    }

    pub(crate) fn current_lens(&self) -> Option<Lens> {
        if let Some(DataPage::Lens(lens)) = self.data {
            Some(lens)
        } else {
            None
        }
    }

    pub(crate) fn current_run(&self, lens: Lens) -> Option<&AnalysisRun> {
        self.run.as_ref().filter(|run| {
            (run.lens == lens || (run.mode == RunMode::Full && !lens.is_combined()))
                && self.scope.as_ref() == Some(&run.scope)
        })
    }

    fn stage(&mut self) {
        self.confirmation = false;
        self.error = None;
        self.picker = None;
        self.fields_open = false;
    }

    pub(crate) fn product(&self, lens: Lens) -> Option<&DatasetProduct> {
        let Load::Ready(profile) = &self.workspace else {
            return None;
        };
        profile.products.iter().find(|product| product.lens == lens)
    }

    pub(crate) fn profile_completed(&self) -> bool {
        matches!(&self.workspace, Load::Ready(profile) if profile.status == RunStatus::Completed)
    }

    pub(crate) fn supports_laboratory(&self) -> bool {
        matches!((&self.profile, &self.scope), (Load::Ready(dataset), Some(scope))
            if dataset.key == scope.dataset && dataset.revision == scope.revision
                && !matches!(dataset.key, DatasetKey::Bbk { .. }))
    }

    pub(crate) fn laboratory_open(&self) -> bool {
        self.show_all_products && self.supports_laboratory()
    }

    pub(crate) fn published_product(&self, lens: Lens) -> Option<&str> {
        let scope = self.scope.as_ref()?;
        // A just-completed local run is visible before the background catalog refresh.
        if let Some(run) = self.run.as_ref().filter(|run| {
            run.lens == lens
                && run.scope.dataset == scope.dataset
                && run.scope.revision == scope.revision
                && published(run)
        }) {
            return Some(&run.job_id);
        }
        let Load::Ready(profile) = &self.workspace else {
            return None;
        };
        profile
            .published
            .iter()
            .find(|product| product.lens == lens)
            .map(|product| product.job_id.as_str())
    }

    fn clear_workspace(&mut self) {
        self.workspace_generation = self.workspace_generation.wrapping_add(1);
        self.workspace_request = None;
        self.workspace = Load::Idle;
        self.workspace_error = None;
        self.field_patterns = PatternView::default();
        self.field_opener = None;
        self.guide_step = 0;
        self.guide_field = 0;
        self.other_products_expanded = false;
        self.show_all_products = false;
    }

    #[cfg(test)]
    pub(crate) fn fixture_use_modal_product(&mut self) {
        assert!(
            self.product_modal.is_some(),
            "expected a published product fixture"
        );
        self.product_inline = false;
    }

    #[cfg(test)]
    pub(crate) fn fixture_next_publication(&mut self, job_id: &str) {
        let Load::Ready(current) = &self.profile else {
            panic!("expected the published dataset profile");
        };
        let mut next = current.clone();
        next.revision.push_str("-updated");
        let mut modal = self.product_modal.take().unwrap();
        let Load::Ready(run) = &mut modal.run else {
            panic!("expected a published analysis");
        };
        assert_eq!(run.scope.revision, current.revision);
        run.job_id = job_id.to_owned();
        run.scope.revision.clone_from(&next.revision);
        modal.job_id.clone_from(&run.job_id);
        modal.scope = Some(run.scope.clone());
        self.use_profile(next);
        self.product_modal = Some(modal);
    }

    fn use_profile(&mut self, profile: DatasetRef) {
        if self
            .scope
            .as_ref()
            .is_none_or(|scope| scope.dataset != profile.key || scope.revision != profile.revision)
        {
            self.clear_workspace();
            self.retry_run = None;
            self.target_confirmed = false;
            self.scope = Some(AnalysisScope::new(
                profile.key.clone(),
                profile.revision.clone(),
            ));
        }
        if let Load::Ready(datasets) = &mut self.datasets {
            if let Some(current) = datasets.iter_mut().find(|item| item.key == profile.key) {
                current.clone_from(&profile);
            }
        }
        self.profile = Load::Ready(profile);
        self.stage();
    }

    fn set_run(&mut self, run: AnalysisRun) {
        if self.product_modal.is_none()
            && self
                .run
                .as_ref()
                .is_none_or(|old| old.job_id != run.job_id || old.scope != run.scope)
        {
            self.clear_findings();
        }
        self.run = Some(run);
    }

    fn clear_findings(&mut self) {
        self.expanded.clear();
        self.evidence.clear();
        self.evidence_requests.clear();
        self.verification_filter = None;
        self.lens_filter = None;
    }

    fn displayed_run(&self) -> Option<&AnalysisRun> {
        if let Some(modal) = &self.product_modal {
            match &modal.run {
                Load::Ready(run) => Some(run),
                _ => None,
            }
        } else {
            self.run.as_ref()
        }
    }
}

pub(crate) fn active(run: &AnalysisRun) -> bool {
    matches!(run.status, RunStatus::Queued | RunStatus::Running)
}

pub(crate) fn published(run: &AnalysisRun) -> bool {
    run.status == RunStatus::Completed
        && [Stage::Verify, Stage::Publish].into_iter().all(|stage| {
            run.receipts.iter().any(|receipt| {
                receipt.stage == stage
                    && receipt.status == fleetworks_contracts::analysis::StageStatus::Complete
            })
        })
}

pub(crate) fn lens_stage(lens: Lens) -> Stage {
    match lens {
        Lens::Spectrum => Stage::Extract,
        Lens::Sentinel => Stage::Vet,
        Lens::Nexus => Stage::Organize,
        _ => Stage::Analyze,
    }
}

pub(crate) fn prerequisite(lens: Lens, scope: &AnalysisScope) -> Option<&'static str> {
    match lens {
        Lens::Ensemble if scope.group_field.is_none() => Some("Choose a group field"),
        Lens::Pulse if scope.order_field.is_none() => Some("Choose an ordered field"),
        Lens::ChangeInvestigation => {
            let (Some(order), Some(group), Some(measure)) =
                (&scope.order_field, &scope.group_field, &scope.target_field)
            else {
                return Some("Choose a date, group, and measure field");
            };
            (order == group || order == measure || group == measure)
                .then_some("Choose a different field for each role")
        }
        lens if lens.requires_target() && scope.target_field.is_none() => {
            Some("Choose a target field")
        }
        _ => None,
    }
}

fn imported_title(path: &Path) -> String {
    let source = path.file_name().and_then(|value| value.to_str());
    let mut title = String::new();
    for ch in source
        .into_iter()
        .flat_map(str::chars)
        .filter(|ch| !ch.is_control())
    {
        if title.len() + ch.len_utf8() > MAX_ANALYSIS_FIELD_BYTES {
            break;
        }
        title.push(ch);
    }
    let title = title.trim();
    if title.is_empty() {
        "Ingested dataset".to_owned()
    } else {
        title.to_owned()
    }
}

fn analysis_import_error(error: ClientError) -> String {
    match error {
        ClientError::Status(422) => "CSV validation failed. Check that the file is UTF-8, has a header row, and uses the selected delimiter, then try again.".to_owned(),
        ClientError::RequestTooLarge => "This file exceeds the 1 GiB upload limit.".to_owned(),
        ClientError::InvalidRequest => "Choose a readable, nonempty CSV or TSV file.".to_owned(),
        ClientError::Status(401 | 403) => "Workstation access changed. Reconnect the authorized Embedded folder before retrying.".to_owned(),
        ClientError::Status(409 | 429 | 507) => "The companion could not admit the import. Wait for other imports and check available storage before retrying.".to_owned(),
        ClientError::Transport | ClientError::Timeout => "The companion did not confirm the import. Reconnect and check Data before retrying the file.".to_owned(),
        _ => format!("CSV ingestion failed ({error}). Check the Embedded connection and retry."),
    }
}

impl State {
    /// Gate discovery on the registered local companion's feature metadata.
    pub(crate) fn analysis_supported(&self) -> bool {
        self.apps_supported()
            && self
                .connection
                .capabilities
                .as_ref()
                .is_some_and(|capabilities| {
                    capabilities
                        .features
                        .iter()
                        .any(|feature| feature == DATASET_ANALYSIS_FEATURE)
                })
    }

    pub(crate) fn analysis_can_import(&self) -> bool {
        self.analysis_supported() && self.permission(Permission::MaintainBackend)
    }

    pub(crate) fn analysis_can_run(&self) -> bool {
        self.analysis_supported() && self.permission(Permission::SubmitInteractive)
    }

    pub(crate) fn analysis_can_cancel(&self, status: RunStatus) -> bool {
        self.analysis_supported()
            && match status {
                RunStatus::Queued => self.permission(Permission::CancelJob),
                RunStatus::Running => self.permission(Permission::StopJob),
                _ => false,
            }
    }

    pub(crate) fn registered_analysis_launch<T, Fut>(
        &self,
        call: impl FnOnce(Client) -> Fut,
        apply: impl FnOnce(&mut State, Result<T, String>) + Send + 'static,
    ) -> Option<RequestTask>
    where
        T: Send + 'static,
        Fut: Future<Output = Result<T, String>> + Send + 'static,
    {
        if self.fixture {
            return None;
        }
        let services = self.services.as_ref()?;
        let ui = services.ui.get().cloned()?;
        let context = self.registration.context.clone()?;
        let client = self
            .client
            .as_ref()?
            .with_registered_context(&context)
            .ok()?;
        let epoch = self.connection.epoch;
        let origin = self.origin_revision();
        let call = call(client);
        let task = services.runtime.spawn(async move {
            let result = call.await;
            ui.update(move |state, _| {
                if state.connection.epoch == epoch
                    && state.origin_revision() == origin
                    && state.registration.context.as_ref().is_some_and(|current| {
                        current.workstation_id == context.workstation_id
                            && current.same_request_context(&context)
                    })
                {
                    apply(state, result);
                }
            });
        });
        Some(RequestTask(task.abort_handle()))
    }

    fn analysis_request(
        &mut self,
        request: AnalysisRequest,
        apply: impl FnOnce(&mut State, Result<AnalysisResponse, String>) + Send + 'static,
    ) -> Option<RequestTask> {
        #[cfg(test)]
        if self.fixture {
            self.analysis.last_request = Some(request.clone());
        }
        if !self.analysis_supported() {
            return None;
        }
        self.registered_analysis_launch(
            move |client| async move {
                client
                    .analysis(request)
                    .await
                    .map_err(|error| error.to_string())
            },
            apply,
        )
    }

    pub(crate) fn refresh_analysis_catalog(&mut self) {
        if !self.analysis_supported() || self.fixture || self.analysis.catalog_request.is_some() {
            return;
        }
        let retain = matches!(self.analysis.datasets, Load::Ready(_));
        self.data_catalog.refresh_error = None;
        if !retain {
            self.analysis.datasets = Load::Loading;
        }
        self.analysis.catalog_request =
            self.analysis_request(AnalysisRequest::List, move |state, result| {
                state.analysis.catalog_request = None;
                match result {
                    Ok(AnalysisResponse::Datasets(datasets)) => {
                        state.accept_analysis_catalog(datasets);
                    }
                    Err(error) => state.fail_analysis_catalog_refresh(retain, error),
                    _ => state.fail_analysis_catalog_refresh(
                        retain,
                        "Dataset catalog unavailable".to_owned(),
                    ),
                }
            });
        if self.analysis.catalog_request.is_none() {
            self.fail_analysis_catalog_refresh(retain, "Dataset catalog unavailable".to_owned());
        }
    }

    pub(crate) fn accept_analysis_catalog(&mut self, datasets: Vec<DatasetRef>) {
        self.analysis.datasets = Load::Ready(datasets);
        self.retire_changed_analysis_assistant_sources();
    }

    fn fail_analysis_catalog_refresh(&mut self, retain: bool, error: String) {
        if retain {
            self.data_catalog.refresh_error = Some(error);
        } else {
            self.analysis.datasets = Load::Failed(error);
        }
    }

    pub(crate) fn analysis_data_back_label(&self) -> &'static str {
        match &self.analysis.import_return {
            Some(ImportReturn::Inbox(_)) => "Back to Inbox",
            Some(ImportReturn::Workstation(_)) => "Back to Workstation",
            None => "Back to Data",
        }
    }

    pub(crate) fn close_analysis_data(&mut self, tx: &mut Tx) {
        self.analysis.data = None;
        self.hide_analysis_exploration();
        self.analysis.stage();
        self.analysis.preview_request = None;
        self.analysis.import_generation = self.analysis.import_generation.wrapping_add(1);
        if !self.analysis.csv.uploading && self.analysis.csv.issue_revision.is_none() {
            self.analysis.csv = CsvImport::default();
        }
        self.refresh_analysis_catalog();
        let opener = self.data_catalog.analysis_opener.take();
        match self.analysis.import_return.take() {
            Some(ImportReturn::Inbox(page)) => {
                self.navigate_destination(page, tx);
                if !self.restore_suspended_inbox(tx) {
                    tx.focus(
                        self.shell_focus_anchor(),
                        tx.by_keys() || tx.focus_visible(),
                    );
                }
            }
            Some(ImportReturn::Workstation(opener)) => {
                self.navigate_destination(Page::Workstation, tx);
                if self.analysis_import_issue().is_some() {
                    tx.scroll_into_view(opener.clone());
                    tx.focus(opener, tx.by_keys() || tx.focus_visible());
                } else {
                    tx.focus("workspace-areas", tx.by_keys() || tx.focus_visible());
                }
            }
            None => {
                self.workspace_destination =
                    Some(crate::workspace_navigation::WorkspaceRoute::Studio);
                self.restore_data_catalog(opener.as_ref(), tx);
            }
        }
    }

    /// A local import issue is only available to the current registered workspace.
    pub(crate) fn analysis_import_issue(&self) -> Option<(u64, &str)> {
        if !self.analysis_can_import() || self.registration.context.is_none() {
            return None;
        }
        let csv = &self.analysis.csv;
        let detail = csv.error.as_deref().or(match &csv.headers {
            Load::Failed(detail) => Some(detail.as_str()),
            _ => None,
        })?;
        Some((csv.issue_revision?, detail))
    }

    fn record_analysis_import_issue(&mut self) {
        let revision = self.analysis.import_issue_revision.wrapping_add(1);
        self.analysis.import_issue_revision = revision;
        self.analysis.csv.issue_revision = Some(revision);
    }

    pub(crate) fn repair_analysis_import_from_inbox(
        &mut self,
        revision: u64,
        opener: String,
        tx: &mut Tx,
    ) {
        if self.analysis_import_issue().map(|(id, _)| id) != Some(revision) {
            return;
        }
        let page = self.page;
        self.suspend_inbox_for_destination(opener);
        self.show_analysis_import(Some(ImportReturn::Inbox(page)), tx);
    }

    pub(crate) fn repair_analysis_import_from_workstation(
        &mut self,
        revision: u64,
        opener: String,
        tx: &mut Tx,
    ) {
        if self.analysis_import_issue().map(|(id, _)| id) == Some(revision) {
            self.show_analysis_import(Some(ImportReturn::Workstation(opener)), tx);
        }
    }

    pub(crate) fn open_analysis_import(&mut self, tx: &mut Tx) {
        self.show_analysis_import(None, tx);
    }

    fn show_analysis_import(&mut self, return_to: Option<ImportReturn>, tx: &mut Tx) {
        if !self.analysis_can_import() {
            return;
        }
        self.open_workspace_route(crate::workspace_navigation::WorkspaceRoute::Studio, tx);
        self.data_catalog.analysis_opener = Some(CatalogOpener::Ingest);
        self.analysis.data = Some(DataPage::Import);
        self.analysis.import_generation = self.analysis.import_generation.wrapping_add(1);
        self.analysis.import_return = return_to;
        if !self.analysis.csv.uploading && self.analysis.csv.issue_revision.is_none() {
            self.analysis.csv = CsvImport::default();
        }
        tx.focus("analysis-choose-csv", tx.by_keys() || tx.focus_visible());
    }

    pub(crate) fn choose_analysis_csv(&mut self, tx: &mut Tx) {
        if !self.analysis_can_import()
            || self.analysis.data != Some(DataPage::Import)
            || self.analysis.csv.uploading
            || self.fixture
        {
            return;
        }
        let epoch = self.connection.epoch;
        let origin = self.origin_revision();
        let generation = self.analysis.import_generation;
        tx.open_file(
            FileDialogOptions {
                title: "Choose a dataset CSV".into(),
                ..Default::default()
            }
            .filter("CSV or TSV", &["csv", "tsv"]),
            move |state: &mut State, result, tx| {
                if state.connection.epoch != epoch
                    || state.origin_revision() != origin
                    || state.analysis.import_generation != generation
                    || state.analysis.data != Some(DataPage::Import)
                {
                    return;
                }
                match result {
                    Ok(Some(path)) => {
                        state.analysis.csv.path = Some(path);
                        state.analysis.csv.error = None;
                        state.analysis.csv.issue_revision = None;
                        state.preview_analysis_csv();
                        tx.focus("analysis-import-submit", tx.focus_visible());
                    }
                    Ok(None) => {}
                    Err(_) => {
                        state.analysis.csv.error =
                            Some("Could not open the CSV file chooser".to_owned())
                    }
                }
            },
        );
    }

    pub(crate) fn set_analysis_delimiter(&mut self, delimiter: CsvDelimiter) {
        if !self.analysis.csv.uploading && self.analysis.csv.delimiter != delimiter {
            self.analysis.csv.delimiter = delimiter;
            self.analysis.csv.error = None;
            self.analysis.csv.issue_revision = None;
            self.preview_analysis_csv();
        }
    }

    fn preview_analysis_csv(&mut self) {
        self.analysis.preview_request = None;
        self.analysis.preview_generation = self.analysis.preview_generation.wrapping_add(1);
        let Some(path) = self.analysis.csv.path.clone() else {
            self.analysis.csv.headers = Load::Idle;
            return;
        };
        let delimiter = self.analysis.csv.delimiter;
        let generation = self.analysis.preview_generation;
        self.analysis.csv.headers = Load::Loading;
        self.analysis.preview_request = self.registered_analysis_launch(
            |_| import_preview::read(path, delimiter),
            move |state, result| {
                if state.analysis.preview_generation != generation
                    || state.analysis.data != Some(DataPage::Import)
                {
                    return;
                }
                state.analysis.preview_request = None;
                state.analysis.csv.headers = match result {
                    Ok(headers) => Load::Ready(headers),
                    Err(error) => {
                        if error == import_preview::INVALID_ENCODING
                            && !state.analysis.csv.uploading
                            && state.analysis.csv.issue_revision.is_none()
                        {
                            state.record_analysis_import_issue();
                        }
                        Load::Failed(error)
                    }
                };
            },
        );
        if self.analysis.preview_request.is_none() {
            self.analysis.csv.headers = Load::Idle;
        }
    }

    pub(crate) fn submit_analysis_csv(&mut self) {
        if !self.analysis_can_import()
            || self.analysis.data != Some(DataPage::Import)
            || self.analysis.csv.uploading
            || self.fixture
        {
            return;
        }
        let Some(path) = self.analysis.csv.path.clone() else {
            return;
        };
        let title = imported_title(&path);
        let delimiter = self.analysis.csv.delimiter;
        let generation = self.analysis.import_generation;
        self.analysis.upload_generation = self.analysis.upload_generation.wrapping_add(1);
        let upload = self.analysis.upload_generation;
        self.analysis.csv.uploading = true;
        self.analysis.csv.error = None;
        self.analysis.csv.issue_revision = None;
        self.analysis.import_request = self.registered_analysis_launch(
            move |client| async move {
                let file = tokio::fs::OpenOptions::new()
                    .read(true)
                    // A path replaced by a pipe must not stall the chooser's upload task.
                    .custom_flags(libc::O_NONBLOCK)
                    .open(path)
                    .await
                    .map_err(|_| "The selected CSV could not be opened".to_owned())?;
                client
                    .upload_analysis_csv(file, title, delimiter)
                    .await
                    .map_err(analysis_import_error)
            },
            move |state, result| {
                if state.analysis.upload_generation != upload {
                    return;
                }
                state.analysis.csv.uploading = false;
                state.analysis.import_request = None;
                match result {
                    Ok(profile) => {
                        state.cloud.record(
                            Source::Studio,
                            Signal::Transfer,
                            "CSV imported",
                            profile.row_count.unwrap_or_default(),
                            state.clock,
                        );
                        if state.page == Page::Brain
                            && state.analysis.data == Some(DataPage::Import)
                            && state.analysis.import_generation == generation
                        {
                            state.analysis.profile_key = Some(profile.key.clone());
                            state.analysis.use_profile(profile);
                            state.analysis.data = Some(DataPage::Profile);
                            state.refresh_dataset_profile();
                            state.reveal_control("analysis-profile-title");
                        }
                        state.analysis.csv = CsvImport::default();
                        state.refresh_analysis_catalog();
                    }
                    Err(error) => {
                        state.cloud.record(
                            Source::Studio,
                            Signal::Warning,
                            "Import not confirmed",
                            0,
                            state.clock,
                        );
                        state.analysis.csv.error = Some(error);
                        state.record_analysis_import_issue();
                    }
                }
            },
        );
        if self.analysis.import_request.is_some() {
            self.cloud.record(
                Source::Studio,
                Signal::Transfer,
                "Importing CSV",
                0,
                self.clock,
            );
        } else {
            self.analysis.csv.uploading = false;
            self.analysis.csv.error = Some(
                "CSV ingestion is unavailable. Check the Embedded connection and retry.".to_owned(),
            );
            self.record_analysis_import_issue();
        }
    }

    pub(crate) fn cancel_analysis_csv(&mut self, tx: &mut Tx) {
        if !self.analysis_can_import() || !self.analysis.csv.uploading {
            return;
        }
        // Dropping the task also drops the client's staged-upload guard. An
        // already committed import remains content-addressed in the catalog.
        self.analysis.upload_generation = self.analysis.upload_generation.wrapping_add(1);
        self.analysis.import_request = None;
        self.analysis.csv.uploading = false;
        self.cloud.record(
            Source::Studio,
            Signal::Warning,
            "Import interrupted",
            0,
            self.clock,
        );
        self.analysis.csv.error = Some(
            "Import interrupted. Check Data for a completed import or retry this file.".to_owned(),
        );
        self.record_analysis_import_issue();
        self.refresh_analysis_catalog();
        tx.focus("analysis-choose-csv", tx.by_keys() || tx.focus_visible());
    }

    pub(crate) fn open_analysis_profile(&mut self, key: DatasetKey, tx: &mut Tx) {
        if !self.analysis_supported() {
            return;
        }
        use crate::workspace_navigation::WorkspaceRoute;
        self.open_workspace_route(WorkspaceRoute::Studio, tx);
        self.data_catalog.analysis_opener = Some(CatalogOpener::Dataset(key.clone()));
        self.analysis.data = Some(DataPage::Profile);
        self.select_analysis_dataset(key);
        tx.focus("analysis-data-back", tx.focus_visible());
    }

    pub(crate) fn select_analysis_dataset(&mut self, key: DatasetKey) {
        self.read_analysis_dataset(key, false);
    }

    pub(crate) fn refresh_actor_dataset(&mut self) {
        if self.analysis.data == Some(DataPage::Profile)
            && matches!(&self.analysis.profile, Load::Ready(dataset) if dataset.key == DatasetKey::Actors)
            && !self.analysis.profile_pending()
        {
            self.read_analysis_dataset(DatasetKey::Actors, true);
            if !self.fixture && !self.readiness_pending() {
                self.refresh_readiness();
            }
        }
    }

    fn read_analysis_dataset(&mut self, key: DatasetKey, retain: bool) {
        if !self.analysis_supported() {
            return;
        }
        self.analysis.stage();
        self.analysis.profile_generation = self.analysis.profile_generation.wrapping_add(1);
        let generation = self.analysis.profile_generation;
        self.analysis.profile_request = None;
        if self
            .analysis
            .scope
            .as_ref()
            .is_some_and(|scope| scope.dataset != key)
        {
            self.analysis.retry_run = None;
            self.analysis.scope = None;
        }
        self.analysis.profile_key = Some(key.clone());
        self.analysis.profile_refresh_error = None;
        if self
            .analysis
            .exploration
            .as_ref()
            .is_some_and(|exploration| exploration.scope.dataset != key)
        {
            self.hide_analysis_exploration();
        }
        if !retain {
            self.analysis.profile = Load::Loading;
        }
        if self.fixture {
            if let Load::Ready(datasets) = &self.analysis.datasets {
                if let Some(profile) = datasets.iter().find(|item| item.key == key).cloned() {
                    self.analysis.use_profile(profile);
                }
            }
            return;
        }
        self.analysis.profile_request =
            self.analysis_request(AnalysisRequest::Dataset(key), move |state, result| {
                if state.analysis.profile_generation != generation {
                    return;
                }
                state.analysis.profile_request = None;
                match result {
                    Ok(AnalysisResponse::Dataset(profile)) => {
                        if state
                            .analysis
                            .exploration
                            .as_ref()
                            .is_some_and(|exploration| {
                                exploration.scope.dataset != profile.key
                                    || exploration.scope.revision != profile.revision
                            })
                        {
                            state.hide_analysis_exploration();
                        }
                        state.analysis.use_profile(profile);
                        state.retire_changed_analysis_assistant_sources();
                        state.refresh_dataset_profile();
                    }
                    Err(error) => state.fail_analysis_dataset(retain, error),
                    _ => state.fail_analysis_dataset(retain, "Dataset profile unavailable".into()),
                }
            });
        if self.analysis.profile_request.is_none() {
            self.fail_analysis_dataset(retain, "Dataset profile unavailable".into());
        }
    }

    fn fail_analysis_dataset(&mut self, retain: bool, error: String) {
        if retain {
            self.analysis.profile_refresh_error = Some(error);
        } else {
            self.analysis.profile = Load::Failed(error);
        }
    }

    pub(crate) fn retry_analysis_profile(&mut self) {
        if let Some(key) = self.analysis.profile_key.clone() {
            self.read_analysis_dataset(key, false);
        }
    }

    /// Read the persisted profile or admit its single durable job on first access.
    pub(crate) fn refresh_dataset_profile(&mut self) {
        if self.analysis.workspace_request.is_some() || self.fixture {
            return;
        }
        let Load::Ready(dataset) = &self.analysis.profile else {
            return;
        };
        let retain = matches!(self.analysis.workspace, Load::Ready(_));
        if !retain {
            self.analysis.workspace = Load::Loading;
        }
        let generation = self.analysis.workspace_generation;
        let scope = AnalysisScope::new(dataset.key.clone(), dataset.revision.clone());
        self.analysis.workspace_request =
            self.analysis_request(AnalysisRequest::Profile { scope }, move |state, result| {
                if state.analysis.workspace_generation != generation {
                    return;
                }
                state.analysis.workspace_request = None;
                match result {
                    Ok(AnalysisResponse::Profile(profile)) => {
                        if let Some((signal, label)) =
                            trace::profile(&state.analysis.workspace, &profile)
                        {
                            state.cloud.record(
                                Source::Studio,
                                signal,
                                label,
                                profile.rows_profiled,
                                state.clock,
                            );
                        }
                        state.analysis.workspace = Load::Ready(profile);
                        state.analysis.workspace_error = None;
                    }
                    result => {
                        let error = match result {
                            Err(error) => error,
                            _ => "Stored dataset profile unavailable".to_owned(),
                        };
                        if retain {
                            state.analysis.workspace_error = Some(error);
                        } else {
                            state.analysis.workspace = Load::Failed(error);
                        }
                    }
                }
            });
        if self.analysis.workspace_request.is_none() && !retain {
            self.analysis.workspace = Load::Failed("Stored dataset profile unavailable".to_owned());
        }
    }

    pub(crate) fn open_analysis_product(&mut self, lens: Lens, use_suggestion: bool, tx: &mut Tx) {
        if !self.analysis_supported()
            || self.analysis.data != Some(DataPage::Profile)
            || self.analysis.scope.is_none()
        {
            return;
        }
        let suggestion = self.analysis.product(lens).cloned().filter(|product| {
            matches!(
                product.status,
                ProductStatus::Recommended | ProductStatus::Available | ProductStatus::NeedsInput
            )
        });
        if use_suggestion {
            if let (Some(product), Some(scope)) = (suggestion, &mut self.analysis.scope) {
                scope.fields = product.fields;
                scope.group_field = product.group_field;
                scope.order_field = product.order_field;
                if matches!(
                    lens,
                    Lens::Pulse | Lens::Ensemble | Lens::ChangeInvestigation
                ) {
                    scope.target_field = product.measure_field;
                } else {
                    scope.target_field = None;
                }
                self.analysis.target_confirmed = false;
            }
        }
        if lens.requires_target() && !self.analysis.target_confirmed {
            if let Some(scope) = &mut self.analysis.scope {
                scope.target_field = None;
            }
        }
        self.analysis.data = Some(DataPage::Lens(lens));
        self.analysis.stage();
        self.load_latest_analysis();
        tx.focus("analysis-app-back", tx.focus_visible());
    }

    pub(crate) fn close_analysis_product(&mut self, tx: &mut Tx) {
        self.analysis.retry_run = None;
        if matches!(self.analysis.profile, Load::Ready(_)) {
            let catalog_opener = self
                .analysis
                .laboratory_open()
                .then(|| self.analysis.current_lens())
                .flatten()
                .map(|lens| format!("analysis-choose-{}-open", lens.id()));
            self.analysis.data = Some(DataPage::Profile);
            self.analysis.stage();
            self.refresh_dataset_profile();
            if let Some(opener) = catalog_opener {
                tx.scroll_into_view(opener.clone());
                tx.focus(opener, tx.focus_visible());
            } else {
                tx.focus("analysis-data-back", tx.focus_visible());
            }
        } else {
            self.close_analysis_data(tx);
        }
    }

    pub(crate) fn open_published_product(&mut self, lens: Lens, tx: &mut Tx) {
        if !self.analysis_supported() || self.analysis.data != Some(DataPage::Profile) {
            return;
        }
        let Some(job_id) = self.analysis.published_product(lens).map(str::to_owned) else {
            return;
        };
        let title = self
            .analysis
            .product(lens)
            .map_or_else(|| lens.label().to_owned(), |product| product.title.clone());
        self.show_studio_analysis_output(
            ProductModal {
                title,
                run: Load::Loading,
                view: ProductView::Overview,
                finding: None,
                mark: None,
                table: false,
                compare_finding: None,
                from_inbox: false,
                require_publication: true,
                job_id,
                scope: self.analysis.scope.clone(),
                exact_scope: false,
                lens: Some(lens),
                opener: format!("analysis-product-{}-open", lens.id()),
            },
            tx,
        );
    }

    pub(crate) fn open_completed_analysis_job(&mut self, job_id: String, tx: &mut Tx) {
        if self.analysis_supported() && self.page == Page::Jobs {
            self.show_analysis_output(
                ProductModal {
                    title: "Analysis findings".to_owned(),
                    run: Load::Loading,
                    view: ProductView::Overview,
                    finding: None,
                    mark: None,
                    table: false,
                    compare_finding: None,
                    from_inbox: false,
                    require_publication: false,
                    job_id,
                    scope: None,
                    exact_scope: false,
                    lens: None,
                    opener: "analysis-job-findings".to_owned(),
                },
                tx,
            );
        }
    }

    fn inbox_analysis_job(&self, job_id: &str) -> Option<&ActivityJob> {
        let context = self.registration.context.as_ref()?;
        if !self.analysis_supported()
            || !self.permission(Permission::ReadWorkstationActivity)
            || !self
                .scoped_jobs
                .bound_to(context, self.connection.epoch, self.origin_revision())
        {
            return None;
        }
        self.scoped_jobs.find_row(job_id).filter(|job| {
            job.operation == JOB_OPERATION
                && matches!(job.state.as_str(), "completed" | "succeeded")
                && job.private_details_available
                && !job.status_only
        })
    }

    pub(crate) fn can_review_inbox_analysis_job(&self, job_id: &str) -> bool {
        self.inbox_analysis_job(job_id).is_some()
    }

    pub(crate) fn review_inbox_analysis_job(&mut self, job_id: &str, opener: String, tx: &mut Tx) {
        let Some(job) = self.inbox_analysis_job(job_id) else {
            return;
        };
        let title = job.display_name();
        let from_inbox = self.inbox.open && opener.starts_with("inbox-item-");
        if from_inbox {
            self.suspend_inbox_for_destination(opener.clone());
        }
        self.show_analysis_output(
            ProductModal {
                title,
                run: Load::Loading,
                view: ProductView::Overview,
                finding: None,
                mark: None,
                table: false,
                compare_finding: None,
                from_inbox,
                require_publication: true,
                job_id: job_id.to_owned(),
                scope: None,
                exact_scope: false,
                lens: None,
                opener,
            },
            tx,
        );
        if self.workspace_route() == crate::workspace_navigation::WorkspaceRoute::Studio {
            self.analysis.product_inline = true;
            tx.focus("studio-pinned-result-title", tx.focus_visible());
        }
    }

    pub(crate) fn open_pinned_studio_result(
        &mut self,
        dataset: DatasetKey,
        revision: String,
        job_id: String,
        finding_id: Option<String>,
        opener: &str,
        tx: &mut Tx,
    ) {
        if !self.analysis_supported() || !self.permission(Permission::ReadWorkstationActivity) {
            return;
        }
        self.show_analysis_output_with_pin(
            ProductModal {
                title: "Analysis result".to_owned(),
                run: Load::Loading,
                view: ProductView::Overview,
                finding: None,
                mark: None,
                table: false,
                compare_finding: None,
                from_inbox: false,
                require_publication: false,
                job_id,
                scope: Some(AnalysisScope::new(dataset, revision)),
                exact_scope: false,
                lens: None,
                opener: opener.to_owned(),
            },
            finding_id,
            true,
            tx,
        );
    }

    fn show_analysis_output(&mut self, modal: ProductModal, tx: &mut Tx) {
        self.show_analysis_output_with_pin(modal, None, false, tx);
    }

    fn show_studio_analysis_output(&mut self, modal: ProductModal, tx: &mut Tx) {
        self.show_analysis_output(modal, tx);
        if self.workspace_route() == crate::workspace_navigation::WorkspaceRoute::Studio {
            self.analysis.product_inline = true;
            tx.focus("studio-pinned-result-title", tx.focus_visible());
        }
    }

    fn show_analysis_output_with_pin(
        &mut self,
        mut modal: ProductModal,
        finding_id: Option<String>,
        inline: bool,
        tx: &mut Tx,
    ) {
        self.analysis.clear_findings();
        self.analysis.picker = None;
        self.analysis.restore_product_focus = None;
        self.analysis.product_request = None;
        self.analysis.product_pin = finding_id;
        self.analysis.product_inline = inline;
        self.analysis.product_route = Some(self.workspace_route());
        self.analysis.product_generation = self.analysis.product_generation.wrapping_add(1);
        let target = if inline {
            "studio-pinned-result-title"
        } else {
            &modal.opener
        };
        tx.focus(target, tx.focus_visible());
        if (modal.scope.is_some() || self.fixture) && !inline && self.analysis.product_pin.is_none()
        {
            if let Some(run) = self.analysis.run.as_ref().filter(|run| modal.accepts(run)) {
                modal.run = Load::Ready(run.clone());
            }
        }
        let ready = matches!(&modal.run, Load::Ready(run) if modal.accepts(run));
        if ready {
            self.analysis.expanded.insert(0);
        }
        self.analysis.product_modal = Some(modal);
        if ready {
            self.refresh_product_review();
        } else {
            self.refresh_analysis_output();
        }
        if matches!(self.analysis.datasets, Load::Idle | Load::Failed(_)) {
            self.refresh_analysis_catalog();
        }
    }

    fn refresh_product_review(&mut self) {
        let Some(modal) = &self.analysis.product_modal else {
            return;
        };
        let Load::Ready(run) = &modal.run else { return };
        let Some(index) = crate::analysis_views::product_overview_index(run, modal.finding) else {
            return;
        };
        let Some(reference) = crate::studio_workspace::finding_reference(run, &run.findings[index])
        else {
            return;
        };
        self.read_studio_review(reference);
    }

    pub(crate) fn refresh_analysis_output(&mut self) {
        if self.analysis.product_request.is_some() {
            return;
        }
        let Some(modal) = &mut self.analysis.product_modal else {
            return;
        };
        modal.run = Load::Loading;
        let job_id = modal.job_id.clone();
        let generation = self.analysis.product_generation;
        let pin = self.analysis.product_pin.clone();
        self.analysis.product_request =
            self.analysis_request(AnalysisRequest::Status { job_id }, move |state, result| {
                if state.analysis.product_generation != generation {
                    return;
                }
                state.analysis.product_request = None;
                let Some(modal) = &mut state.analysis.product_modal else {
                    return;
                };
                modal.run = match result {
                    Ok(AnalysisResponse::Run(run)) if modal.accepts(&run) => {
                        if let Some(id) = pin.as_deref() {
                            let Some(finding) = run.finding(id) else {
                                modal.run =
                                    Load::Failed("This saved finding is unavailable.".to_owned());
                                return;
                            };
                            modal.finding = run
                                .findings
                                .iter()
                                .position(|entry| std::ptr::eq(entry, finding));
                        }
                        state.analysis.expanded.insert(modal.finding.unwrap_or(0));
                        Load::Ready(run)
                    }
                    Err(error) => Load::Failed(error),
                    _ => Load::Failed("This saved analysis is unavailable.".to_owned()),
                };
                state.refresh_product_review();
                if let Some(ui) = state
                    .services
                    .as_ref()
                    .and_then(|services| services.ui.get())
                {
                    ui.wake();
                }
            });
        if self.analysis.product_request.is_none() {
            if let Some(modal) = &mut self.analysis.product_modal {
                modal.run = Load::Failed("Could not load the saved analysis.".to_owned());
            }
        }
    }

    pub(crate) fn analysis_product_visible(&self) -> bool {
        self.analysis.product_modal.is_some()
            && self
                .analysis
                .product_route
                .is_none_or(|route| route == self.workspace_route())
    }

    pub(crate) fn analysis_pinned_product_visible(&self) -> bool {
        self.analysis.product_inline && self.analysis_product_visible()
    }

    pub(crate) fn close_analysis_output(&mut self) {
        if let Some(modal) = self.analysis.product_modal.take() {
            self.analysis.product_pin = None;
            self.analysis.product_inline = false;
            self.analysis.product_route = None;
            self.analysis.product_generation = self.analysis.product_generation.wrapping_add(1);
            self.analysis.product_request = None;
            self.analysis.restore_product_focus = Some(modal.opener);
            self.analysis.clear_findings();
            if let Some(ui) = self
                .services
                .as_ref()
                .and_then(|services| services.ui.get())
            {
                ui.wake();
            }
        }
    }

    pub(crate) fn dismiss_analysis_output(&mut self, tx: &mut Tx) {
        let inline = self.analysis.product_inline;
        let from_inbox = self
            .analysis
            .product_modal
            .as_ref()
            .is_some_and(|modal| modal.from_inbox);
        self.close_analysis_output();
        if from_inbox && self.restore_suspended_inbox(tx) {
            self.analysis.restore_product_focus = None;
        } else if inline {
            if let Some(opener) = self.analysis.restore_product_focus.take() {
                tx.scroll_into_view(&opener);
                tx.focus(opener, tx.focus_visible());
            }
        }
    }

    pub(crate) fn analysis_finding_assistant_source(
        &self,
        run: &AnalysisRun,
        finding: &Finding,
    ) -> Option<ChatSourceReference> {
        if !self.supports_finding_assistant()
            || self.analysis_evidence_revision_changed(run)
            || matches!(
                finding.verification,
                Verification::Unsupported | Verification::Rejected
            )
            || (finding.data.is_none()
                && finding.evidence.is_empty()
                && finding
                    .chart
                    .as_ref()
                    .is_none_or(|chart| chart.marks.is_empty()))
        {
            return None;
        }
        crate::studio_workspace::finding_reference(run, finding)?;
        self.analysis_assistant_source(run)
    }

    pub(crate) fn open_review_assistant(&mut self, index: usize, tx: &mut Tx) {
        if !self.analysis_product_visible() {
            return;
        }
        let Some(modal) = &self.analysis.product_modal else {
            return;
        };
        let Load::Ready(run) = &modal.run else {
            return;
        };
        if crate::analysis_views::product_overview_index(run, modal.finding) != Some(index) {
            return;
        }
        let finding = &run.findings[index];
        let Some(source) = self.analysis_finding_assistant_source(run, finding) else {
            return;
        };
        let Some(id) = finding.id.clone() else { return };
        let selection = finding.title.clone();
        let scope = run.scope.clone();
        let title = self
            .analysis_source_title(run)
            .unwrap_or_else(|| modal.title.clone());
        let route = self.workspace_route();
        if self.open_analysis_assistant_route(&source, &scope, &title, Some((&id, &selection)), tx)
            && self.workspace_route() != route
        {
            self.analysis.product_route = Some(route);
            self.set_workspace_return(route, ASK_PRODUCT.to_owned());
        }
    }

    pub(crate) fn analysis_assistant_source(
        &self,
        run: &AnalysisRun,
    ) -> Option<ChatSourceReference> {
        if !self.analysis_supported() || !published(run) || !self.can_start_inbox_explanation() {
            return None;
        }
        let source = ChatSourceReference::new(ChatSourceKind::Job, run.job_id.clone()).ok()?;
        self.can_ask_about_inbox_source(&source).then_some(source)
    }

    pub(crate) fn analysis_source_title(&self, run: &AnalysisRun) -> Option<String> {
        let exact = |dataset: &DatasetRef| {
            dataset.key == run.scope.dataset && dataset.revision == run.scope.revision
        };
        if let Some(title) = self
            .analysis
            .exploration
            .as_ref()
            .and_then(|exploration| exploration.displayed_snapshot())
            .filter(|snapshot| snapshot.run.job_id == run.job_id && snapshot.run.scope == run.scope)
            .map(|snapshot| snapshot.context.source_title.clone())
        {
            return Some(title);
        }
        if let Load::Ready(dataset) = &self.analysis.profile {
            if exact(dataset) {
                return Some(dataset.title.clone());
            }
        }
        let Load::Ready(datasets) = &self.analysis.datasets else {
            return None;
        };
        datasets
            .iter()
            .find(|dataset| exact(dataset))
            .or_else(|| {
                datasets
                    .iter()
                    .find(|dataset| dataset.key == run.scope.dataset)
            })
            .map(|dataset| dataset.title.clone())
    }

    pub(crate) fn current_analysis_revision(&self, run: &AnalysisRun) -> Option<&DatasetRef> {
        let Load::Ready(datasets) = &self.analysis.datasets else {
            return None;
        };
        datasets.iter().find(|dataset| {
            dataset.key == run.scope.dataset && dataset.revision != run.scope.revision
        })
    }

    pub(crate) fn analysis_evidence_revision_changed(&self, run: &AnalysisRun) -> bool {
        self.analysis_scope_revision_changed(&run.scope)
    }

    pub(crate) fn analysis_scope_revision_changed(&self, scope: &AnalysisScope) -> bool {
        // A saved BBK session can still resolve its immutable turn prefix.
        matches!(
            scope.dataset,
            DatasetKey::Actors | DatasetKey::Bbk { session_id: None }
        ) && matches!(&self.analysis.datasets, Load::Ready(datasets) if datasets.iter().any(
            |dataset| dataset.key == scope.dataset && dataset.revision != scope.revision
        ))
    }

    pub(crate) fn open_current_analysis_revision(&mut self, dataset: DatasetKey, tx: &mut Tx) {
        self.close_analysis_output();
        self.analysis.restore_product_focus = None;
        self.open_analysis_profile(dataset, tx);
    }

    pub(crate) fn select_analysis_product_view(&mut self, view: ProductView, tx: &mut Tx) {
        let Some(modal) = &mut self.analysis.product_modal else {
            return;
        };
        if modal.view == view {
            return;
        }
        if view == ProductView::Evidence {
            let Load::Ready(run) = &modal.run else { return };
            if let Some(index) = crate::analysis_views::product_overview_index(run, modal.finding) {
                let mark = modal.mark;
                self.open_analysis_product_evidence(index, mark, tx);
            }
        } else {
            modal.view = ProductView::Overview;
            self.analysis.picker = None;
            tx.focus("analysis-brief-opening", tx.focus_visible());
            tx.scroll_into_view("analysis-brief-opening");
        }
    }

    pub(crate) fn select_analysis_product_finding(&mut self, index: usize) {
        if let Some(modal) = &mut self.analysis.product_modal {
            modal.view = ProductView::Overview;
            modal.finding = Some(index);
            modal.compare_finding = None;
            modal.mark = None;
            self.analysis.picker = None;
        }
        self.refresh_product_review();
    }

    pub(crate) fn select_analysis_product_evidence(&mut self, index: usize, tx: &mut Tx) {
        self.open_analysis_product_evidence(index, None, tx);
    }

    fn open_analysis_product_evidence(&mut self, index: usize, mark: Option<usize>, tx: &mut Tx) {
        let Some(modal) = &mut self.analysis.product_modal else {
            return;
        };
        modal.finding = Some(index);
        modal.mark = mark;
        modal.view = ProductView::Evidence;
        self.analysis.expanded.insert(index);
        self.analysis.picker = None;
        let key = format!("analysis-finding-{index}");
        tx.focus(key.clone(), tx.focus_visible());
        tx.scroll_into_view(key);
    }

    pub(crate) fn select_analysis_product_mark(&mut self, index: usize, mark: usize, tx: &mut Tx) {
        let Some(modal) = &mut self.analysis.product_modal else {
            return;
        };
        let Load::Ready(run) = &modal.run else {
            return;
        };
        let Some(finding) = run.findings.get(index) else {
            return;
        };
        let example_ids = if let Some(chart) = &finding.chart {
            chart.marks.get(mark).map(|mark| mark.evidence.clone())
        } else {
            match &finding.data {
                Some(FindingData::Graph { edges, .. }) => edges.get(mark).map(|edge| {
                    [&edge.from, &edge.to]
                        .into_iter()
                        .filter(|id| finding.evidence.contains(id))
                        .cloned()
                        .collect()
                }),
                // Plain rows have a position but no row-specific source IDs.
                Some(FindingData::Table { rows, .. }) => rows.get(mark).map(|_| Vec::new()),
                _ => None,
            }
        };
        if let Some(example_ids) = example_ids {
            let matching = matches!(
                finding.lens.unwrap_or(run.lens),
                Lens::Resolve | Lens::EntityLinkReview
            );
            self.open_analysis_product_evidence(index, Some(mark), tx);
            if matching && example_ids.len() == 2 {
                for id in example_ids {
                    self.read_analysis_evidence(id);
                }
            }
        }
    }

    pub(crate) fn reopen_analysis_product_setup(&mut self, tx: &mut Tx) {
        let Some(modal) = &self.analysis.product_modal else {
            return;
        };
        let Load::Ready(run) = &modal.run else {
            return;
        };
        if self.analysis.data != Some(DataPage::Profile) || modal.scope.is_none() {
            return;
        }
        let run = run.clone();
        self.close_analysis_output();
        self.analysis.restore_product_focus = None;
        self.analysis.scope = Some(run.scope.clone());
        self.analysis.data = Some(DataPage::Lens(run.lens));
        self.analysis.target_confirmed =
            run.lens.requires_target() && run.scope.target_field.is_some();
        self.analysis.retry_run = None;
        self.analysis.stage();
        self.analysis.set_run(run);
        tx.focus("analysis-app-back", tx.focus_visible());
    }

    pub(crate) fn set_analysis_role(&mut self, role: FieldRole, field: Option<String>) {
        if matches!(role, FieldRole::Target) {
            self.analysis.target_confirmed = field.is_some()
                && (self
                    .analysis
                    .current_lens()
                    .is_some_and(Lens::requires_target)
                    || self.analysis.confirmation);
        }
        let Some(scope) = &mut self.analysis.scope else {
            return;
        };
        let slot = match role {
            FieldRole::Group => &mut scope.group_field,
            FieldRole::Order => &mut scope.order_field,
            FieldRole::Target => &mut scope.target_field,
        };
        if *slot != field {
            *slot = field;
            self.analysis.retry_run = None;
            self.load_latest_analysis();
        }
        self.analysis.picker = None;
    }

    pub(crate) fn toggle_analysis_field(&mut self, field: String) {
        let (Some(scope), Load::Ready(profile)) =
            (&mut self.analysis.scope, &self.analysis.profile)
        else {
            return;
        };
        if scope.fields.is_empty() {
            if profile.fields.len() <= 1 {
                return;
            }
            scope.fields.clone_from(&profile.fields);
        }
        if let Some(index) = scope.fields.iter().position(|name| name == &field) {
            // The wire contract uses an empty selection for all fields.
            if scope.fields.len() == 1 {
                return;
            }
            scope.fields.remove(index);
        } else {
            scope.fields.push(field);
            scope
                .fields
                .sort_by_key(|name| profile.fields.iter().position(|known| known == name));
            if scope.fields == profile.fields {
                scope.fields.clear();
            }
        }
        self.analysis.retry_run = None;
        self.analysis.confirmation = false;
        self.load_latest_analysis();
    }

    fn load_latest_analysis(&mut self) {
        if !self.analysis_supported()
            || self.fixture
            || self.analysis.submitting
            || self.analysis.run.as_ref().is_some_and(active)
        {
            return;
        }
        let (Some(scope), Some(lens)) = (self.analysis.scope.clone(), self.analysis.current_lens())
        else {
            return;
        };
        if self
            .analysis
            .current_run(lens)
            .is_some_and(|run| run.mode == RunMode::Full)
        {
            return;
        }
        self.analysis.run_generation = self.analysis.run_generation.wrapping_add(1);
        let generation = self.analysis.run_generation;
        self.analysis.status_request = None;
        self.analysis.job_reading = true;
        self.analysis.status_request = self.analysis_request(
            AnalysisRequest::Latest { scope, lens },
            move |state, result| {
                if state.analysis.run_generation != generation {
                    return;
                }
                state.analysis.status_request = None;
                state.analysis.job_reading = false;
                if let Ok(AnalysisResponse::Latest(Some(run))) = result {
                    state
                        .analysis
                        .progress
                        .observe(&run, false, &mut state.cloud, state.clock);
                    state.analysis.set_run(run);
                }
            },
        );
        if self.analysis.status_request.is_none() {
            self.analysis.job_reading = false;
        }
    }

    pub(crate) fn laboratory_full_run_available(&self) -> bool {
        self.analysis_can_run()
            && self.analysis.profile_completed()
            && self.analysis.supports_laboratory()
            && !self.analysis.submitting
            && !self.analysis.job_reading
            && !self.analysis.run.as_ref().is_some_and(active)
    }

    pub(crate) fn open_analysis_laboratory(&mut self, tx: &mut Tx) {
        if self.analysis.data != Some(DataPage::Profile)
            || !self.analysis_supported()
            || !self.analysis.supports_laboratory()
        {
            return;
        }
        self.analysis.show_all_products = true;
        tx.scroll_to_y("analysis-data-scroll", 0.0);
        tx.focus("analysis-data-back", tx.by_keys() || tx.focus_visible());
    }

    pub(crate) fn open_laboratory_lens(&mut self, lens: Lens, tx: &mut Tx) {
        if self.analysis.laboratory_open() {
            self.open_analysis_product(lens, false, tx);
        }
    }

    pub(crate) fn open_laboratory_run_all(&mut self, tx: &mut Tx) {
        if self.analysis.data != Some(DataPage::Profile)
            || !self.analysis.show_all_products
            || !self.laboratory_full_run_available()
        {
            return;
        }
        self.open_analysis_product(Lens::Spectrum, false, tx);
        if self.analysis.current_lens() == Some(Lens::Spectrum) {
            self.confirm_full_analysis();
        }
    }

    fn confirm_full_analysis(&mut self) {
        if !self.analysis.target_confirmed {
            // A measure chosen for another lens never implies an Oracle target.
            if let Some(scope) = &mut self.analysis.scope {
                scope.target_field = None;
            }
        }
        self.analysis.confirmation = true;
        self.reveal_control("analysis-full-confirmation");
    }

    pub(crate) fn submit_analysis_run(&mut self, mode: RunMode) {
        if !self.analysis_can_run()
            || self.analysis.submitting
            || self.analysis.job_reading
            || self.analysis.run.as_ref().is_some_and(active)
        {
            return;
        }
        if matches!(self.analysis.profile, Load::Loading | Load::Failed(_))
            || !self.analysis.profile_completed()
        {
            return;
        }
        let (Some(lens), Some(scope)) = (self.analysis.current_lens(), self.analysis.scope.clone())
        else {
            return;
        };
        if mode == RunMode::Full {
            if lens.is_combined() || !self.analysis.supports_laboratory() {
                self.analysis.confirmation = false;
                return;
            }
        } else if prerequisite(lens, &scope).is_some() {
            return;
        }
        if self.analysis.retry_run.as_ref().is_some_and(|request| {
            !matches!(request, AnalysisRequest::Run {
                scope: previous_scope,
                lens: previous_lens,
                mode: previous_mode,
                ..
            } if *previous_scope == scope && *previous_lens == lens && *previous_mode == mode)
        }) {
            self.analysis.retry_run = None;
        }
        if mode == RunMode::Full && !self.analysis.confirmation {
            self.confirm_full_analysis();
            return;
        }
        self.analysis.confirmation = false;
        let request = match &self.analysis.retry_run {
            Some(request) => request.clone(),
            None => {
                let request_id = match crate::platform::request_id() {
                    Ok(id) => id,
                    Err(error) => {
                        self.analysis.error = Some(error.to_string());
                        return;
                    }
                };
                AnalysisRequest::Run {
                    scope,
                    lens,
                    mode,
                    request_id,
                }
            }
        };
        // The companion may have admitted the job before its reply was lost.
        self.analysis.retry_run = Some(request.clone());
        self.analysis.run_generation = self.analysis.run_generation.wrapping_add(1);
        self.analysis.status_request = None;
        self.analysis.job_reading = false;
        self.analysis.submitting = true;
        self.analysis.error = None;
        self.analysis.command_request =
            self.analysis_request(request, State::receive_analysis_submission);
        if self.analysis.command_request.is_none() {
            self.analysis.submitting = false;
            if !self.fixture {
                self.analysis.error = Some("Could not start analysis".to_owned());
            }
        }
    }

    fn receive_analysis_submission(state: &mut State, result: Result<AnalysisResponse, String>) {
        if matches!(&result, Ok(AnalysisResponse::Run(_))) {
            state.analysis.retry_run = None;
        }
        Self::receive_analysis_command(state, result);
    }

    fn receive_analysis_command(state: &mut State, result: Result<AnalysisResponse, String>) {
        state.analysis.submitting = false;
        state.analysis.command_request = None;
        match result {
            Ok(AnalysisResponse::Run(run)) => {
                state
                    .analysis
                    .progress
                    .observe(&run, true, &mut state.cloud, state.clock);
                state.analysis.set_run(run);
                state.analysis.next_status_at = state.clock;
                state.analysis.error = None;
            }
            Err(error) => state.analysis.error = Some(error),
            _ => state.analysis.error = Some("Analysis did not return a job".to_owned()),
        }
    }

    pub(crate) fn cancel_analysis_run(&mut self) {
        if !self.analysis_supported() || self.analysis.submitting {
            return;
        }
        let Some(job_id) = self
            .analysis
            .run
            .as_ref()
            .filter(|run| self.analysis_can_cancel(run.status))
            .map(|run| run.job_id.clone())
        else {
            return;
        };
        let request_id = match crate::platform::request_id() {
            Ok(id) => id,
            Err(error) => {
                self.analysis.error = Some(error.to_string());
                return;
            }
        };
        self.analysis.run_generation = self.analysis.run_generation.wrapping_add(1);
        self.analysis.status_request = None;
        self.analysis.submitting = true;
        self.analysis.command_request = self.analysis_request(
            AnalysisRequest::Cancel { job_id, request_id },
            State::receive_analysis_command,
        );
        if self.analysis.command_request.is_none() {
            self.analysis.submitting = false;
        }
    }

    pub(crate) fn open_analysis_job(&mut self, job_id: String, tx: &mut Tx) {
        if !self.analysis_supported() || self.analysis.submitting {
            return;
        }
        self.navigate_destination(Page::Brain, tx);
        self.data_catalog.analysis_opener = None;
        self.analysis.data = Some(DataPage::OpeningJob);
        self.analysis.clear_workspace();
        self.analysis.stage();
        self.refresh_analysis_catalog();
        self.request_analysis_status(job_id, true);
    }

    fn request_analysis_status(&mut self, job_id: String, open: bool) {
        self.analysis.run_generation = self.analysis.run_generation.wrapping_add(1);
        let generation = self.analysis.run_generation;
        self.analysis.status_request = None;
        self.analysis.job_reading = true;
        self.analysis.status_request =
            self.analysis_request(AnalysisRequest::Status { job_id }, move |state, result| {
                if state.analysis.run_generation != generation {
                    return;
                }
                state.analysis.status_request = None;
                state.analysis.job_reading = false;
                match result {
                    Ok(AnalysisResponse::Run(run)) => {
                        if open
                            && state.page == Page::Brain
                            && state.analysis.data == Some(DataPage::OpeningJob)
                        {
                            state.analysis.data = Some(DataPage::Lens(run.lens));
                            state.analysis.scope = Some(run.scope.clone());
                            state.analysis.target_confirmed = run.scope.target_field.is_some()
                                && (run.lens.requires_target() || run.mode == RunMode::Full);
                            let descriptor = match &state.analysis.datasets {
                                Load::Ready(datasets) => datasets.iter().find(|item| {
                                    item.key == run.scope.dataset
                                        && item.revision == run.scope.revision
                                }),
                                _ => None,
                            };
                            state.analysis.profile =
                                descriptor.cloned().map_or(Load::Idle, Load::Ready);
                            state.bind_analysis_job_dataset();
                            state.reveal_control("analysis-findings");
                        }
                        state
                            .analysis
                            .progress
                            .observe(&run, false, &mut state.cloud, state.clock);
                        state.analysis.set_run(run);
                        state.analysis.error = None;
                    }
                    Err(error) => state.analysis.error = Some(error),
                    _ => state.analysis.error = Some("Analysis job details unavailable".to_owned()),
                }
            });
        if self.analysis.status_request.is_none() {
            self.analysis.job_reading = false;
        }
    }

    fn bind_analysis_job_dataset(&mut self) {
        if matches!(self.analysis.profile, Load::Ready(_)) {
            self.refresh_dataset_profile();
            return;
        }
        let Some(scope) = self.analysis.scope.as_ref() else {
            return;
        };
        let key = scope.dataset.clone();
        let revision = scope.revision.clone();
        self.analysis.profile_key = Some(key.clone());
        self.analysis.profile = Load::Loading;
        self.analysis.profile_generation = self.analysis.profile_generation.wrapping_add(1);
        let generation = self.analysis.profile_generation;
        self.analysis.profile_request = self.analysis_request(
            AnalysisRequest::Dataset(key.clone()),
            move |state, result| {
                if state.analysis.profile_generation != generation
                    || state
                        .analysis
                        .scope
                        .as_ref()
                        .is_none_or(|scope| scope.dataset != key || scope.revision != revision)
                {
                    return;
                }
                state.analysis.profile_request = None;
                match result {
                    Ok(AnalysisResponse::Dataset(dataset)) if dataset.revision == revision => {
                        state.analysis.profile = Load::Ready(dataset);
                        state.refresh_dataset_profile();
                    }
                    _ => {
                        state.analysis.profile = Load::Failed(
                            "The dataset revision for this run is unavailable".to_owned(),
                        );
                    }
                }
            },
        );
        if self.analysis.profile_request.is_none() {
            self.analysis.profile = Load::Idle;
        }
    }

    pub(crate) fn poll_analysis(&mut self, now: f64, tx: &mut Tx) -> bool {
        let restore_focus = self.analysis.restore_product_focus.take();
        if let Some(key) = restore_focus.as_ref() {
            tx.focus(key.clone(), tx.focus_visible());
            tx.scroll_into_view(key.clone());
        }
        if self.fixture {
            return restore_focus.is_some();
        }
        let mut changed = self.poll_product_builds(now, tx) || restore_focus.is_some();
        changed |= self.poll_analysis_exploration(now, tx);
        if !self.analysis_supported() {
            return changed;
        }
        if self.page == Page::Brain && matches!(self.analysis.datasets, Load::Idle) {
            self.refresh_analysis_catalog();
            changed = true;
        }
        let profiling = matches!(&self.analysis.workspace, Load::Ready(profile)
            if matches!(profile.status, RunStatus::Queued | RunStatus::Running));
        if self.page == Page::Brain
            && matches!(
                self.analysis.data,
                Some(DataPage::Profile | DataPage::Lens(_))
            )
            && profiling
        {
            if now >= self.analysis.next_profile_at && self.analysis.workspace_request.is_none() {
                self.analysis.next_profile_at = now + POLL_SECONDS;
                self.refresh_dataset_profile();
                changed = true;
            }
            tx.wake_after(Duration::from_secs_f64(POLL_SECONDS));
        }
        if let Some(run) = self.analysis.run.as_ref().filter(|run| active(run)) {
            if now >= self.analysis.next_status_at
                && !self.analysis.submitting
                && self.analysis.status_request.is_none()
            {
                let id = run.job_id.clone();
                self.analysis.next_status_at = now + POLL_SECONDS;
                self.request_analysis_status(id, false);
                changed = true;
            }
            tx.wake_after(Duration::from_secs_f64(POLL_SECONDS));
        }
        changed
    }

    pub(crate) fn read_analysis_evidence(&mut self, row_id: String) {
        if !self.analysis_supported()
            || self.analysis.evidence_requests.contains_key(&row_id)
            || matches!(self.analysis.evidence.get(&row_id), Some(Load::Ready(_)))
        {
            return;
        }
        let Some(run) = self.analysis.displayed_run() else {
            return;
        };
        if self.analysis_evidence_revision_changed(run) {
            return;
        }
        let job_id = run.job_id.clone();
        let scope = run.scope.clone();
        let requested_scope = scope.clone();
        let key = row_id.clone();
        self.analysis.evidence.insert(key.clone(), Load::Loading);
        if let Some(request) = self.analysis_request(AnalysisRequest::Evidence { scope, row_id }, {
            let key = key.clone();
            move |state, result| {
                let Some(run) = state.analysis.displayed_run() else {
                    return;
                };
                if run.job_id != job_id || run.scope != requested_scope {
                    return;
                }
                let revision_changed = state.analysis_evidence_revision_changed(run);
                state.analysis.evidence_requests.remove(&key);
                if revision_changed {
                    state.analysis.evidence.remove(&key);
                    return;
                }
                let evidence = match result {
                    Ok(AnalysisResponse::Evidence(row)) if row.id == key => Load::Ready(row),
                    Err(error) => Load::Failed(error),
                    _ => Load::Failed("Source row unavailable".to_owned()),
                };
                state.analysis.evidence.insert(key, evidence);
            }
        }) {
            self.analysis.evidence_requests.insert(key, request);
        } else {
            self.analysis
                .evidence
                .insert(key, Load::Failed("Source row unavailable".to_owned()));
        }
    }
}

impl ProductModal {
    #[cfg(test)]
    pub(crate) fn set_fixture_scope(&mut self, scope: AnalysisScope) {
        let crate::app::Load::Ready(run) = &mut self.run else {
            panic!("expected a published product fixture");
        };
        run.scope = scope.clone();
        self.scope = Some(scope);
    }

    fn accepts(&self, run: &AnalysisRun) -> bool {
        run.job_id == self.job_id
            && (!self.require_publication || published(run))
            && self.lens.is_none_or(|lens| lens == run.lens)
            && self.scope.as_ref().is_none_or(|scope| {
                run.scope.dataset == scope.dataset
                    && run.scope.revision == scope.revision
                    && (!self.exact_scope || &run.scope == scope)
            })
    }
}

pub(crate) mod exploration;
mod fixtures;
#[cfg(test)]
mod guided_history_tests;
mod import_preview;
pub(crate) mod product_build;
mod trace;

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::AnalysisRequest;
    use fleetworks_contracts::analysis::AnalysisResponse;
    use fleetworks_contracts::analysis::ChartData;
    use fleetworks_contracts::analysis::ChartKind;
    use fleetworks_contracts::analysis::ChartMark;
    use fleetworks_contracts::analysis::DatasetKey;
    use fleetworks_contracts::analysis::DatasetProfile;
    use fleetworks_contracts::analysis::Finding;
    use fleetworks_contracts::analysis::Lens;
    use fleetworks_contracts::analysis::RunMode;
    use fleetworks_contracts::analysis::RunStatus;
    use fleetworks_contracts::analysis::Stage;
    use fleetworks_contracts::analysis::StageStatus;
    use fleetworks_contracts::analysis::Verification;

    use crate::app::Load;
    use crate::app::Page;
    use crate::app::State;

    use super::exploration::Phase;
    use super::exploration::EVIDENCE_BACK_KEY;
    use super::exploration::PRODUCT_KEY;
    use super::exploration::SOURCE_EXAMPLES_KEY;
    use super::DataPage;
    use super::FieldRole;

    fn runtime(scene: &str, size: (f32, f32)) -> rune::Runtime<State> {
        let mut state = crate::tests::registered_fixture();
        assert!(state.seed_analysis_fixture(scene));
        let mut runtime = rune::Runtime::new(
            state,
            crate::app::view,
            size,
            rune::Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        runtime.frame(0.1);
        runtime
    }

    // Open the same full products surface as a user, retaining the default
    // Patterns route for separate coverage of both entry points.
    fn findings(scene: &str, size: (f32, f32)) -> rune::Runtime<State> {
        let mut view = runtime(scene, size);
        assert!(view.find("guided-discovery").is_some());
        assert!(view.find("analysis-products").is_none());
        press(&mut view, "analysis-studio-discovery");
        assert!(view.find("guided-discovery").is_none());
        assert!(view.find("analysis-products").is_some());
        view
    }

    fn press(runtime: &mut rune::Runtime<State>, key: &str) {
        runtime.update(|_, tx| {
            tx.scroll_into_view(key.to_owned());
            tx.focus(key.to_owned(), true);
        });
        runtime.frame(0.5);
        assert!(
            runtime
                .elements()
                .iter()
                .any(|element| element.key.as_deref() == Some(key) && element.focused),
            "{key}"
        );
        runtime.key(rune::KeyEvent {
            key: rune::Key::Text(" ".to_owned()),
            mods: rune::Mods::default(),
        });
        runtime.frame(0.5);
    }

    #[test]
    fn laboratory_opens_the_gated_full_run_confirmation_for_the_same_source() {
        let mut runtime = runtime("laboratory", (1280.0, 800.0));
        assert!(runtime.find("analysis-laboratory").is_some());
        assert!(runtime.find("analysis-laboratory-finding").is_some());
        assert!(runtime.find("analysis-laboratory-receipts").is_some());
        let original = runtime.state.analysis.scope.clone().expect("fixture scope");
        press(&mut runtime, "analysis-laboratory-run-all");
        assert_eq!(
            runtime.state.analysis.data,
            Some(DataPage::Lens(Lens::Spectrum))
        );
        assert!(runtime.state.analysis.confirmation);
        let scope = runtime
            .state
            .analysis
            .scope
            .as_ref()
            .expect("retained scope");
        assert_eq!(scope.dataset, original.dataset);
        assert_eq!(scope.revision, original.revision);
        assert!(runtime.state.analysis.last_request.is_none());
        assert!(runtime.find("analysis-full-confirm").is_some());
        press(&mut runtime, "analysis-app-back");
        assert!(runtime.find("analysis-laboratory").is_some());
    }

    #[test]
    fn laboratory_rejects_run_all_without_interactive_submission_permission() {
        let mut runtime = runtime("laboratory", (640.0, 480.0));
        runtime.update(|state, tx| {
            state
                .connection
                .capabilities
                .as_mut()
                .unwrap()
                .permissions
                .retain(|permission| {
                    *permission != fleetworks_contracts::context::Permission::SubmitInteractive
                });
            state.open_laboratory_run_all(tx);
        });
        runtime.frame(0.5);
        assert_eq!(runtime.state.analysis.data, Some(DataPage::Profile));
        assert!(runtime.find("analysis-laboratory").is_some());
        assert!(runtime.find("analysis-full-confirm").is_none());
        assert!(runtime.state.analysis.last_request.is_none());
    }

    #[test]
    fn analysis_catalog_and_ribbon_render_at_both_sizes_with_assistant_off() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut catalog = runtime("data-collections", size);
            catalog.update(|state, tx| {
                state.open_workspace_route(crate::workspace_navigation::WorkspaceRoute::Studio, tx);
            });
            catalog.frame(0.5);
            press(&mut catalog, "studio-source-bbk");
            assert!(catalog.find("studio-bbk-data").is_some());
            assert!(catalog.find("bbk-destination-heading").is_none());
            assert!(catalog.find("workstation-app-open").is_none());
            press(&mut catalog, "studio-bbk-back");
            assert!(catalog.find("studio-source-bbk").is_some());
            for lens in Lens::ALL {
                assert!(catalog
                    .find(&format!("analysis-app-{}-open", lens.id()))
                    .is_none());
            }
            let live = runtime("assistant-off", size);
            assert!(live
                .state
                .inbox_qa_settings()
                .is_some_and(|settings| !settings.enabled));
            assert!(live.find("analysis-run-stage").is_some());
            for stage in Stage::ALL {
                assert!(live
                    .find(&format!("analysis-stage-{}", stage.id()))
                    .is_some());
            }
            let blocked = runtime("stage-blocked", size);
            assert!(blocked.find("analysis-prerequisite").is_some());
            assert!(blocked.find("analysis-receipt-analyze").is_some());
        }
    }

    fn assert_visible_pattern_explanation(view: &mut rune::Runtime<State>) {
        const KEY: &str = "discovery-explanation";
        view.update(|_, tx| tx.scroll_into_view(KEY));
        view.frame(0.5);
        let caption = view
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(KEY) && !element.exiting)
            .expect("missing Patterns explanation");
        assert!(caption.visible[2] > 0.0 && caption.visible[3] > 0.0);
        let sentence = caption.text.as_deref().expect("missing explanation text");
        assert!(!sentence.trim().is_empty());
        assert_eq!(caption.label.as_deref(), Some(sentence));
    }

    #[test]
    fn csv_field_patterns_bind_the_guide_to_the_current_profile_only() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut view = runtime("profile", size);
            assert!(view.find("discovery-sky").is_some());
            assert_visible_pattern_explanation(&mut view);
            assert!(view.find("discover-activity").is_none());
            press(&mut view, "discover-guide");
            press(&mut view, "discovery-source");
            assert!(view.find("analysis-guide-present").is_some());
            assert!(view.find("discovery-sky").is_none());
            assert!(view.find("discovery-explanation").is_none());
            let selected = view.state.analysis.guide_field;
            press(&mut view, "analysis-guide-back");
            assert!(view.find("discover-reset").is_some());
            press(&mut view, "discovery-match-source");
            assert_ne!(view.state.analysis.guide_field, selected);
            press(&mut view, "analysis-guide-back");
            view.update(|state, _| {
                let Load::Ready(profile) = &mut state.analysis.workspace else {
                    panic!("missing profile");
                };
                profile.columns[0].missing += 1;
            });
            view.frame(1.0);
            assert!(view.find("discovery-sky").is_some());
            assert!(view.find("discovery-explanation").is_some());
            assert!(view.find("discover-reset").is_none());
            assert!(view.state.analysis.last_request.is_none());
            view.update(|state, _| state.registration.context = None);
            view.frame(1.5);
            assert!(view.find("discovery-sky").is_none());
            assert!(view.find("discovery-explanation").is_none());
        }
        for scene in ["profiling", "actors-profile"] {
            let view = runtime(scene, (640.0, 480.0));
            assert!(view.find("discovery-sky").is_none());
            assert!(view.find("discovery-explanation").is_none());
        }
    }

    #[test]
    fn profile_guide_uses_local_counts_and_resets_for_a_new_revision() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut view = runtime("profile", size);
            assert!(view.find("analysis-guide").is_some());
            assert!(view.find("analysis-guide-fields").is_none());
            press(&mut view, "analysis-field-patterns");
            assert!(view.find("analysis-guide-fields").is_some());
            assert!(view.find("analysis-build-recommended").is_some());
            assert!(view.find("analysis-product-pulse-build").is_none());
            assert!(view.find("analysis-product-pulse-open").is_some());
            press(&mut view, "analysis-guide-next");
            assert!(view.find("analysis-guide-present").is_some());
            press(&mut view, "analysis-guide-field");
            assert_eq!(view.state.analysis.guide_field, 1);
            press(&mut view, "analysis-guide-next");
            assert!(view.find("analysis-guide-next").is_none());
            assert!(view.find("analysis-guide-review-pulse").is_some());
            assert!(view.find("analysis-guide-scope-pulse").is_some());
            if view.find("analysis-guide-more").is_some() {
                press(&mut view, "analysis-guide-more");
                assert_eq!(view.state.analysis.guide_step, 3);
                assert!(view.find("analysis-guide-review-pulse").is_none());
                press(&mut view, "analysis-guide-back");
            }
            press(&mut view, "analysis-guide-back");
            assert_eq!(view.state.analysis.guide_field, 1);
            assert!(view.state.analysis.last_request.is_none());
            view.update(|state, _| {
                let Load::Ready(current) = &state.analysis.profile else {
                    panic!("expected profile fixture");
                };
                let mut dataset = current.clone();
                dataset.revision.push_str("-updated");
                state.analysis.use_profile(dataset);
            });
            assert_eq!(view.state.analysis.guide_step, 0);
            assert_eq!(view.state.analysis.guide_field, 0);
        }
        assert!(runtime("profiling", (640.0, 480.0))
            .find("analysis-guide")
            .is_none());
    }

    #[test]
    fn product_comparison_keeps_the_original_rows_and_resets_on_selection() {
        let mut view = runtime("product-change", (1280.0, 800.0));
        press(&mut view, "analysis-product-compare");
        assert_eq!(
            view.state
                .analysis
                .product_modal
                .as_ref()
                .unwrap()
                .compare_finding,
            Some(0)
        );
        press(&mut view, "analysis-product-table");
        assert!(view.find("analysis-product-table-mark-2").is_some());
        view.update(|state, _| state.select_analysis_product_finding(0));
        assert_eq!(
            view.state
                .analysis
                .product_modal
                .as_ref()
                .unwrap()
                .compare_finding,
            None
        );
    }

    #[test]
    fn clean_import_shows_tentative_products_and_profile_confirms_build() {
        let size = (1280.0, 800.0);
        for viewport in [size, (640.0, 480.0)] {
            const SCROLL: &str = "analysis-data-scroll";
            const SUGGESTION: &str = "analysis-product-pulse-status";
            const SUBMIT: &str = "analysis-import-submit";
            const CANCEL: &str = "analysis-import-back";
            let mut preflight = runtime("import", viewport);
            preflight.set_system_reduced_motion(true);
            preflight.frame(0.2);
            assert!(preflight.find("analysis-selected-csv").is_some());
            assert!(preflight.find("analysis-product-pulse-open").is_none());
            let (before, _) = preflight.presented(SUBMIT).expect("import action");
            preflight.update(|_, tx| {
                tx.scroll_into_view_in(SCROLL, SUGGESTION);
                tx.focus(SUBMIT, true);
            });
            preflight.frame(0.2);
            preflight.frame(0.2);
            let elements = preflight.elements();
            let ingest = elements
                .iter()
                .find(|element| element.key.as_deref() == Some(SUBMIT))
                .expect("the CSV form should have its Ingest button");
            let suggestion = elements
                .iter()
                .find(|element| element.key.as_deref() == Some(SUGGESTION))
                .expect("the valid CSV should still have suggestions");
            let [left, top, width, height] = preflight.presented(SCROLL).expect("import scroll").0;
            let [x, y, w, h] = suggestion.rect;
            assert_eq!(
                suggestion.visible, suggestion.rect,
                "suggestion at {viewport:?}"
            );
            assert!(w > 0.0 && h > 0.0 && x >= left && x + w <= left + width + 0.5);
            assert!(y >= top - 0.5 && y + h <= top + height + 0.5 && y + h <= ingest.rect[1]);
            assert_eq!(ingest.label.as_deref(), Some("Import dataset"));
            assert!(ingest.focusable && ingest.focused && ingest.rect[3] > 0.0);
            assert_eq!(ingest.rect, before, "import action moved at {viewport:?}");
            assert_eq!(
                ingest.visible, ingest.rect,
                "import action clipped at {viewport:?}"
            );
            let cancel = elements
                .iter()
                .find(|element| element.key.as_deref() == Some(CANCEL))
                .expect("cancel action");
            assert_eq!(
                cancel.visible, cancel.rect,
                "cancel action clipped at {viewport:?}"
            );
            let (x, y) = preflight.find(CANCEL).expect("cancel action hit point");
            assert!(x >= 0.0 && x < viewport.0 && y >= top + height && y < viewport.1);
            preflight.pointer_down(x, y);
            preflight.pointer_up(x, y);
            preflight.frame(0.2);
            assert!(preflight.state.analysis.data.is_none());
        }

        let profiling = runtime("profiling", size);
        assert!(profiling.find("analysis-profile-count").is_some());
        assert!(profiling.find("analysis-product-pulse-open").is_none());
        assert!(profiling.find("analysis-product-oracle").is_none());

        let mut ready = runtime("profile", size);
        assert!(ready.find("analysis-recommendation").is_some());
        let scope_before = ready.state.analysis.scope.clone();
        press(&mut ready, "analysis-build-recommended");
        assert!(ready.find("product-build-dialog").is_some());
        assert!(ready.state.analysis.last_request.is_none());
        press(&mut ready, "product-build-cancel");
        assert!(ready.find("product-build-dialog").is_none());
        assert!(ready.state.analysis.last_request.is_none());
        assert_eq!(ready.state.analysis.scope, scope_before);

        press(&mut ready, "analysis-build-recommended");
        press(&mut ready, "product-build-confirm");
        assert!(matches!(
            &ready.state.analysis.last_request,
            Some(AnalysisRequest::Build { config, .. }) if config.lens == Lens::Pulse
                && config.mode == RunMode::Continue
                && config.scope.revision == "delivery-20260907"
                && config.scope.order_field.as_deref() == Some("event_time")
                && config.scope.target_field.as_deref() == Some("delivery_minutes")
        ));
        let first_request = ready.state.analysis.last_request.clone();
        ready.update(State::confirm_product_build);
        assert_eq!(ready.state.analysis.last_request, first_request);
        assert_eq!(ready.state.analysis.scope, scope_before);
        assert_eq!(ready.state.analysis.data, Some(DataPage::Profile));
    }

    #[test]
    fn single_record_counts_survive_import_profile_and_build_confirmation() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut import = runtime("import", size);
            import.update(|state, _| state.analysis.csv.headers = Load::Ready(vec!["item".into()]));
            import.frame(0.5);
            assert!(import
                .elements()
                .iter()
                .any(|e| e.text.as_deref() == Some("1 column detected")));

            let mut profile = runtime("profile", size);
            profile.update(|state, _| {
                let Load::Ready(dataset) = &mut state.analysis.profile else {
                    panic!("dataset")
                };
                dataset.fields.truncate(1);
                dataset.row_count = Some(1);
                let Load::Ready(report) = &mut state.analysis.workspace else {
                    panic!("profile")
                };
                report.rows_profiled = 1;
                report.total_rows = Some(1);
                report.columns.truncate(1);
            });
            profile.frame(0.5);
            for expected in ["CSV · 1 record · 1 field", "1 of 1 row profiled"] {
                assert!(
                    profile
                        .elements()
                        .iter()
                        .any(|e| e.text.as_deref() == Some(expected)),
                    "{expected}"
                );
            }

            let mut dialog = runtime("build-confirmation", size);
            dialog.update(|state, _| {
                let draft = state.analysis.builds.draft.as_mut().unwrap();
                draft.config.scope.fields.truncate(1);
                let Load::Ready(plan) = &mut draft.validation else {
                    panic!("plan")
                };
                plan.config = draft.config.clone();
                plan.coverage.source_rows = 1;
                plan.reason = "1 columns profiled across 1 records.".to_owned();
            });
            dialog.frame(0.5);
            let elements = dialog.elements();
            assert!(elements
                .iter()
                .any(|e| e.key.as_deref() == Some("product-build-fields")
                    && e.label.as_deref() == Some("1 selected field")));
            for expected in [
                "1 column profiled across 1 record.",
                "1 source row · Full dataset",
            ] {
                assert!(
                    elements.iter().any(|e| e.text.as_deref() == Some(expected)),
                    "{expected}"
                );
            }
        }
    }

    #[test]
    fn actors_studio_refresh_uses_the_current_revision() {
        let mut view = runtime("actors-profile", (640.0, 480.0));
        view.update(|state, _| {
            state.fail_analysis_dataset(true, "Backend is temporarily unavailable".to_owned());
            let crate::app::Load::Ready(datasets) = &mut state.analysis.datasets else {
                panic!("fixture dataset catalog");
            };
            let actors = datasets
                .iter_mut()
                .find(|item| item.key == DatasetKey::Actors)
                .unwrap();
            actors.revision = "actors-next-revision".to_owned();
            actors.row_count = Some(4);
        });
        view.frame(0.2);
        assert!(view
            .accessibility_json()
            .to_string()
            .contains("Could not refresh the dataset"));
        assert!(view.find("analysis-profile-count").is_some());

        press(&mut view, "analysis-refresh-actors");

        let crate::app::Load::Ready(refreshed) = &view.state.analysis.profile else {
            panic!("refreshed actor dataset");
        };
        assert_eq!(refreshed.revision, "actors-next-revision");
        assert_eq!(refreshed.row_count, Some(4));
        assert!(view.state.analysis.profile_refresh_error.is_none());
        assert!(matches!(
            view.state.analysis.workspace,
            crate::app::Load::Idle
        ));
    }

    #[test]
    fn dataset_studio_discloses_other_products_and_hides_unavailable_ones() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut view = runtime("profile", size);
            assert!(view.find("analysis-product-pulse").is_some());
            assert!(view.find("analysis-product-ensemble").is_none());

            press(&mut view, "analysis-other-products");
            assert!(view.find("analysis-product-ensemble-open").is_some());
            assert!(view.find("analysis-product-oracle").is_none());
            assert!(view.find("analysis-product-pulse-open").is_some());

            press(&mut view, "analysis-other-products");
            assert!(view.find("analysis-product-ensemble").is_none());
            assert!(view.find("analysis-product-pulse").is_some());

            press(&mut view, "analysis-other-products");
            view.update(|state, _| {
                let crate::app::Load::Ready(mut dataset) = state.analysis.profile.clone() else {
                    panic!("fixture dataset profile");
                };
                let workspace = state.analysis.workspace.clone();
                dataset.revision = "next-revision".to_owned();
                state.analysis.use_profile(dataset);
                state.analysis.workspace = workspace;
            });
            view.frame(0.5);
            assert!(view.find("analysis-other-products").is_some());
            assert!(view.find("analysis-product-ensemble").is_none());
        }
    }

    #[test]
    fn recommended_confirmation_keeps_edits_isolated_and_opens_the_exact_publication() {
        let size = (640.0, 480.0);
        let mut edited = runtime("build-edited", size);
        let scope_before = edited.state.analysis.scope.clone();
        press(&mut edited, "product-build-confirm");
        assert!(matches!(
            &edited.state.analysis.last_request,
            Some(AnalysisRequest::Build { config, .. }) if config.scope.group_field.is_none()
        ));
        assert_eq!(edited.state.analysis.scope, scope_before);

        let mut invalid = runtime("build-invalid", size);
        assert!(invalid.find("product-build-validation-error").is_some());
        invalid.update(State::confirm_product_build);
        assert!(invalid.state.analysis.last_request.is_none());

        let mut ready = runtime("build-ready", size);
        press(&mut ready, "analysis-build-recommended");
        assert!(ready.find("analysis-product-dialog").is_some());
        let run = &ready
            .state
            .analysis
            .product_modal
            .as_ref()
            .expect("exact output")
            .run;
        assert!(
            matches!(run, crate::app::Load::Ready(run) if run.job_id == "analysis-build-fixture")
        );
        assert!(ready.state.analysis.last_request.is_none());
    }

    #[test]
    fn editing_a_recommendation_validates_the_draft_without_admitting_work() {
        let mut runtime = runtime("profile", (1280.0, 800.0));
        let live_scope = runtime.state.analysis.scope.clone();
        press(&mut runtime, "analysis-build-recommended");
        press(&mut runtime, "product-build-role-group");
        press(&mut runtime, "product-build-group-clear");
        assert!(matches!(
            &runtime.state.analysis.last_request,
            Some(AnalysisRequest::ValidateBuild { config }) if config.scope.group_field.is_none()
        ));
        let validation = runtime.state.analysis.last_request.clone();
        press(&mut runtime, "product-build-cancel");
        assert_eq!(runtime.state.analysis.last_request, validation);
        assert_eq!(runtime.state.analysis.scope, live_scope);
    }

    #[test]
    fn choosing_a_model_product_does_not_inherit_a_prior_measure_as_the_target() {
        let mut runtime = runtime("profile-model", (1280.0, 800.0));
        runtime.update(|state, _| {
            // As if a previous temporal product had chosen a numeric measure.
            state.set_analysis_role(FieldRole::Target, Some("delivery_minutes".to_owned()));
        });
        press(&mut runtime, "analysis-other-products");
        press(&mut runtime, "analysis-product-oracle-open");
        assert_eq!(
            runtime.state.analysis.data,
            Some(DataPage::Lens(Lens::Oracle))
        );
        assert!(runtime.find("analysis-prerequisite").is_some());
        assert!(runtime.state.analysis.last_request.is_none());
    }

    #[test]
    fn ready_product_opens_and_dismisses_saved_findings_in_data() {
        for size in [(1440.0, 844.0), (1280.0, 800.0), (640.0, 480.0)] {
            let mut runtime = runtime("published-option", size);
            assert!(runtime.find("studio-pinned-result").is_none());
            press(&mut runtime, "analysis-product-pulse-open");
            assert_eq!(runtime.state.page, Page::Brain);
            assert_eq!(runtime.state.analysis.data, Some(DataPage::Profile));
            assert!(runtime.find("studio-pinned-result").is_some());
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some("analysis-product-coverage")
                    && element.rect[3] > 0.0
                    && element.visible == element.rect
            }));
            assert!(runtime.find("analysis-product-visual").is_some());
            assert!(runtime.find("analysis-brief-opening").is_some());
            assert!(runtime.find("analysis-brief-closing").is_some());
            press(&mut runtime, "analysis-visual-0-1");
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some("analysis-selected-evidence-row")
                    && element.rect[3] > 0.0
                    && element.visible == element.rect
            }));
            let modal = runtime.state.analysis.product_modal.as_ref().unwrap();
            assert_eq!(modal.mark, Some(1));
            assert!(runtime.find("analysis-product-visual").is_none());
            assert!(runtime.find("analysis-finding-0-evidence-0").is_some());
            press(&mut runtime, "analysis-product-evidence-back");
            assert!(runtime.find("analysis-visual-0-1").is_some());
            assert!(runtime.state.analysis.last_request.is_none());
            runtime.key(rune::KeyEvent {
                key: rune::Key::Escape,
                mods: rune::Mods::default(),
            });
            runtime.frame(0.6);
            assert!(runtime.find("studio-pinned-result").is_none());
            assert!(runtime
                .elements()
                .iter()
                .any(
                    |element| element.key.as_deref() == Some("analysis-product-pulse-open")
                        && element.focused
                ));
        }
    }

    #[test]
    fn published_evidence_wraps_long_labels_inside_the_detail_dialog() {
        let method = "Compare the mean for every eligible group within each of the two adjacent UTC weeks and report the change alongside the number of observations contributing to each weekly total";
        let limitation = "The comparison covers observed records and cannot establish an explanation for the difference between the periods or account for values missing from the original records";
        let mut runtime = runtime("product-evidence", (1280.0, 800.0));
        runtime.update(|state, _| {
            let modal = state.analysis.product_modal.as_mut().unwrap();
            let crate::app::Load::Ready(run) = &mut modal.run else {
                panic!("published fixture should contain a run");
            };
            run.findings[0].method = method.to_owned();
            run.findings[0].limitations = vec![limitation.to_owned()];
        });
        runtime.frame(0.4);

        let elements = runtime.elements();
        let inspector = elements
            .iter()
            .find(|element| element.key.as_deref() == Some("evidence-inspector-scroll"))
            .expect("evidence should have its own scroll region");
        for text in [method, limitation] {
            let label = elements
                .iter()
                .find(|element| {
                    element.rect[0] >= inspector.rect[0]
                        && element
                            .text
                            .as_deref()
                            .is_some_and(|value| value.contains(text))
                })
                .expect("long label should be present in the inspector");
            assert!(label.rect[0] + label.rect[2] <= inspector.rect[0] + inspector.rect[2]);
            assert!(label.rect[3] > 18.0, "long inspector label should wrap");
        }
    }

    #[test]
    fn graph_edge_opens_the_corresponding_relationship_evidence() {
        let mut runtime = runtime("product-graph", (640.0, 480.0));
        press(&mut runtime, "analysis-visual-0-0");
        assert!(runtime.find("analysis-selected-evidence-edge").is_some());
        assert!(runtime.find("analysis-finding-0-evidence-0").is_some());
    }

    #[test]
    fn supplemental_findings_open_their_source_rows_from_the_overview() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            for (scene, action) in [
                ("product-text-review", "analysis-product-text-clues"),
                ("product-spectrum-projection", "analysis-product-projection"),
            ] {
                let mut runtime = runtime(scene, size);
                press(&mut runtime, action);
                press(&mut runtime, "analysis-product-citations");
                let modal = runtime.state.analysis.product_modal.as_ref().unwrap();
                assert_eq!(modal.finding, Some(1));
                assert!(modal.mark.is_none());
                assert!(runtime.find("analysis-finding-1-evidence-0").is_some());
            }
        }
    }

    #[test]
    fn combined_products_preserve_suggested_roles_and_require_a_model_target() {
        let mut ready = runtime("profile-model", (1280.0, 800.0));
        press(&mut ready, "analysis-other-products");
        press(&mut ready, "analysis-product-change_investigation-open");
        assert_eq!(
            ready.state.analysis.data,
            Some(DataPage::Lens(Lens::ChangeInvestigation))
        );
        press(&mut ready, "analysis-run-continue");
        assert!(matches!(
            &ready.state.analysis.last_request,
            Some(AnalysisRequest::Run { scope, lens: Lens::ChangeInvestigation, mode: RunMode::Continue, .. })
                if scope.group_field.as_deref() == Some("carrier") && scope.target_field.as_deref() == Some("delivery_minutes")
        ));
        press(&mut ready, "analysis-app-back");
        press(&mut ready, "analysis-product-model_readiness-open");
        let scope = ready.state.analysis.scope.as_ref().expect("model scope");
        assert_eq!(scope.order_field.as_deref(), Some("event_time"));
        assert!(scope.target_field.is_none());
        assert!(ready.find("analysis-prerequisite").is_some());
    }

    #[test]
    fn full_analysis_requires_confirmation_and_preserves_scope() {
        let mut runtime = runtime("spectrum", (640.0, 480.0));
        let scope = runtime.state.analysis.scope.clone().expect("fixture scope");
        press(&mut runtime, "analysis-run-full");
        assert!(runtime.find("analysis-full-confirmation").is_some());
        assert!(runtime.state.analysis.last_request.is_none());
        assert!(runtime
            .state
            .analysis
            .scope
            .as_ref()
            .is_some_and(|scope| scope.target_field.is_none()));
        runtime.update(|state, _| {
            state.set_analysis_role(FieldRole::Target, scope.target_field.clone());
        });
        press(&mut runtime, "analysis-full-confirm");
        assert!(matches!(
            &runtime.state.analysis.last_request,
            Some(AnalysisRequest::Run { scope: sent, lens: Lens::Spectrum, mode: RunMode::Full, .. }) if sent == &scope
        ));
    }

    #[test]
    fn lost_submission_reply_reuses_the_request_until_success_or_scope_change() {
        let mut state = crate::tests::registered_fixture();
        assert!(state.seed_analysis_fixture("spectrum"));
        let mode = RunMode::Stage(Stage::Extract);
        state.submit_analysis_run(mode);
        let first = state.analysis.last_request.clone();
        assert!(matches!(first, Some(AnalysisRequest::Run { .. })));
        State::receive_analysis_submission(&mut state, Err("Reply was lost".to_owned()));

        state.submit_analysis_run(mode);
        assert_eq!(state.analysis.last_request, first);
        let completed = state.analysis.run.clone().expect("completed fixture job");
        State::receive_analysis_submission(&mut state, Ok(AnalysisResponse::Run(completed)));
        state.submit_analysis_run(mode);
        let next = state.analysis.last_request.clone();
        assert_ne!(next, first);

        state.set_analysis_role(FieldRole::Group, None);
        state.set_analysis_role(FieldRole::Group, Some("Region".to_owned()));
        state.submit_analysis_run(mode);
        assert_ne!(state.analysis.last_request, next);
    }

    #[test]
    fn guided_overview_lists_profile_candidates_before_any_submission() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut view = runtime("exploration-ready", size);
            assert!(view.find("analysis-lens-overview").is_some());
            for lens in ["pulse", "spectrum", "sentinel", "ensemble"] {
                assert!(view.find(&format!("analysis-overview-{lens}")).is_some());
            }
            assert!(view.find("analysis-overview-oracle").is_none());
            assert!(view.state.analysis.last_request.is_none());
            view.update(|state, _| {
                state.analysis.exploration.as_mut().unwrap().scope.revision = "different".into();
            });
            view.frame(0.5);
            assert!(view.find("analysis-overview-pulse").is_none());
        }
    }

    #[test]
    fn exploration_starts_against_the_displayed_revision_and_reuses_an_uncertain_request() {
        let mut runtime = runtime("exploration-entry", (640.0, 480.0));
        press(&mut runtime, "analysis-exploration-open");
        assert!(matches!(
            &runtime.state.analysis.last_request,
            Some(AnalysisRequest::LatestExploration { scope }) if scope.revision == "delivery-20260907"
        ));
        press(&mut runtime, "analysis-exploration-start");
        let first = runtime.state.analysis.last_request.clone();
        assert!(matches!(
            &first,
            Some(AnalysisRequest::ExplorationStart { scope, .. }) if scope.revision == "delivery-20260907"
        ));
        press(&mut runtime, "analysis-exploration-start");
        assert_eq!(runtime.state.analysis.last_request, first);
    }

    #[test]
    fn roadmap_uses_the_versioned_read_and_keeps_next_lens_review_explicit() {
        use fleetworks_contracts::analysis::ExplorationRoadmapRequest;

        let mut ui = runtime("exploration-intelligence-roadmap", (1024.0, 768.0));
        assert!(ui.find("analysis-roadmap").is_some());
        ui.update(|state, _| state.read_analysis_exploration());
        assert!(matches!(
            &ui.state.analysis.last_request,
            Some(AnalysisRequest::ExplorationRoadmap(ExplorationRoadmapRequest::Job { job_id }))
                if job_id == "fixture-exploration"
        ));
        let lookup = ui.state.analysis.last_request.clone();
        press(&mut ui, "analysis-roadmap-review-next");
        assert!(ui.find("analysis-studio-lens-spectrum").is_some());
        assert_eq!(ui.state.analysis.last_request, lookup);
        press(&mut ui, "analysis-studio-lens-back");
        assert!(ui.elements().iter().any(|element| {
            element.key.as_deref() == Some("analysis-roadmap-review-next") && element.focused
        }));
    }

    #[test]
    fn relationship_table_restores_focus_without_loading_other_records() {
        let mut ui = runtime("exploration-field-relationships", (1024.0, 768.0));
        let choice = "analysis-field-relationship-0";
        press(&mut ui, choice);
        assert!(ui.elements().iter().any(|element| {
            element.key.as_deref() == Some("analysis-field-relationship-detail") && element.focused
        }));
        assert!(ui.find("analysis-relationship-product").is_none());
        press(&mut ui, "analysis-field-relationship-map-back");
        assert!(ui
            .elements()
            .iter()
            .any(|element| { element.key.as_deref() == Some(choice) && element.focused }));
        assert!(ui.state.analysis.last_request.is_none());
    }

    fn open_studio_lens_lesson(view: &mut rune::Runtime<State>) {
        assert!(view.find("analysis-exploration-start").is_none());
        press(view, "analysis-studio-discovery");
        press(view, "analysis-studio-questions");
        press(view, "analysis-studio-next-lens");
        assert!(view.find("analysis-studio-lens-lesson").is_some());
    }

    #[test]
    fn published_exploration_advances_with_the_same_recoverable_request_at_both_sizes() {
        use fleetworks_contracts::analysis::ANALYSIS_EXPLORATION_LENS_CHOICE_FEATURE;

        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut runtime = runtime("exploration-publish", size);
            runtime.update(|state, _| {
                state
                    .connection
                    .capabilities
                    .as_mut()
                    .unwrap()
                    .features
                    .retain(|feature| feature != ANALYSIS_EXPLORATION_LENS_CHOICE_FEATURE);
            });
            runtime.frame(0.5);
            open_studio_lens_lesson(&mut runtime);
            assert!(runtime.find("analysis-studio-lens-spectrum").is_none());
            assert!(runtime.state.analysis.last_request.is_none());
            press(&mut runtime, "analysis-exploration-start");
            let first = runtime.state.analysis.last_request.clone();
            let Some(AnalysisRequest::ExplorationNext {
                previous_job_id,
                lens: None,
                request_id,
                registration_id,
            }) = &first
            else {
                panic!("expected a recommended continuation of the displayed publication");
            };
            assert_eq!(previous_job_id, "fixture-exploration");
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some("analysis-exploration-initialize") && element.focused
            }));
            runtime.update(|state, _| state.read_analysis_exploration());
            runtime.frame(0.5);
            assert_eq!(
                runtime.state.analysis.last_request,
                Some(AnalysisRequest::ExplorationStatus {
                    request_id: request_id.clone(),
                    registration_id: registration_id.clone(),
                })
            );
            press(&mut runtime, "analysis-exploration-start");
            assert_eq!(runtime.state.analysis.last_request, first);
        }
    }

    #[test]
    fn studio_lens_slide_launches_only_an_eligible_choice_and_retries_it() {
        for size in [(640.0, 480.0), (1280.0, 800.0), (1364.0, 1024.0)] {
            let mut view = runtime("exploration-publish", size);
            view.update(|state, _| {
                let snapshot = state
                    .analysis
                    .exploration
                    .as_mut()
                    .unwrap()
                    .snapshot
                    .as_mut()
                    .unwrap();
                snapshot
                    .context
                    .eligible_lenses
                    .push(Lens::ChangeInvestigation);
            });
            view.frame(0.5);
            open_studio_lens_lesson(&mut view);
            assert_visible_focus(&view, "analysis-studio-lens-spectrum");
            assert!(view.find("analysis-exploration-start").is_none());
            assert!(view.find("analysis-studio-lens-pulse").is_none());
            let key = "analysis-studio-lens-change_investigation";
            assert!(view.elements().iter().any(|element| {
                element.key.as_deref() == Some(key)
                    && element.label.as_deref() == Some("Explore Change investigation")
            }));
            view.update(|state, tx| {
                state.start_analysis_exploration_lens("stale-job", Lens::Spectrum, tx);
                state.start_analysis_exploration_lens("fixture-exploration", Lens::Oracle, tx);
            });
            assert!(view.state.analysis.last_request.is_none());
            press(&mut view, "analysis-studio-lens-back");
            assert_visible_focus(&view, "analysis-studio-next-lens");
            assert!(view.state.analysis.last_request.is_none());
            press(&mut view, "analysis-studio-next-lens");
            press(&mut view, key);
            let first = view.state.analysis.last_request.clone();
            assert!(matches!(&first, Some(AnalysisRequest::ExplorationNext {
                previous_job_id,
                lens: Some(Lens::ChangeInvestigation),
                ..
            }) if previous_job_id == "fixture-exploration"));
            assert!(!view.elements().iter().any(|element| {
                element.key.as_deref() == Some("analysis-studio-lens-spectrum") && element.focusable
            }));
            view.update(|state, tx| {
                state.start_analysis_exploration_lens("fixture-exploration", Lens::Spectrum, tx);
            });
            assert_eq!(view.state.analysis.last_request, first);
            press(&mut view, "analysis-exploration-start");
            assert_eq!(view.state.analysis.last_request, first);
        }
    }

    #[test]
    fn studio_advances_from_the_profile_map_and_verification_without_launching_work() {
        let mut view = runtime("exploration-publish", (1280.0, 800.0));
        press(&mut view, "analysis-exploration-initialize");
        assert!(view.find("analysis-studio-next-stage").is_none());
        press(&mut view, "studio-profile-map");
        press(&mut view, "analysis-studio-next-stage");
        assert_eq!(
            view.state
                .analysis
                .exploration
                .as_ref()
                .unwrap()
                .review_phase,
            Some(Phase::Explore)
        );
        press(&mut view, "analysis-studio-next-stage");
        assert!(view.find("analysis-studio-verification-path").is_some());
        assert_visible_focus(&view, "analysis-exploration-live");
        press(&mut view, "analysis-studio-next-stage");
        assert!(view.find("guided-discovery").is_some());
        press(&mut view, "analysis-studio-discovery");
        assert!(view.find("analysis-studio-questions").is_some());
        assert!(view.state.analysis.last_request.is_none());
    }

    #[test]
    fn guided_profile_and_change_comparison_preserve_the_selected_group() {
        for size in [(390.0, 1150.0), (640.0, 480.0), (1360.0, 960.0)] {
            let mut view = runtime("studio-delivery", size);
            press(&mut view, "guided-open");
            press(&mut view, "guided-back");
            press(&mut view, "review-item-1");
            press(&mut view, "review-tab-2");
            press(&mut view, "review-continue");
            press(&mut view, "analysis-visual-0-1");
            press(&mut view, "guided-next-stage");
            assert!(view.find("guided-period-comparison").is_some());
            for value in ["312000", "324000", "+2 min"] {
                assert!(
                    view.elements()
                        .iter()
                        .any(|el| el.text.as_deref() == Some(value)),
                    "{value}"
                );
            }
            press(&mut view, "guided-next-stage");
            assert!(view
                .elements()
                .iter()
                .any(|el| el.text.as_deref() == Some("PUBLISHED")));
            assert!(view.state.analysis.last_request.is_none());
        }
    }

    #[test]
    fn guided_charts_keep_the_selected_evidence_across_views() {
        for (name, key, mark, expected) in [
            ("studio-delivery", "analysis-visual-0-1", 1, "+2 min"),
            ("studio-suppliers", "studio-link-1", 2, "pier.example"),
            ("studio-churn", "analysis-visual-0-2", 2, "Tenure"),
        ] {
            for size in [(390.0, 1150.0), (640.0, 480.0), (1360.0, 960.0)] {
                let mut view = runtime(name, size);
                press(&mut view, "guided-open");
                let [left, _, width, _] = view.presented("guided-analysis").unwrap().0;
                assert!(
                    left >= 0.0 && left + width <= size.0,
                    "guided canvas clipped at {size:?}"
                );
                press(&mut view, key);
                assert!(view
                    .elements()
                    .iter()
                    .any(|e| e.text.as_deref() == Some(expected)));
                press(&mut view, "analysis-studio-table");
                assert!(view.find("analysis-studio-table-row-0").is_some());
                press(&mut view, "guided-source");
                assert!(view.find("evidence-inspector").is_some());
                assert_eq!(
                    view.state
                        .analysis
                        .exploration
                        .as_ref()
                        .unwrap()
                        .studio
                        .selected_mark,
                    Some(mark)
                );
                press(&mut view, crate::analysis::exploration::EVIDENCE_BACK_KEY);
                press(&mut view, "analysis-studio-visual");
                assert!(view.find(key).is_some());
                assert!(view.state.analysis.last_request.is_none());
            }
        }
    }

    #[test]
    fn studio_moves_between_findings_without_changing_the_run_scope() {
        let mut runtime = findings("studio-delivery", (1280.0, 800.0));
        let source = runtime.state.analysis.scope.clone();
        assert!(runtime.find("analysis-product-coverage").is_some());
        press(&mut runtime, "analysis-studio-next-step");
        let exploration = runtime.state.analysis.exploration.as_ref().unwrap();
        assert_eq!(exploration.review_phase, Some(Phase::Publish));
        assert_eq!(exploration.review_step, 1);
        assert_eq!(runtime.state.analysis.scope, source);
        press(&mut runtime, "analysis-exploration-verify");
        let exploration = runtime.state.analysis.exploration.as_ref().unwrap();
        assert_eq!(exploration.review_phase, Some(Phase::Verify));
        assert_eq!(exploration.review_step, 0);
        press(&mut runtime, "guided-menu");
        press(&mut runtime, "guided-advanced");
        assert!(runtime
            .find("analysis-exploration-receipt-Verify")
            .is_some());
    }

    #[test]
    fn run_disclosures_share_a_single_slot_and_never_submit_work() {
        for (scene, size) in [
            ("studio-delivery", (1280.0, 800.0)),
            ("exploration-verify", (1280.0, 800.0)),
            ("studio-delivery", (640.0, 480.0)),
        ] {
            let mut view = runtime(scene, size);
            assert!(view.find("live-analysis-body").is_none());
            assert!(view.find("live-analysis").is_none());
            press(&mut view, "live-trace");
            for key in ["live-analysis", "live-execution", "live-results"] {
                press(&mut view, key);
                let body = format!("{key}-body");
                assert!(view.find(&body).is_some());
                assert!(view.state.analysis.last_request.is_none());
            }
            press(&mut view, "live-trace");
            assert_eq!(view.state.analysis.run_view, None);
            assert!(view.state.analysis.last_request.is_none());
        }
    }

    #[test]
    fn studio_completed_run_shows_planning_sample_and_verification_coverage() {
        let mut runtime = runtime("studio-delivery", (640.0, 480.0));
        let reason = "Ranked from a stable 256-row sample of 48000 profiled records. 256 of 256 evaluated records have usable values for the selected roles.";
        let predecessor = "a".repeat(144);
        runtime.update(|state, _| {
            let exploration = state.analysis.exploration.as_mut().unwrap();
            let context = &mut exploration.snapshot.as_mut().unwrap().context;
            context.policy_version = "deep-sets-sample-v1:fixture".to_owned();
            context.selection_reason = reason.to_owned();
            context.previous_job_id = Some(predecessor.clone());
        });
        runtime.frame(0.5);
        press(&mut runtime, "analysis-studio-more");
        press(&mut runtime, "analysis-exploration-details");

        let [left, _, width, _] = runtime.presented("analysis-exploration-body").unwrap().0;
        let elements = runtime.elements();
        let policy_line_height = elements
            .iter()
            .find(|item| item.text.as_deref() == Some("Policy deep-sets-sample-v1:fixture"))
            .unwrap()
            .rect[3];
        for (key, text) in [
            ("analysis-exploration-selection-reason", reason.to_owned()),
            (
                "analysis-exploration-previous-job",
                format!("Previous job {predecessor}"),
            ),
        ] {
            let element = elements
                .iter()
                .find(|item| item.key.as_deref() == Some(key))
                .unwrap();
            assert_eq!(element.text.as_deref(), Some(text.as_str()));
            let [x, _, text_width, height] = element.rect;
            assert!(
                x >= left && x + text_width <= left + width && height > policy_line_height,
                "{key} at {:?} should wrap inside the workspace starting at {left} with width {width}",
                element.rect,
            );
        }
        assert!(elements.iter().any(|element| {
            element.key.as_deref() == Some("analysis-product-coverage")
                && element.text.as_deref()
                    == Some("Verification · 48000 of 48000 rows examined · Full revision scan")
        }));
    }

    #[test]
    fn studio_restores_a_bookmarked_finding_by_identity() {
        let mut runtime = findings("studio-delivery", (1280.0, 800.0));
        press(&mut runtime, "analysis-studio-next-step");
        press(&mut runtime, "analysis-studio-save-position");
        press(&mut runtime, "analysis-exploration-verify");
        press(&mut runtime, "analysis-studio-resume-position");
        let exploration = runtime.state.analysis.exploration.as_ref().unwrap();
        assert_eq!(exploration.review_phase, Some(Phase::Publish));
        assert_eq!(exploration.review_step, 1);
        assert_eq!(
            exploration
                .bookmark
                .as_ref()
                .and_then(|bookmark| bookmark.finding_id.as_deref()),
            Some("studio-delivery-1"),
        );
    }

    #[test]
    fn studio_resume_preserves_an_uncertain_continuation_request() {
        let mut runtime = runtime("exploration-publish", (1280.0, 800.0));
        press(&mut runtime, "analysis-studio-save-position");
        open_studio_lens_lesson(&mut runtime);
        press(&mut runtime, "analysis-studio-lens-spectrum");
        let pending = runtime.state.analysis.last_request.clone();
        assert!(matches!(
            pending,
            Some(AnalysisRequest::ExplorationNext {
                lens: Some(Lens::Spectrum),
                ..
            })
        ));
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some("analysis-studio-resume-position") && !element.focusable
        }));
        runtime.update(State::restore_analysis_position);
        assert_eq!(
            runtime
                .state
                .analysis
                .exploration
                .as_ref()
                .unwrap()
                .review_phase,
            None,
        );

        press(&mut runtime, "analysis-exploration-start");
        assert_eq!(runtime.state.analysis.last_request, pending);
    }

    fn assert_visible_focus(runtime: &rune::Runtime<State>, key: &str) {
        assert!(
            runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(key) && element.focused && element.visible[3] > 0.0
            }),
            "expected focus on visible {key}"
        );
    }

    #[test]
    fn compact_studio_finding_choices_return_focus_to_the_collapsed_list() {
        let mut runtime = runtime("studio-explore", (640.0, 480.0));
        press(&mut runtime, "guided-menu");
        press(&mut runtime, "guided-advanced");
        let picker_key = "analysis-studio-findings";
        for (choice, label) in [
            ("analysis-studio-finding-1", "Findings & sources · 2 of 2"),
            ("analysis-studio-prev-step", "Findings & sources · 1 of 2"),
            ("analysis-studio-next-step", "Findings & sources · 2 of 2"),
        ] {
            press(&mut runtime, picker_key);
            press(&mut runtime, choice);
            assert!(runtime.find("analysis-studio-finding-1").is_none());
            assert_visible_focus(&runtime, picker_key);
            let elements = runtime.elements();
            let (index, picker) = elements
                .iter()
                .enumerate()
                .find(|(_, element)| element.key.as_deref() == Some(picker_key))
                .expect("the collapsed findings picker should remain visible");
            assert_eq!(picker.label.as_deref(), Some(label));
            assert!(
                elements.iter().any(|element| {
                    element.parent == Some(index)
                        && element.text.as_deref() == Some(label)
                        && element.visible == element.rect
                }),
                "expected the complete findings label to be visible: {label}",
            );
        }
    }

    #[test]
    fn compact_studio_findings_support_enter_and_tab_navigation() {
        const PICKER: &str = "analysis-studio-findings";
        const FIRST: &str = "analysis-studio-finding-0";
        const SECOND: &str = "analysis-studio-finding-1";
        let mut runtime = findings("studio-suppliers", (640.0, 480.0));
        runtime.set_full_keyboard_access(true);
        let key = |runtime: &mut rune::Runtime<State>, key, shift| {
            runtime.key(rune::KeyEvent {
                key,
                mods: rune::Mods {
                    shift,
                    ..Default::default()
                },
            });
            runtime.frame(0.25);
        };
        let assert_picker = |runtime: &rune::Runtime<State>, label| {
            assert_visible_focus(runtime, PICKER);
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(PICKER) && element.label.as_deref() == Some(label)
            }));
        };
        for _ in 0..40 {
            if runtime
                .elements()
                .iter()
                .any(|element| element.key.as_deref() == Some(PICKER) && element.focused)
            {
                break;
            }
            key(&mut runtime, rune::Key::Tab, false);
        }
        assert_visible_focus(&runtime, PICKER);
        key(&mut runtime, rune::Key::Enter, true);
        assert!(runtime.find(FIRST).is_none());
        key(&mut runtime, rune::Key::Enter, false);
        runtime.repeat_key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods::default(),
        });
        runtime.frame(0.25);
        assert!(runtime.find(FIRST).is_some());
        key(&mut runtime, rune::Key::Tab, false);
        assert_visible_focus(&runtime, FIRST);
        key(&mut runtime, rune::Key::Tab, false);
        assert_visible_focus(&runtime, SECOND);
        key(&mut runtime, rune::Key::Tab, true);
        assert_visible_focus(&runtime, FIRST);
        key(&mut runtime, rune::Key::Tab, false);
        key(&mut runtime, rune::Key::Enter, false);
        assert!(runtime.find(SECOND).is_none());
        assert_picker(&runtime, "Findings & sources · 2 of 4");

        for (choice, label) in [
            ("analysis-studio-prev-step", "Findings & sources · 1 of 4"),
            ("analysis-studio-next-step", "Findings & sources · 2 of 4"),
        ] {
            key(&mut runtime, rune::Key::Enter, false);
            for _ in 0..5 {
                key(&mut runtime, rune::Key::Tab, false);
            }
            assert_visible_focus(&runtime, choice);
            key(&mut runtime, rune::Key::Enter, false);
            assert!(runtime.find(FIRST).is_none());
            assert_picker(&runtime, label);
        }
    }

    #[test]
    fn studio_filters_a_saved_group_and_clears_selection_when_regrouping() {
        let mut runtime = runtime("studio-explore", (1280.0, 800.0));
        press(&mut runtime, "guided-menu");
        press(&mut runtime, "guided-advanced");
        press(&mut runtime, "analysis-studio-compare");
        assert!(
            runtime
                .state
                .analysis
                .exploration
                .as_ref()
                .unwrap()
                .studio
                .compare_counts
        );
        press(&mut runtime, "analysis-studio-filter");
        press(&mut runtime, "analysis-studio-filter-1");
        assert_visible_focus(&runtime, "analysis-studio-filter");
        assert!(runtime.find("analysis-visual-0-0").is_none());
        assert!(runtime.find("analysis-visual-0-1").is_some());
        press(&mut runtime, "analysis-studio-group-1");
        assert_visible_focus(&runtime, "analysis-studio-finding-1");
        let exploration = runtime.state.analysis.exploration.as_ref().unwrap();
        assert_eq!(exploration.review_step, 1);
        assert!(!exploration.studio.compare_counts);
        assert_eq!(exploration.studio.filter, None);
        assert_eq!(exploration.studio.selected_mark, None);
        press(&mut runtime, "analysis-studio-table");
        assert!(runtime.find("analysis-studio-table-row-0").is_some());
        assert!(runtime.find("analysis-chart-1").is_none());
    }

    #[test]
    fn studio_keeps_ordered_axes_distinct_from_groups_and_labels_series_filters() {
        let mut runtime = runtime("studio-explore", (1280.0, 800.0));
        runtime.update(|state, _| {
            let exploration = state.analysis.exploration.as_mut().unwrap();
            let run = &mut exploration.snapshot.as_mut().unwrap().run;
            run.lens = Lens::Pulse;
            run.scope.group_field = Some("Carrier".into());
            let marks = [("Atlas", 54), ("Boreal", 72)]
                .into_iter()
                .map(|(series, value)| {
                    let mut mark = ChartMark::new("2026-08-24", value.into());
                    mark.position = Some(0);
                    mark.section = Some(series.into());
                    mark
                })
                .collect();
            let mut chart = ChartData::new(ChartKind::Line, "Mean duration_minutes", marks);
            chart.x_label = Some("Week starting (UTC)".into());
            let mut weekly = Finding::new(
                "Observed weekly trend".into(),
                "Each series shows the mean for its carrier and week.".into(),
                "UTC week buckets".into(),
                Verification::Observed,
            )
            .with_stage(Stage::Analyze);
            weekly.chart = Some(chart);
            let mut distribution = Finding::new(
                "Duration distribution".into(),
                "Durations are counted in bins.".into(),
                "Bucket counts".into(),
                Verification::Observed,
            )
            .with_stage(Stage::Analyze);
            let mut mark = ChartMark::new("[0, 60)", 12.into());
            mark.bounds = Some([0.into(), 60.into()]);
            let mut chart = ChartData::new(ChartKind::Histogram, "Records", vec![mark]);
            chart.x_label = Some("duration_minutes".into());
            distribution.chart = Some(chart);
            run.findings = vec![weekly, distribution];
        });
        runtime.frame(0.5);
        assert!(runtime.find("analysis-studio-group-1").is_none());
        let elements = runtime.elements();
        assert!(elements.iter().any(|element| {
            element.key.as_deref() == Some("analysis-studio-finding-0")
                && element.label.as_deref() == Some("Observed weekly trend")
        }));
        assert!(elements
            .iter()
            .any(|element| { element.text.as_deref() == Some("Week starting (UTC)") }));
        assert!(!elements.iter().any(|element| {
            element
                .text
                .as_deref()
                .is_some_and(|text| text.starts_with("Grouped by"))
        }));

        press(&mut runtime, "analysis-studio-filter");
        let elements = runtime.elements();
        for (key, label) in [
            ("analysis-studio-filter-0", "Atlas · 2026-08-24"),
            ("analysis-studio-filter-1", "Boreal · 2026-08-24"),
        ] {
            assert!(elements.iter().any(|element| {
                element.key.as_deref() == Some(key) && element.label.as_deref() == Some(label)
            }));
        }
        press(&mut runtime, "analysis-studio-filter-1");
        assert!(runtime.find("analysis-visual-0-0").is_none());
        assert!(runtime.find("analysis-visual-0-1").is_some());
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some("analysis-studio-filter")
                && element.label.as_deref() == Some("Filter · Boreal · 2026-08-24")
        }));
    }

    #[test]
    fn studio_shared_edges_keep_the_same_meaning_in_graph_table_and_inspector() {
        let mut runtime = findings("studio-suppliers", (1280.0, 800.0));
        let label = "501 · North Pier Supply ↔ 18 Bay St · Shared attribute";
        assert!(runtime.find("analysis-studio-evidence-inspector").is_none());
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some("source-visual-0-0")
                && element.label.as_deref() == Some(label)
        }));
        press(&mut runtime, "source-visual-0-0");
        assert!(runtime.find("analysis-studio-evidence-inspector").is_some());
        assert!(runtime
            .elements()
            .iter()
            .any(|element| element.text.as_deref() == Some(label)));
        press(&mut runtime, EVIDENCE_BACK_KEY);

        press(&mut runtime, "analysis-studio-table");
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some("analysis-studio-table-row-0")
                && element.label.as_deref() == Some(label)
        }));
    }

    #[test]
    fn an_exact_saved_finding_opens_in_the_studio_result_canvas() {
        let mut runtime = runtime("studio-delivery", (640.0, 480.0));
        runtime.update(|state, tx| {
            let run = state
                .analysis
                .exploration
                .as_ref()
                .unwrap()
                .snapshot
                .as_ref()
                .unwrap()
                .run
                .clone();
            let reference =
                crate::studio_workspace::finding_reference(&run, &run.findings[1]).unwrap();
            state.open_studio_finding(reference, tx);
            let product = state.analysis.product_modal.as_mut().unwrap();
            assert_eq!(product.job_id, run.job_id);
            assert!(product.scope.as_ref().is_some_and(|scope| {
                scope.dataset == run.scope.dataset && scope.revision == run.scope.revision
            }));
            // A synthetic companion completion drives the same saved-result renderer.
            product.finding = Some(1);
            product.run = Load::Ready(run);
        });
        runtime.frame(0.5);
        assert!(runtime.find("studio-pinned-result").is_some());
        assert!(runtime.find("analysis-product-dialog").is_none());
        assert!(runtime.find("evidence-inspector").is_none());
        runtime.update(State::studio_inspector_toggle);
        runtime.frame(0.8);
        assert!(runtime.find("evidence-inspector").is_some());
        press(&mut runtime, "studio-pinned-result-back");
        assert!(runtime.find("studio-pinned-result").is_none());
    }

    #[test]
    fn learned_results_open_first_but_keep_explicit_evidence_selection() {
        use fleetworks_contracts::analysis::FindingProducer;
        let runtime = runtime("studio-delivery", (640.0, 480.0));
        let mut snapshot = runtime
            .state
            .analysis
            .exploration
            .as_ref()
            .unwrap()
            .snapshot
            .as_ref()
            .unwrap()
            .clone();
        for lens in [Lens::Sentinel, Lens::Resolve, Lens::Pulse] {
            snapshot.run.lens = lens;
            let mut base = snapshot.run.findings[0].clone();
            base.lens = Some(lens);
            base.stage = Stage::Analyze;
            let mut learned = base.clone();
            learned.title = "Learned result".into();
            let mut receipt = learned.resolved_provenance();
            receipt.producer = FindingProducer::NeuralAnalysis {
                model: "fixture".into(),
                sha256: "a".repeat(64),
            };
            learned.provenance = Some(receipt);
            snapshot.run.findings = vec![base, learned];
            assert_eq!(
                super::exploration::stage_findings(&snapshot, Phase::Explore)[0].0,
                1
            );
            assert_eq!(
                crate::analysis_views::product_overview_index(&snapshot.run, None),
                Some(1)
            );
            assert_eq!(
                crate::analysis_views::product_overview_index(&snapshot.run, Some(0)),
                Some(0)
            );
        }
    }

    #[test]
    fn fresh_studio_finding_opens_patterns_and_can_reveal_the_compact_chart() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut runtime = runtime("studio-delivery", size);
            assert!(runtime.find("toolbar-inspector").is_some());
            assert!(runtime.find("evidence-inspector").is_none());
            assert!(runtime.find("discovery-sky").is_some());
            assert!(runtime.find("analysis-chart-0").is_none());
            assert!(runtime.find("analysis-products").is_none());
            press(&mut runtime, "analysis-studio-discovery");
            assert!(runtime.find("discovery-sky").is_none());
            assert!(
                runtime.elements().iter().any(|element| {
                    element.key.as_deref() == Some("analysis-chart-0") && element.visible[3] > 0.0
                }),
                "the chart should begin within the collapsed result viewport at {size:?}"
            );
        }
    }

    #[test]
    fn product_workbench_preserves_scope_until_an_explicit_finding_change() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut state = crate::tests::registered_fixture();
            let csv = include_str!("../../../tools/dataset-evaluation/snapshots/weather.csv");
            assert!(state.seed_weather_fixture("overview", csv));
            let mut view = rune::Runtime::new(
                state,
                crate::app::view,
                size,
                rune::Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            view.frame(0.0);
            view.frame(0.1);
            let scope = view.state.analysis.scope.clone();
            press(&mut view, "analysis-products-atlas-open");
            press(&mut view, "analysis-atlas-mark-2");
            press(&mut view, "analysis-product-next");
            assert_eq!(
                view.state
                    .analysis
                    .exploration
                    .as_ref()
                    .unwrap()
                    .studio
                    .product_cursor,
                3
            );
            assert_eq!(
                view.elements()
                    .iter()
                    .filter(|el| el.key.as_deref() == Some("analysis-product-selection"))
                    .count(),
                1
            );
            press(&mut view, "analysis-product-expand");
            assert!(view.find("analysis-product-evidence").is_none());
            press(&mut view, "analysis-products-pulse");
            assert!(view.find("analysis-product-evidence").is_some());
            press(&mut view, "analysis-pulse-mark-6");
            assert_eq!(
                view.state
                    .analysis
                    .exploration
                    .as_ref()
                    .unwrap()
                    .studio
                    .product_cursor,
                6
            );
            press(&mut view, "analysis-products-frontier");
            press(&mut view, "analysis-frontier-field-1");
            assert_eq!(
                view.state
                    .analysis
                    .exploration
                    .as_ref()
                    .unwrap()
                    .studio
                    .product_cursor,
                1
            );
            press(&mut view, "analysis-products-synthesis");
            press(&mut view, "analysis-product-chapter-2");
            let e = view.state.analysis.exploration.as_ref().unwrap();
            assert_eq!(e.review_step, 0);
            assert_eq!(e.studio.product_cursor, 0);
            press(&mut view, "analysis-product-open-2");
            let e = view.state.analysis.exploration.as_ref().unwrap();
            assert_eq!(e.review_step, 2);
            assert_eq!(e.studio.product_family, None);
            assert_eq!(view.state.analysis.scope, scope);
            assert!(view.state.analysis.last_request.is_none());
        }
    }

    #[test]
    fn product_tabs_preserve_primary_and_review_does_not_start_a_job() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut view = findings("studio-delivery", size);
            press(&mut view, "analysis-studio-related-1");
            for family in ["atlas", "pulse", "synthesis", "frontier"] {
                press(&mut view, &format!("analysis-products-{family}"));
                assert!(view.find("analysis-chart-1").is_some());
                assert!(view.state.analysis.last_request.is_none());
            }
            press(&mut view, "analysis-frontier-review");
            assert!(view.find("analysis-studio-lens-lesson").is_some());
            assert!(view.state.analysis.last_request.is_none());
            press(&mut view, "analysis-studio-lens-back");
            assert_visible_focus(&view, "analysis-frontier-review");
            assert!(view.find("analysis-chart-1").is_some());
        }
    }

    #[test]
    fn studio_related_evidence_opens_saved_finding_without_submitting_a_run() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut runtime = findings("studio-delivery", size);
            let original_scope = runtime.state.analysis.scope.clone();
            let original_job = runtime
                .state
                .analysis
                .exploration
                .as_ref()
                .unwrap()
                .snapshot
                .as_ref()
                .unwrap()
                .run
                .job_id
                .clone();
            assert!(runtime.find("analysis-studio-related-1").is_some());
            press(&mut runtime, "analysis-studio-related-1");
            assert!(runtime.find("analysis-chart-1").is_some());
            assert_eq!(runtime.state.analysis.scope, original_scope);
            assert_eq!(
                runtime
                    .state
                    .analysis
                    .exploration
                    .as_ref()
                    .unwrap()
                    .snapshot
                    .as_ref()
                    .unwrap()
                    .run
                    .job_id,
                original_job
            );
            assert!(runtime.state.analysis.last_request.is_none());
        }
    }

    #[test]
    fn studio_compact_evidence_returns_to_the_same_finding() {
        let mut runtime = runtime("studio-compact-evidence", (640.0, 480.0));
        assert!(runtime.find("analysis-studio-evidence-inspector").is_some());
        assert!(runtime.find("analysis-studio-workspace").is_some());
        assert!(runtime.find("analysis-evidence-dialog").is_none());
        assert!(runtime.find("studio-inline-evidence").is_some());
        assert!(runtime.find("analysis-chart-0").is_some());
        assert!(runtime.find("evidence-inspector-evidence").is_none());
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some("analysis-studio-evidence-source")
                && element.text.as_deref().is_some_and(|text| {
                    text.starts_with("delivery_events.csv · Revision fixture-03 · Run ")
                })
                && element.rect[2] > 0.0
        }));
        for distinct_period in [
            "Aug 17 · 324000 minutes total · 6000 eligible rows",
            "Aug 24 · 432000 minutes total · 6000 eligible rows",
        ] {
            assert!(
                runtime
                    .elements()
                    .iter()
                    .any(|element| { element.text.as_deref() == Some(distinct_period) }),
                "{distinct_period}"
            );
        }
        press(&mut runtime, EVIDENCE_BACK_KEY);
        assert!(runtime.find("analysis-studio-workspace").is_some());
        assert_eq!(
            runtime
                .state
                .analysis
                .exploration
                .as_ref()
                .unwrap()
                .studio
                .selected_mark,
            Some(0),
        );
    }

    #[test]
    fn studio_discovery_opens_the_selected_evidence_and_respects_registration() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut view = runtime("studio-delivery", size);
            assert!(view.find("guided-discovery").is_some());
            assert_visible_pattern_explanation(&mut view);
            press(&mut view, "analysis-studio-discovery");
            assert!(view.find("guided-discovery").is_none());
            assert!(view.find("discovery-explanation").is_none());
            press(&mut view, "analysis-studio-discovery");
            assert!(view.find("guided-discovery").is_some());
            assert!(view.find("discovery-explanation").is_some());
            press(&mut view, "discover-guide");
            assert!(view.find("discover-reset").is_some());
            assert!(view.find("discover-activity").is_none());
            assert!(view.find("discovery-sky").is_some());
            press(&mut view, "discover-undo");
            assert!(view.find("discover-reset").is_none());
            press(&mut view, "discover-follow");
            assert!(view.find("discover-undo").is_some());
            press(&mut view, "discover-restart");
            assert!(view.find("discover-undo").is_none());
            press(&mut view, "discovery-source");
            assert!(view.find("analysis-selected-evidence-row").is_some());
            let modal = view.state.analysis.product_modal.as_ref().unwrap();
            assert_eq!(modal.finding, Some(0));
            let seed = modal.mark.unwrap();
            view.key(rune::KeyEvent {
                key: rune::Key::Escape,
                mods: rune::Mods::default(),
            });
            view.frame(1.0);
            assert_visible_focus(&view, "discovery-source");
            press(&mut view, "discovery-match-source");
            let modal = view.state.analysis.product_modal.as_ref().unwrap();
            assert_eq!(modal.finding, Some(0));
            assert_ne!(modal.mark.unwrap(), seed);
            view.update(|state, tx| {
                state.dismiss_analysis_output(tx);
                state.registration.context = None;
                assert!(state.studio_discovery().is_none());
            });
            view.frame(1.5);
            assert!(view.find("guided-discovery").is_none());
            assert!(view.find("discovery-explanation").is_none());
        }
    }

    #[test]
    fn pattern_branch_opens_its_own_mark_and_round_trips_without_a_new_run() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut view = runtime("studio-delivery", size);
            let scope = view.state.analysis.scope.clone();
            press(&mut view, "discover-follow");
            press(&mut view, "discovery-source");
            let mark = view.state.analysis.product_modal.as_ref().unwrap().mark;
            assert!(mark.is_some());
            view.update(State::dismiss_analysis_output);
            view.frame(1.0);
            press(&mut view, "analysis-studio-discovery");
            let studio = &view.state.analysis.exploration.as_ref().unwrap().studio;
            assert_eq!(studio.selected_mark, mark);
            assert!(view.find("analysis-chart-0").is_some());
            assert!(view.find("guided-discovery").is_none());
            press(&mut view, "analysis-studio-discovery");
            assert!(view.find("discover-undo").is_some());
            assert!(view.find("analysis-chart-0").is_none());
            press(&mut view, "discovery-source");
            assert_eq!(
                view.state.analysis.product_modal.as_ref().unwrap().mark,
                mark
            );
            assert_eq!(view.state.analysis.scope, scope);
            assert!(view.state.analysis.last_request.is_none());
        }
    }

    #[test]
    fn studio_saved_evidence_keeps_the_selected_comparison_row() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut runtime = findings("studio-suppliers", size);
            if size.0 == 640.0 {
                press(&mut runtime, "analysis-studio-findings");
            }
            press(&mut runtime, "analysis-studio-finding-1");
            press(&mut runtime, "analysis-studio-table-row-2");
            press(&mut runtime, SOURCE_EXAMPLES_KEY);
            assert!(runtime.find("analysis-product-dialog").is_some());
            let elements = runtime.elements();
            let selected = elements
                .iter()
                .position(|element| {
                    element.key.as_deref() == Some("analysis-selected-evidence-row")
                })
                .expect("the selected comparison should be marked in saved evidence");
            for value in ["tax_id", "T-101", "T-208"] {
                assert!(
                    elements.iter().any(|element| {
                        element.parent == Some(selected)
                            && element
                                .text
                                .as_deref()
                                .is_some_and(|text| text.ends_with(value))
                    }),
                    "missing {value} in the selected row at {size:?}"
                );
            }
        }
    }

    #[test]
    fn studio_dismissing_saved_evidence_returns_focus_to_its_opener() {
        for (scene, size, opener) in [
            (
                "studio-compact-evidence",
                (640.0, 480.0),
                SOURCE_EXAMPLES_KEY,
            ),
            ("studio-explore", (1280.0, 800.0), SOURCE_EXAMPLES_KEY),
            ("studio-delivery", (1280.0, 800.0), SOURCE_EXAMPLES_KEY),
            ("studio-delivery", (1280.0, 800.0), PRODUCT_KEY),
        ] {
            let mut runtime = if scene == "studio-delivery" {
                findings(scene, size)
            } else {
                runtime(scene, size)
            };
            if opener == SOURCE_EXAMPLES_KEY && scene != "studio-compact-evidence" {
                press(&mut runtime, crate::analysis::exploration::EVIDENCE_KEY);
            } else if scene == "studio-delivery" {
                press(&mut runtime, "analysis-studio-more");
            }
            if opener == SOURCE_EXAMPLES_KEY {
                assert!(runtime.find("analysis-studio-related-views").is_none());
            }
            press(&mut runtime, opener);
            if opener == SOURCE_EXAMPLES_KEY {
                assert!(runtime.find("analysis-studio-related-views").is_none());
            }
            let surface = if opener == PRODUCT_KEY {
                "studio-pinned-result"
            } else {
                "analysis-product-dialog"
            };
            assert!(runtime.find(surface).is_some());
            runtime.key(rune::KeyEvent {
                key: rune::Key::Escape,
                mods: rune::Mods::default(),
            });
            runtime.frame(1.0);
            assert!(runtime.find(surface).is_none());
            assert_visible_focus(&runtime, opener);
        }
    }

    #[test]
    fn studio_compact_evidence_returns_focus_to_the_opening_mark_or_row() {
        for (view, opener) in [
            ("analysis-studio-chart", "analysis-visual-0-1"),
            ("analysis-studio-table", "analysis-studio-table-row-1"),
        ] {
            let mut runtime = findings("studio-delivery", (640.0, 480.0));
            press(&mut runtime, view);
            press(&mut runtime, opener);
            assert!(runtime.find("analysis-studio-evidence-inspector").is_some());
            press(&mut runtime, EVIDENCE_BACK_KEY);
            runtime.frame(1.0);
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(opener)
                    && element.focused
                    && element.visible[3] > 0.0
            }));
        }
    }

    #[test]
    fn guided_combined_fields_follow_the_selected_field_to_its_source() {
        let mut view = runtime("studio-combined-fields", (1360.0, 960.0));
        press(&mut view, "guided-open");
        press(&mut view, "studio-compare-fields");
        assert!(view.find("studio-series-field-3").is_none());
        press(&mut view, "studio-series-field-1");
        assert!(view.find("guided-analysis").is_some());
        assert!(view.find("evidence-inspector").is_some());
        assert_eq!(
            view.state
                .analysis
                .exploration
                .as_ref()
                .unwrap()
                .review_step,
            1
        );
    }

    #[test]
    fn combined_fields_keep_separate_evidence_and_skip_mismatched_categories() {
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut app = runtime("studio-combined-fields", size);
            assert!(app.find("studio-combined-fields").is_some());
            assert!(app.find("studio-series-field-3").is_none());
            assert!(app.elements().iter().any(|element| {
                element
                    .text
                    .as_deref()
                    .is_some_and(|text| text.starts_with("3 fields · 2 distinct patterns"))
            }));
            press(&mut app, "studio-series-field-1");
            assert!(app.find("studio-combined-fields").is_none());
            assert!(app.find("analysis-studio-evidence-inspector").is_some());
            assert_eq!(
                app.state.analysis.exploration.as_ref().unwrap().review_step,
                1
            );
            press(&mut app, EVIDENCE_BACK_KEY);
            press(&mut app, "studio-compare-fields");
            assert!(app.find("studio-combined-fields").is_some());
        }
    }

    #[test]
    fn studio_distribution_choices_distinguish_columns_and_keep_their_full_names() {
        for size in [(1280.0, 800.0), (640.0, 480.0)] {
            let mut runtime = findings("studio-suppliers", size);
            let compact = size.0 == 640.0;
            for (index, field) in [(2, "address"), (3, "contact_domain")] {
                if compact {
                    press(&mut runtime, "analysis-studio-findings");
                }
                let key = format!("analysis-studio-finding-{index}");
                let title = format!("Distribution of {field}");
                let elements = runtime.elements();
                let (parent, button) = elements
                    .iter()
                    .enumerate()
                    .find(|(_, e)| e.key.as_deref() == Some(key.as_str()))
                    .unwrap();
                assert_eq!(button.label.as_deref(), Some(title.as_str()));
                let visible = if compact { title.as_str() } else { field };
                assert!(
                    elements
                        .iter()
                        .any(|e| e.parent == Some(parent) && e.text.as_deref() == Some(visible)),
                    "{visible}"
                );
                press(&mut runtime, &key);
                assert!(runtime
                    .elements()
                    .iter()
                    .any(|e| e.key.as_deref() == Some("analysis-exploration-heading")
                        && e.text.as_deref() == Some(title.as_str())));
            }
        }
    }

    #[test]
    fn studio_sidebar_finding_label_stays_inside_its_button() {
        let runtime = findings("studio-suppliers", (1280.0, 800.0));
        let elements = runtime.elements();
        let (button_index, button) = elements
            .iter()
            .enumerate()
            .find(|(_, element)| element.key.as_deref() == Some("analysis-studio-finding-1"))
            .unwrap();
        assert_eq!(button.label.as_deref(), Some("Highest-ranked candidate"));
        for child in elements
            .iter()
            .filter(|element| element.parent == Some(button_index))
        {
            let [x, _, width, _] = child.rect;
            assert!(x >= button.rect[0] && x + width <= button.rect[0] + button.rect[2]);
        }
    }

    #[test]
    fn import_notice_reuses_the_current_draft_and_restores_the_inbox_action() {
        let mut runtime = runtime("import", (640.0, 480.0));
        let path = runtime.state.analysis.csv.path.clone();
        runtime.update(|state, tx| {
            state.analysis.csv.headers =
                Load::Failed(super::import_preview::INVALID_ENCODING.to_owned());
            state.record_analysis_import_issue();
            state.close_analysis_data(tx);
            state.navigate_destination(Page::Workstation, tx);
            state.observe_inbox_snapshot();
            state.open_inbox();
        });
        runtime.frame(0.2);
        assert_eq!(runtime.state.inbox.unread(), 1);
        let id = runtime.state.inbox.latest_notice_id();
        let action = format!("inbox-item-{id}-fix");
        runtime.update(|state, _| {
            state.observe_inbox_snapshot();
            assert_eq!(
                state.inbox.latest_notice_id(),
                id,
                "same failure was duplicated"
            );
        });

        press(&mut runtime, &action);
        assert_eq!(runtime.state.analysis.data, Some(DataPage::Import));
        assert_eq!(runtime.state.analysis.csv.path, path);
        assert!(!runtime.state.inbox.open);
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Back to Inbox"));

        runtime.update(State::close_analysis_data);
        runtime.frame(0.6);
        assert!(runtime.state.inbox.open);
        assert!(runtime
            .elements()
            .iter()
            .any(|element| { element.key.as_deref() == Some(action.as_str()) && element.focused }));
        let (revision, _) = runtime
            .state
            .analysis_import_issue()
            .expect("retryable failure");
        runtime.update(|state, tx| {
            state.invalidate_origin();
            state.repair_analysis_import_from_inbox(revision, action.clone(), tx);
        });
        runtime.frame(0.7);
        assert!(runtime.state.analysis_import_issue().is_none());
        assert!(runtime.state.analysis.data.is_none());
        assert_eq!(runtime.state.inbox.unread(), 0);
    }

    #[test]
    fn compact_import_wraps_long_unbroken_filenames_headers_and_errors() {
        let mut runtime = runtime("import", (640.0, 480.0));
        let filename = format!("{}.csv", "W".repeat(120));
        let field = "M".repeat(100);
        let error = format!("Invalid header {}", "Z".repeat(120));
        runtime.update(|state, _| {
            state.analysis.csv.path = Some(filename.clone().into());
            state.analysis.csv.headers = Load::Ready(vec![field.clone()]);
            state.analysis.csv.error = Some(error.clone());
        });
        runtime.frame(0.5);
        let [panel_x, _, panel_width, _] = runtime.presented("analysis-import-options").unwrap().0;
        let elements = runtime.elements();
        for value in [&filename, &field, &error] {
            let element = elements
                .iter()
                .find(|element| element.text.as_ref() == Some(value))
                .unwrap();
            let [x, _, width, height] = element.rect;
            assert!(
                height > 25.0 && x >= panel_x && x + width <= panel_x + panel_width,
                "long CSV text should wrap inside its panel: {:?} ({})",
                element.rect,
                value.chars().take(20).collect::<String>()
            );
        }
    }

    #[test]
    fn studio_contains_long_labels_in_compact_and_docked_workspaces() {
        for (size, docked) in [((640.0, 480.0), false), ((1280.0, 800.0), true)] {
            let mut runtime = runtime("studio-long-text", size);
            press(&mut runtime, "guided-menu");
            press(&mut runtime, "guided-advanced");
            assert!(runtime.find("evidence-inspector").is_none());
            if docked {
                press(&mut runtime, crate::analysis::exploration::EVIDENCE_KEY);
                assert!(runtime.find("evidence-inspector").is_some());
                assert!(runtime.find("analysis-studio-workspace").is_some());
            }

            let exploration = runtime.state.analysis.exploration.as_ref().unwrap();
            let findings = &exploration.snapshot.as_ref().unwrap().run.findings;
            let group = findings[1]
                .chart
                .as_ref()
                .unwrap()
                .x_label
                .as_deref()
                .unwrap();
            let [panel_x, _, panel_width, _] =
                runtime.presented("analysis-studio-workspace").unwrap().0;
            let elements = runtime.elements();
            let heading = elements
                .iter()
                .find(|element| element.key.as_deref() == Some("analysis-exploration-heading"))
                .unwrap();
            assert_eq!(heading.text.as_ref(), Some(&findings[0].title));
            assert!(heading.rect[3] > 25.0);
            assert!(heading.rect[0] + heading.rect[2] <= panel_x + panel_width);

            let (button_index, button) = elements
                .iter()
                .enumerate()
                .find(|(_, element)| element.key.as_deref() == Some("analysis-studio-group-1"))
                .unwrap();
            assert_eq!(button.label, Some(format!("Group by {group}")));
            let label = elements
                .iter()
                .find(|element| element.parent == Some(button_index) && element.role == "text")
                .unwrap();
            assert!(button.rect[0] + button.rect[2] <= panel_x + panel_width);
            assert!(label.rect[0] + label.rect[2] <= button.rect[0] + button.rect[2]);
        }
    }

    #[test]
    fn data_catalog_keeps_ingest_next_to_the_filter() {
        let runtime = runtime("data-collections", (640.0, 480.0));
        assert!(runtime.find(crate::data_catalog::INGEST).is_some());
        assert!(runtime.find("data-ingest-strip").is_none());
    }

    #[test]
    fn saved_lessons_navigate_without_launching_analysis() {
        let visible_element = |view: &rune::Runtime<State>, key: &str| {
            let element = view
                .elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some(key) && !element.exiting)
                .unwrap_or_else(|| panic!("Missing {key}"));
            let [x, y, width, height] = element.rect;
            let [left, top, viewport_width, viewport_height] =
                view.presented("analysis-exploration-scroll").unwrap().0;
            assert_eq!(element.visible, element.rect, "{key} is clipped");
            assert!(
                width > 0.0
                    && height > 0.0
                    && x >= left
                    && x + width <= left + viewport_width
                    && y >= top
                    && y + height <= top + viewport_height,
                "{key} at {:?} lies outside the Studio scroll viewport [{left}, {top}, {viewport_width}, {viewport_height}]",
                element.rect
            );
            (x + width * 0.5, y + height * 0.5)
        };
        for size in [(640.0, 480.0), (1280.0, 800.0), (1364.0, 1024.0)] {
            let mut view = runtime("exploration-numeric", size);
            assert!(view.find("studio-profile-coverage").is_some());
            press(&mut view, "studio-lesson-next");
            assert!(view.find("studio-profile-histogram").is_some());
            press(&mut view, "studio-lesson-next");
            let [_, plot_top, _, _] = view.presented("studio-profile-scatter").unwrap().0;
            if size.0 < 800.0 {
                let [_, top, _, height] = view.presented("studio-lesson-navigation").unwrap().0;
                assert!(top + height <= plot_top);
                view.update(|_, tx| tx.scroll_into_view("studio-profile-scatter-notes"));
                view.frame(0.5);
                visible_element(&view, "studio-profile-scatter-notes");
            } else {
                let [_, _, _, available] = view.presented("analysis-exploration-scroll").unwrap().0;
                let [_, top, _, height] = view.presented("studio-lesson-navigation").unwrap().0;
                assert!(top + height - plot_top <= available);
            }
            for key in ["studio-lesson-back", "studio-lesson-next"] {
                visible_element(&view, key);
            }
            let (x, y) = visible_element(&view, "studio-lesson-back");
            view.pointer_down(x, y);
            view.pointer_up(x, y);
            view.frame(0.5);
            assert!(view.find("studio-profile-histogram").is_some());
            press(&mut view, "studio-profile-map");
            for key in ["studio-profile-map", "studio-lesson-back"] {
                visible_element(&view, key);
            }
            assert!(view.state.analysis.last_request.is_none());
            let mut published = findings("exploration-publish", size);
            // The result footer follows the chart and can begin below the viewport.
            for key in [
                super::exploration::EVIDENCE_KEY,
                "analysis-studio-questions",
            ] {
                published.update(|_, tx| tx.scroll_into_view(key));
                published.frame(0.5);
                visible_element(&published, key);
            }
            press(&mut published, "analysis-studio-questions");
            assert!(published.find("analysis-question-fields").is_some());
            press(&mut published, "analysis-studio-result");
            assert!(published.state.analysis.last_request.is_none());
        }
    }

    #[test]
    fn guided_fields_follow_the_saved_profile_at_all_review_sizes() {
        for size in [(640.0, 480.0), (1280.0, 800.0), (1364.0, 1024.0)] {
            let mut view = runtime("exploration-explore", size);
            let field = |runtime: &rune::Runtime<State>| {
                runtime
                    .elements()
                    .into_iter()
                    .find(|element| element.key.as_deref() == Some("studio-profile-name"))
                    .and_then(|element| element.text.clone())
                    .expect("selected profile field")
            };
            assert_eq!(field(&view), "event_time");
            press(&mut view, "studio-profile-field-1");
            assert_eq!(field(&view), "carrier");
            press(&mut view, "studio-profile-map");
            press(&mut view, "source-graph-0-node-3");
            assert_eq!(field(&view), "region");
            assert!(view.find("studio-profile-coverage").is_some());
            assert!(view.state.analysis.last_request.is_none());
            let verify = runtime("exploration-verify", size);
            assert!(verify.find("analysis-studio-verification-path").is_some());
            if size.0 >= 1280.0 {
                let product = findings("exploration-publish", size);
                assert!(product.find("analysis-studio-period-summary").is_some());
                assert!(product
                    .elements()
                    .iter()
                    .any(|e| e.text.as_deref() == Some("+18 minutes")));
            }
        }
    }

    #[test]
    fn exploration_fixture_reserves_verified_for_the_completed_scan() {
        for (scene, expected, unexpected) in [
            ("exploration-verify", "Observed", "Verified"),
            ("exploration-publish", "Verified", "Observed"),
        ] {
            let runtime = runtime(scene, (1280.0, 800.0));
            let elements = runtime.elements();
            let shows = |label: &str| {
                elements
                    .iter()
                    .any(|element| element.text.as_deref() == Some(label))
            };
            assert!(shows(expected), "{scene} should show {expected}");
            assert!(!shows(unexpected), "{scene} should not show {unexpected}");
        }
    }

    #[test]
    fn exploration_keeps_a_reviewed_stage_while_live_receipts_advance() {
        let mut runtime = runtime("exploration-verify", (1280.0, 800.0));
        assert!(runtime
            .find("analysis-exploration-receipt-Verify")
            .is_some());
        press(&mut runtime, "analysis-exploration-initialize");
        assert!(runtime
            .find("analysis-exploration-receipt-Verify")
            .is_none());
        runtime.update(|state, _| {
            let exploration = state
                .analysis
                .exploration
                .as_mut()
                .expect("open exploration");
            assert_eq!(exploration.review_phase, Some(Phase::Initialize));
            let snapshot = exploration.snapshot.as_mut().expect("saved exploration");
            snapshot.run.receipts[Stage::ALL.len() - 1].status = StageStatus::Running;
            assert_eq!(Phase::current(&snapshot.run), Phase::Publish);
        });
        runtime.frame(0.5);
        assert_eq!(
            runtime
                .state
                .analysis
                .exploration
                .as_ref()
                .unwrap()
                .review_phase,
            Some(Phase::Initialize)
        );
        press(&mut runtime, "analysis-exploration-live");
        assert!(runtime
            .find("analysis-exploration-receipt-Publish")
            .is_some());
        assert_eq!(
            runtime
                .state
                .analysis
                .exploration
                .as_ref()
                .unwrap()
                .review_phase,
            None
        );
    }

    #[test]
    fn evidence_cache_is_scoped_to_the_revision_even_when_ids_repeat() {
        let mut view = runtime("inline-evidence", (640.0, 480.0));
        assert!(view.accessibility_json().to_string().contains("Order 7"));
        view.update(|state, _| {
            let mut run = state.analysis.run.clone().unwrap();
            state.analysis.set_run(run.clone());
            assert!(state.analysis.evidence.contains_key("csv-7"));
            run.scope.revision.push_str("-replacement");
            state.analysis.set_run(run);
            assert!(state.analysis.evidence.is_empty());
            assert!(state.analysis.expanded.is_empty());
        });
        view.frame(0.5);
        assert!(!view.accessibility_json().to_string().contains("Order 7"));
    }

    #[test]
    fn evidence_disclosure_restores_raw_values_without_a_second_analysis() {
        let mut runtime = runtime("inline-evidence", (640.0, 480.0));
        assert!(runtime.find("analysis-finding-0-evidence-0-row").is_some());
        press(&mut runtime, "analysis-finding-0");
        assert!(runtime.find("analysis-finding-0-evidence-0-row").is_none());
        press(&mut runtime, "analysis-finding-0");
        assert!(runtime.find("analysis-finding-0-evidence-0-row").is_some());
        assert!(runtime.state.analysis.last_request.is_none());
    }

    #[test]
    fn open_product_inspector_hides_cached_rows_when_the_actor_revision_changes() {
        const CACHED_VALUE: &str = "Fixture value from the previous actor revision";
        const ROW_KEY: &str = "analysis-finding-0-evidence-0-row";
        let mut view = runtime("product-evidence", (640.0, 480.0));
        let mut row_id = String::new();
        view.update(|state, _| {
            let Load::Ready(datasets) = &state.analysis.datasets else {
                panic!("fixture catalog");
            };
            let actors = datasets
                .iter()
                .find(|item| item.key == DatasetKey::Actors)
                .unwrap();
            let modal = state.analysis.product_modal.as_mut().expect("open product");
            modal.mark = Some(0);
            let Load::Ready(run) = &mut modal.run else {
                panic!("saved fixture run");
            };
            run.scope = fleetworks_contracts::analysis::AnalysisScope::new(
                actors.key.clone(),
                actors.revision.clone(),
            );
            row_id = run.findings[0].evidence[0].clone();
            state.analysis.evidence.insert(
                row_id.clone(),
                Load::Ready(fleetworks_contracts::analysis::AnalysisRow::new(
                    row_id.clone(),
                    vec![Some(CACHED_VALUE.to_owned())],
                )),
            );
        });
        view.frame(0.5);
        assert!(view.find(ROW_KEY).is_some());
        assert!(view.accessibility_json().to_string().contains(CACHED_VALUE));

        view.update(|state, _| {
            let Load::Ready(datasets) = &mut state.analysis.datasets else {
                panic!("fixture catalog");
            };
            datasets
                .iter_mut()
                .find(|item| item.key == DatasetKey::Actors)
                .unwrap()
                .revision = "replacement-actor-revision".to_owned();
            let cached = state
                .analysis
                .evidence
                .remove(&row_id)
                .expect("cached source row");
            state.read_analysis_evidence(row_id.clone());
            assert!(state.analysis.last_request.is_none());
            state.analysis.evidence.insert(row_id.clone(), cached);
        });
        view.frame(0.6);
        assert!(view.find("evidence-inspector").is_some());
        assert!(view
            .find("analysis-finding-0-evidence-unavailable")
            .is_some());
        assert!(view.find(ROW_KEY).is_none());
        assert!(!view.accessibility_json().to_string().contains(CACHED_VALUE));
    }

    #[test]
    fn distributed_does_not_render_dataset_tools_even_with_a_cached_capability() {
        let mut runtime = runtime("data-collections", (1280.0, 800.0));
        assert!(runtime.find("analysis-dataset-fixture-csv").is_some());
        assert!(runtime.find(crate::data_catalog::INGEST).is_some());
        runtime.update(|state, _| {
            state.backend_kind = fleetworks_workstation::native::BackendKind::Remote
        });
        runtime.frame(0.5);
        assert!(runtime.find("analysis-ingested-datasets").is_none());
        assert!(runtime.find(crate::data_catalog::INGEST).is_none());
        assert!(runtime.find(crate::data_catalog::FILTER_INPUT).is_some());
        assert!(runtime.find("search-category-actors").is_some());
    }

    #[test]
    fn bbk_collection_opens_the_builtin_dataset_without_launching_a_game() {
        let mut runtime = runtime("data-collections", (1280.0, 800.0));
        runtime.update(|state, tx| {
            state.open_workspace_route(crate::workspace_navigation::WorkspaceRoute::Studio, tx);
        });
        runtime.frame(0.5);
        press(&mut runtime, "studio-source-bbk");
        press(&mut runtime, "studio-bbk-dataset");
        assert!(matches!(
            runtime
                .state
                .analysis
                .scope
                .as_ref()
                .map(|scope| &scope.dataset),
            Some(DatasetKey::Bbk { session_id: None })
        ));
        assert!(runtime.find("analysis-profile-title").is_some());
        assert!(runtime.find("analysis-profile-analyze").is_none());
    }

    #[test]
    fn bbk_datasets_skip_laboratory_and_block_full_runs() {
        for session_id in [None, Some("bbk-fixture".to_owned())] {
            let mut runtime = runtime("data-collections", (1024.0, 768.0));
            let key = DatasetKey::Bbk { session_id };
            runtime.update(|state, tx| {
                state.open_analysis_profile(key.clone(), tx);
                let Load::Ready(dataset) = &state.analysis.profile else {
                    panic!("expected a BBK profile");
                };
                assert_eq!(dataset.key, key);
                let mut profile = DatasetProfile::new(
                    "bbk-profile".to_owned(),
                    dataset.row_count,
                    &dataset.fields,
                );
                profile.status = RunStatus::Completed;
                state.analysis.workspace = Load::Ready(profile);
                state.open_analysis_laboratory(tx);
                assert!(!state.analysis.show_all_products);

                // A delayed action originating in an earlier dataset must
                // not open the lab or its confirmation for this BBK source.
                state.analysis.show_all_products = true;
                state.open_laboratory_lens(Lens::Spectrum, tx);
                state.open_laboratory_run_all(tx);
                assert_eq!(state.analysis.data, Some(DataPage::Profile));
                assert!(!state.analysis.confirmation);
            });
            runtime.frame(0.5);
            assert!(runtime.find("analysis-profile-title").is_some());
            assert!(runtime.find("analysis-profile-analyze").is_none());
            assert!(runtime.find("analysis-laboratory").is_none());
            runtime.update(|state, tx| {
                state.open_analysis_product(Lens::Spectrum, false, tx);
                state.analysis.confirmation = true;
            });
            runtime.frame(0.5);
            assert!(runtime.find("analysis-run-full").is_none());
            assert!(runtime.find("analysis-full-confirmation").is_none());
            runtime.update(|state, _| state.submit_analysis_run(RunMode::Full));
            assert!(runtime.state.analysis.last_request.is_none());
            assert!(!runtime.state.analysis.confirmation);

            press(&mut runtime, "analysis-run-continue");
            assert!(matches!(
                &runtime.state.analysis.last_request,
                Some(AnalysisRequest::Run { scope, mode: RunMode::Continue, .. })
                    if scope.dataset == key
            ));
        }
    }
}
