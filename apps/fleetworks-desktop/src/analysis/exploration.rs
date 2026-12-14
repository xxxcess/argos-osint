//! Live presentation state for the companion's pinned exploration job.

use std::time::Duration;

use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::AnalysisRequest;
use fleetworks_contracts::analysis::AnalysisResponse;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::analysis::ANALYSIS_EXPLORATION_FEATURE;
use fleetworks_contracts::analysis::ANALYSIS_EXPLORATION_NEXT_FEATURE;
use fleetworks_contracts::context::Permission;
use fleetworks_workstation::native::canonical_target_origin;
use fleetworks_workstation::native::AnalysisBookmark;
use rune::Tx;
use sha2::Digest;
use sha2::Sha256;

use crate::app::Load;
use crate::app::State;
use crate::connection::RequestTask;

use super::DataPage;
use super::ProductModal;
use super::ProductView;

pub(crate) const ENTRY_KEY: &str = "analysis-exploration-open";
pub(crate) const BACK_KEY: &str = "analysis-exploration-back";
pub(crate) const PRODUCT_KEY: &str = "analysis-exploration-product";
pub(crate) const SOURCE_EXAMPLES_KEY: &str = "analysis-studio-source-examples";
pub(crate) const EVIDENCE_KEY: &str = "analysis-studio-open-evidence";
pub(crate) const EVIDENCE_BACK_KEY: &str = "analysis-studio-evidence-back";

/// Studio navigation projects five views from the source and persisted receipts.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Phase {
    Ingest,
    Initialize,
    Explore,
    Verify,
    Publish,
}

impl Phase {
    pub(crate) const ALL: [Self; 5] = [
        Self::Ingest,
        Self::Initialize,
        Self::Explore,
        Self::Verify,
        Self::Publish,
    ];

    pub(crate) fn from_stage(stage: Stage) -> Option<Self> {
        match stage {
            Stage::Ingest => Some(Self::Initialize),
            Stage::Extract | Stage::Vet | Stage::Organize | Stage::Analyze => Some(Self::Explore),
            Stage::Verify => Some(Self::Verify),
            Stage::Publish => Some(Self::Publish),
            _ => None,
        }
    }

    pub(crate) fn current(run: &AnalysisRun) -> Self {
        run.receipts
            .iter()
            .filter(|receipt| receipt.status != StageStatus::Pending)
            .filter_map(|receipt| Self::from_stage(receipt.stage))
            .max()
            .unwrap_or(Self::Initialize)
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Ingest => "Dataset intake",
            Self::Initialize => "Understand the source",
            Self::Explore => "Explore meaningful patterns",
            Self::Verify => "Verify the evidence",
            Self::Publish => "Products",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Ingest => "Ingest",
            Self::Initialize => "Understand",
            Self::Explore => "Explore",
            Self::Verify => "Verify",
            Self::Publish => "Products",
        }
    }

    fn bookmark_stage(self) -> Stage {
        match self {
            Self::Ingest => Stage::Ingest,
            Self::Initialize => Stage::Extract,
            Self::Explore => Stage::Analyze,
            Self::Verify => Stage::Verify,
            Self::Publish => Stage::Publish,
        }
    }

    fn from_bookmark(stage: Stage) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|phase| phase.bookmark_stage() == stage)
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Ingest => "analysis-exploration-ingest",
            Self::Initialize => "analysis-exploration-initialize",
            Self::Explore => "analysis-exploration-explore",
            Self::Verify => "analysis-exploration-verify",
            Self::Publish => "analysis-exploration-publish",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Read,
    Start,
    Cancel,
}

/// Presentation state for one saved run. Switching runs resets all filters and selections.
#[derive(Clone, Debug, Default)]
pub(crate) struct StudioView {
    pub(crate) focus: bool,
    pub(crate) table: bool,
    pub(crate) selected_mark: Option<usize>,
    pub(crate) filter: Option<usize>,
    pub(crate) evidence_opener: Option<String>,
    pub(crate) show_menu: bool,
    pub(crate) show_findings: bool,
    pub(crate) show_filters: bool,
}

impl StudioView {
    fn reset_finding(&mut self) {
        self.selected_mark = None;
        self.filter = None;
        self.evidence_opener = None;
        self.show_filters = false;
    }

    pub(crate) fn inspect_evidence(&mut self, opener: &str, tx: &mut Tx) {
        self.evidence_opener = Some(opener.to_owned());
        tx.focus(EVIDENCE_BACK_KEY, tx.focus_visible());
        tx.scroll_to_y("analysis-exploration-scroll", 0.0);
    }

    pub(crate) fn leave_evidence(&mut self, tx: &mut Tx) {
        if let Some(opener) = self.evidence_opener.take() {
            tx.scroll_into_view(opener.as_str());
            tx.focus(opener, tx.focus_visible());
        }
    }
}

pub(crate) struct Exploration {
    pub(crate) scope: AnalysisScope,
    pub(crate) source_title: String,
    pub(crate) open: bool,
    pub(crate) snapshot: Option<Box<AnalysisExploration>>,
    pub(crate) review_phase: Option<Phase>,
    pub(crate) review_step: usize,
    pub(crate) studio: StudioView,
    pub(crate) entry_offset: (f32, f32),
    /// Remaining admissions for an explicitly started automatic exploration.
    pub(crate) automatic_remaining: u8,
    pub(crate) details: bool,
    pub(crate) evidence_path: bool,
    pub(crate) bookmark: Option<AnalysisBookmark>,
    pub(crate) bookmark_error: Option<String>,
    pub(crate) bookmark_loading: bool,
    restoring_bookmark: Option<AnalysisBookmark>,
    pub(crate) bookmark_live: Option<Box<AnalysisExploration>>,
    pub(crate) checked: bool,
    pub(crate) read_error: Option<String>,
    pub(crate) action_error: Option<String>,
    request: Option<RequestTask>,
    operation: Option<Operation>,
    start_request: Option<AnalysisRequest>,
    next_poll_at: f64,
}

impl Exploration {
    pub(crate) fn new(scope: AnalysisScope, source_title: String) -> Self {
        Self {
            scope,
            source_title,
            open: false,
            snapshot: None,
            review_phase: None,
            review_step: 0,
            studio: StudioView::default(),
            entry_offset: (0.0, 0.0),
            automatic_remaining: 0,
            details: false,
            evidence_path: false,
            bookmark: None,
            bookmark_error: None,
            bookmark_loading: false,
            restoring_bookmark: None,
            bookmark_live: None,
            checked: false,
            read_error: None,
            action_error: None,
            request: None,
            operation: None,
            start_request: None,
            next_poll_at: 0.0,
        }
    }

    pub(crate) fn reading(&self) -> bool {
        self.operation == Some(Operation::Read)
    }

    pub(crate) fn changing(&self) -> bool {
        matches!(self.operation, Some(Operation::Start | Operation::Cancel))
    }

    pub(crate) fn retrying_start(&self) -> bool {
        self.start_request.is_some()
    }

    pub(crate) fn starting(&self) -> bool {
        self.operation == Some(Operation::Start)
    }

    pub(crate) fn next_job(&self) -> Option<&str> {
        self.snapshot
            .as_ref()
            .filter(|snapshot| snapshot.can_advance())
            .map(|snapshot| snapshot.run.job_id.as_str())
    }

    fn accept(&mut self, snapshot: Box<AnalysisExploration>) -> bool {
        let scope = &snapshot.run.scope;
        if scope.dataset != self.scope.dataset || scope.revision != self.scope.revision {
            return false;
        }
        if self
            .snapshot
            .as_ref()
            .is_none_or(|prior| prior.run.job_id != snapshot.run.job_id)
        {
            self.review_phase = None;
            self.review_step = 0;
            self.studio = StudioView::default();
            self.entry_offset = (0.0, 0.0);
            self.details = false;
            self.evidence_path = false;
        } else if self
            .snapshot
            .as_ref()
            .is_some_and(|prior| prior.run.findings != snapshot.run.findings)
        {
            // A refreshed run may replace the finding list before verification. Row indices
            // from the previous snapshot cannot identify evidence in the replacement.
            self.review_step = 0;
            self.studio.reset_finding();
        }
        self.snapshot = Some(snapshot);
        true
    }
}

impl State {
    pub(crate) fn analysis_exploration_available(&self) -> bool {
        self.analysis_exploration_supported() && self.analysis.profile_completed()
    }

    fn analysis_exploration_supported(&self) -> bool {
        self.analysis_supported()
            && self.permission(Permission::ReadWorkstationActivity)
            && self
                .connection
                .capabilities
                .as_ref()
                .is_some_and(|capabilities| {
                    capabilities
                        .features
                        .iter()
                        .any(|feature| feature == ANALYSIS_EXPLORATION_FEATURE)
                })
    }

    pub(crate) fn analysis_exploration_next_supported(&self) -> bool {
        self.connection
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| {
                capabilities
                    .features
                    .iter()
                    .any(|feature| feature == ANALYSIS_EXPLORATION_NEXT_FEATURE)
            })
    }

    pub(crate) fn open_analysis_exploration(&mut self, tx: &mut Tx) {
        if !self.analysis_exploration_available() || self.analysis.data != Some(DataPage::Profile) {
            return;
        }
        let Load::Ready(dataset) = &self.analysis.profile else {
            return;
        };
        let scope = AnalysisScope::new(dataset.key.clone(), dataset.revision.clone());
        if self
            .analysis
            .exploration
            .as_ref()
            .is_none_or(|exploration| exploration.scope != scope)
        {
            self.analysis.exploration_generation =
                self.analysis.exploration_generation.wrapping_add(1);
            self.analysis.exploration = Some(Exploration::new(scope, dataset.title.clone()));
        }
        if let Some(exploration) = &mut self.analysis.exploration {
            exploration.open = true;
        }
        self.read_analysis_exploration();
        self.analysis_bookmark_effect(None);
        tx.focus(BACK_KEY, tx.focus_visible());
        tx.scroll_into_view(BACK_KEY.to_owned());
    }

    fn analysis_bookmark_scope(&self) -> Option<String> {
        let exploration = self.analysis.exploration.as_ref()?;
        let context = self.registration.context.as_ref()?;
        if !self.analysis_exploration_supported() {
            return None;
        }
        let origin = canonical_target_origin(&self.connection.origin.text).ok()?;
        let scope = serde_json::to_vec(&(
            self.backend_kind,
            origin,
            &context.deployment_id,
            &context.registration_id,
            &context.workstation_id,
            context.registration_revision,
            context.scope_revision,
            &context.access_epoch,
            &exploration.scope.dataset,
            &exploration.scope.revision,
        ))
        .ok()?;
        Some(format!("{:x}", Sha256::digest(scope)))
    }

    /// Wait for a pending admission to settle before reading any saved job.
    pub(crate) fn can_save_analysis_position(&self) -> bool {
        self.analysis
            .exploration
            .as_ref()
            .is_some_and(|exploration| {
                exploration.open
                    && exploration.snapshot.is_some()
                    && !exploration.bookmark_loading
                    && !exploration.changing()
                    && !exploration.reading()
                    && !exploration.retrying_start()
            })
            && (self.fixture
                || (self.workspaces.container.is_some()
                    && self.analysis_bookmark_scope().is_some()))
    }

    pub(crate) fn save_analysis_position(&mut self) {
        if !self.can_save_analysis_position() {
            return;
        }
        let Some(exploration) = &self.analysis.exploration else {
            return;
        };
        let Some(snapshot) = &exploration.snapshot else {
            return;
        };
        let phase = exploration
            .review_phase
            .unwrap_or_else(|| Phase::current(&snapshot.run));
        let finding_id = stage_findings(snapshot, phase)
            .get(exploration.review_step)
            .and_then(|(_, finding)| finding.id.clone());
        self.analysis_bookmark_effect(Some(AnalysisBookmark {
            job_id: snapshot.run.job_id.clone(),
            stage: phase.bookmark_stage(),
            finding_id,
        }));
    }

    fn analysis_bookmark_effect(&mut self, save: Option<AnalysisBookmark>) {
        if self.fixture {
            if let (Some(exploration), Some(bookmark)) = (&mut self.analysis.exploration, save) {
                exploration.bookmark = Some(bookmark);
            }
            return;
        }
        let (Some(key), Some(container), Some(services)) = (
            self.analysis_bookmark_scope(),
            self.workspaces.container.clone(),
            &self.services,
        ) else {
            return;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return;
        };
        let generation = self.analysis.exploration_generation;
        let origin_revision = self.origin_revision();
        if let Some(exploration) = &mut self.analysis.exploration {
            if exploration.bookmark_loading {
                return;
            }
            exploration.bookmark_loading = true;
            exploration.bookmark_error = None;
        }
        services.runtime.spawn(async move {
            let storage_key = key.clone();
            let result = tokio::task::spawn_blocking(move || {
                if let Some(bookmark) = save {
                    container.save_analysis_bookmark(&storage_key, bookmark)?;
                }
                container.analysis_bookmark(&storage_key)
            })
            .await;
            ui.update(move |state, _| {
                if state.analysis.exploration_generation != generation
                    || state.origin_revision() != origin_revision
                    || state.analysis_bookmark_scope().as_ref() != Some(&key)
                {
                    return;
                }
                let Some(exploration) = &mut state.analysis.exploration else {
                    return;
                };
                exploration.bookmark_loading = false;
                match result {
                    Ok(Ok(bookmark)) => exploration.bookmark = bookmark,
                    _ => {
                        exploration.bookmark_error =
                            Some("The saved position could not be accessed.".to_owned())
                    }
                }
            });
        });
    }

    pub(crate) fn restore_analysis_position(&mut self, tx: &mut Tx) {
        if !self.can_save_analysis_position() {
            return;
        }
        let Some(exploration) = &mut self.analysis.exploration else {
            return;
        };
        let Some(bookmark) = exploration.bookmark.clone() else {
            return;
        };
        exploration.automatic_remaining = 0;
        if self.fixture
            && exploration
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.run.job_id == bookmark.job_id)
        {
            exploration.apply_bookmark(&bookmark);
            tx.scroll_to_y("analysis-exploration-scroll", 0.0);
            return;
        }
        let job_id = bookmark.job_id.clone();
        exploration.restoring_bookmark = Some(bookmark);
        self.send_analysis_exploration(AnalysisRequest::ExplorationJob { job_id }, Operation::Read);
        tx.scroll_to_y("analysis-exploration-scroll", 0.0);
    }

    pub(crate) fn return_to_analysis_live(&mut self, tx: &mut Tx) {
        let Some(exploration) = &mut self.analysis.exploration else {
            return;
        };
        let refresh = if let Some(live) = exploration.bookmark_live.take() {
            exploration.snapshot = Some(live);
            true
        } else {
            false
        };
        exploration.review_phase = None;
        exploration.review_step = 0;
        exploration.studio.reset_finding();
        exploration.entry_offset = (0.0, 0.0);
        if let Some(snapshot) = &exploration.snapshot {
            let key = Phase::current(&snapshot.run).key();
            tx.focus(key, tx.focus_visible());
            tx.scroll_into_view(key.to_owned());
        }
        if refresh {
            self.read_analysis_exploration();
        }
    }

    pub(crate) fn select_studio_finding(&mut self, phase: Phase, step: usize, tx: &mut Tx) {
        let Some(exploration) = &mut self.analysis.exploration else {
            return;
        };
        let Some(snapshot) = &exploration.snapshot else {
            return;
        };
        let previous = exploration.review_step;
        if !exploration.open || step >= stage_findings(snapshot, phase).len() {
            return;
        }
        let previous_phase = exploration
            .review_phase
            .unwrap_or_else(|| Phase::current(&snapshot.run));
        exploration.review_phase = Some(phase);
        exploration.review_step = step;
        exploration.studio.reset_finding();
        exploration.studio.show_findings = false;
        exploration.entry_offset = (0.0, if step >= previous { 14.0 } else { -14.0 });
        if (previous != step || previous_phase != phase) && self.studio_assistant_open() {
            self.close_inbox(tx);
        }
    }

    pub(crate) fn select_studio_mark(
        &mut self,
        finding: usize,
        mark: usize,
        evidence_opener: Option<&str>,
        tx: &mut Tx,
    ) {
        let Some(exploration) = &mut self.analysis.exploration else {
            return;
        };
        let Some(snapshot) = &exploration.snapshot else {
            return;
        };
        let phase = exploration
            .review_phase
            .unwrap_or_else(|| Phase::current(&snapshot.run));
        let findings = stage_findings(snapshot, phase);
        let Some((current, selected)) = findings.get(exploration.review_step) else {
            return;
        };
        if !exploration.open || *current != finding {
            return;
        }
        let valid_mark = selected
            .chart
            .as_ref()
            .is_some_and(|chart| mark < chart.marks.len())
            || matches!(&selected.data, Some(FindingData::Graph { edges, .. }) if mark < edges.len())
            || matches!(&selected.data, Some(FindingData::Table { rows, .. }) if mark < rows.len());
        if !valid_mark {
            return;
        }
        exploration.studio.selected_mark = Some(mark);
        if let Some(opener) = evidence_opener {
            exploration.studio.inspect_evidence(opener, tx);
        }
    }

    pub(crate) fn open_studio_source_examples(
        &mut self,
        finding: usize,
        mark: Option<usize>,
        tx: &mut Tx,
    ) {
        self.show_exploration_product(SOURCE_EXAMPLES_KEY, tx);
        if self.analysis.product_modal.is_some() {
            if let Some(mark) = mark {
                self.select_analysis_product_mark(finding, mark, tx);
            } else {
                self.select_analysis_product_evidence(finding, tx);
            }
        }
    }

    pub(crate) fn select_analysis_stage(&mut self, phase: Phase, tx: &mut Tx) {
        let Some(exploration) = &mut self.analysis.exploration else {
            return;
        };
        let Some(snapshot) = &exploration.snapshot else {
            return;
        };
        let live = Phase::current(&snapshot.run);
        if !exploration.open || phase > live {
            return;
        }
        let previous = exploration.review_phase.unwrap_or(live);
        exploration.review_phase = Some(phase);
        if previous != phase {
            exploration.review_step = 0;
            exploration.studio.reset_finding();
            let direction = if phase > previous { 1.0 } else { -1.0 };
            exploration.entry_offset = (18.0 * direction, 0.0);
            if self.studio_assistant_open() {
                self.close_inbox(tx);
            }
        }
        tx.focus(phase.key(), tx.focus_visible());
        tx.scroll_to_y("analysis-exploration-scroll", 0.0);
    }

    pub(crate) fn hide_analysis_exploration(&mut self) {
        if let Some(exploration) = &mut self.analysis.exploration {
            exploration.open = false;
            exploration.automatic_remaining = 0;
        }
    }

    pub(crate) fn close_analysis_exploration(&mut self, tx: &mut Tx) {
        self.hide_analysis_exploration();
        if self.studio_assistant_open() {
            self.close_inbox(tx);
        }
        tx.focus(ENTRY_KEY, tx.focus_visible());
        tx.scroll_into_view(ENTRY_KEY.to_owned());
    }

    pub(crate) fn read_analysis_exploration(&mut self) {
        let Some(exploration) = &self.analysis.exploration else {
            return;
        };
        let request = if let Some(
            AnalysisRequest::ExplorationStart {
                request_id,
                registration_id,
                ..
            }
            | AnalysisRequest::ExplorationNext {
                request_id,
                registration_id,
                ..
            },
        ) = &exploration.start_request
        {
            AnalysisRequest::ExplorationStatus {
                request_id: request_id.clone(),
                registration_id: registration_id.clone(),
            }
        } else if let Some(snapshot) = &exploration.snapshot {
            AnalysisRequest::ExplorationJob {
                job_id: snapshot.run.job_id.clone(),
            }
        } else {
            AnalysisRequest::LatestExploration {
                scope: exploration.scope.clone(),
            }
        };
        self.send_analysis_exploration(request, Operation::Read);
    }

    pub(crate) fn start_automatic_analysis_exploration(&mut self, tx: &mut Tx) {
        if !self.analysis_exploration_next_supported() {
            return;
        }
        if let Some(exploration) = &mut self.analysis.exploration {
            exploration.automatic_remaining = 3;
        }
        self.start_analysis_exploration(tx);
    }

    pub(crate) fn stop_automatic_analysis_exploration(&mut self) {
        if let Some(exploration) = &mut self.analysis.exploration {
            exploration.automatic_remaining = 0;
        }
    }

    pub(crate) fn start_analysis_exploration(&mut self, tx: &mut Tx) {
        if !self.analysis_exploration_available() || !self.analysis_can_run() {
            return;
        }
        let can_advance = self.analysis_exploration_next_supported();
        let (Some(exploration), Some(registration)) = (
            self.analysis.exploration.as_mut(),
            self.registration.context.as_ref(),
        ) else {
            return;
        };
        if !exploration.open
            || !exploration.checked
            || exploration.operation.is_some()
            || exploration
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| super::active(&snapshot.run))
        {
            return;
        }
        let request = if let Some(request) = &exploration.start_request {
            request.clone()
        } else {
            let request_id = match crate::platform::request_id() {
                Ok(id) => id,
                Err(error) => {
                    exploration.action_error = Some(error.to_string());
                    return;
                }
            };
            let registration_id = registration.registration_id.clone();
            if let Some(previous_job_id) = exploration.next_job().filter(|_| can_advance) {
                AnalysisRequest::ExplorationNext {
                    previous_job_id: previous_job_id.to_owned(),
                    request_id,
                    registration_id,
                }
            } else {
                AnalysisRequest::ExplorationStart {
                    scope: exploration.scope.clone(),
                    request_id,
                    registration_id,
                }
            }
        };
        if matches!(request, AnalysisRequest::ExplorationNext { .. }) {
            tx.focus("analysis-exploration-initialize", tx.focus_visible());
            tx.scroll_into_view("analysis-exploration-initialize".to_owned());
        }
        if exploration.start_request.is_none() {
            exploration.automatic_remaining = exploration.automatic_remaining.saturating_sub(1);
        }
        // A lost submission reply must not create a second exploration job.
        exploration.start_request = Some(request.clone());
        self.send_analysis_exploration(request, Operation::Start);
    }

    pub(crate) fn cancel_analysis_exploration(&mut self) {
        self.stop_automatic_analysis_exploration();
        let Some(snapshot) = self
            .analysis
            .exploration
            .as_ref()
            .and_then(|exploration| exploration.snapshot.as_ref())
            .filter(|snapshot| self.analysis_can_cancel(snapshot.run.status))
        else {
            return;
        };
        let request_id = match crate::platform::request_id() {
            Ok(id) => id,
            Err(error) => {
                if let Some(exploration) = &mut self.analysis.exploration {
                    exploration.action_error = Some(error.to_string());
                }
                return;
            }
        };
        self.send_analysis_exploration(
            AnalysisRequest::Cancel {
                job_id: snapshot.run.job_id.clone(),
                request_id,
            },
            Operation::Cancel,
        );
    }

    fn send_analysis_exploration(&mut self, request: AnalysisRequest, operation: Operation) {
        if !self.analysis_exploration_supported() {
            return;
        }
        let Some(exploration) = &mut self.analysis.exploration else {
            return;
        };
        if exploration.operation.is_some() {
            return;
        }
        exploration.operation = Some(operation);
        if operation != Operation::Read {
            exploration.action_error = None;
        }
        let generation = self.analysis.exploration_generation;
        let task = self.analysis_request(request, move |state, result| {
            if state.analysis.exploration_generation != generation {
                return;
            }
            if let Some(exploration) = &mut state.analysis.exploration {
                let refresh = operation == Operation::Cancel && result.is_ok();
                exploration.complete(operation, result);
                if refresh {
                    state.read_analysis_exploration();
                }
            }
        });
        if let Some(exploration) = &mut self.analysis.exploration {
            exploration.request = task;
            if exploration.request.is_none() {
                exploration.operation = None;
                if !self.fixture {
                    exploration
                        .complete(operation, Err("The companion is unavailable.".to_owned()));
                }
            }
        }
    }

    pub(super) fn poll_analysis_exploration(&mut self, now: f64, tx: &mut Tx) -> bool {
        if !self.analysis_exploration_supported() {
            return false;
        }
        let can_continue = self.analysis_exploration_next_supported() && self.analysis_can_run();
        if let Some(exploration) = &mut self.analysis.exploration {
            if exploration.automatic_remaining > 0
                && exploration.open
                && exploration.operation.is_none()
                && exploration.start_request.is_none()
                && exploration
                    .snapshot
                    .as_ref()
                    .is_some_and(|snapshot| !super::active(&snapshot.run))
            {
                if exploration.review_phase.is_some() {
                    return false;
                }
                if can_continue
                    && exploration.read_error.is_none()
                    && exploration.action_error.is_none()
                    && exploration.next_job().is_some()
                {
                    self.start_analysis_exploration(tx);
                    return true;
                }
                exploration.automatic_remaining = 0;
            }
        }
        let Some(exploration) = self.analysis.exploration.as_mut().filter(|exploration| {
            exploration.open
                && exploration
                    .snapshot
                    .as_ref()
                    .is_some_and(|snapshot| super::active(&snapshot.run))
        }) else {
            return false;
        };
        tx.wake_after(Duration::from_secs_f64(super::POLL_SECONDS));
        if exploration.operation.is_some() || now < exploration.next_poll_at {
            return false;
        }
        exploration.next_poll_at = now + super::POLL_SECONDS;
        self.read_analysis_exploration();
        true
    }

    pub(crate) fn open_analysis_exploration_product(&mut self, tx: &mut Tx) {
        self.show_exploration_product(PRODUCT_KEY, tx);
    }

    fn show_exploration_product(&mut self, opener: &str, tx: &mut Tx) {
        let Some(snapshot) = self
            .analysis
            .exploration
            .as_ref()
            .filter(|exploration| exploration.open)
            .and_then(|exploration| exploration.snapshot.as_ref())
        else {
            return;
        };
        let Some(publication) = &snapshot.publication else {
            return;
        };
        if !self.analysis_exploration_supported()
            || !super::published(&snapshot.run)
            || publication.job_id != snapshot.run.job_id
            || publication.lens != snapshot.run.lens
        {
            return;
        }
        let modal = ProductModal {
            title: publication.lens.label().to_owned(),
            run: Load::Ready(snapshot.run.clone()),
            view: ProductView::Overview,
            finding: None,
            mark: None,
            table: false,
            from_inbox: false,
            ask_on_load: false,
            require_publication: true,
            job_id: publication.job_id.clone(),
            scope: Some(snapshot.run.scope.clone()),
            exact_scope: true,
            lens: Some(publication.lens),
            opener: opener.to_owned(),
        };
        self.show_analysis_output(modal, tx);
    }

    pub(crate) fn open_analysis_exploration_job(&mut self, tx: &mut Tx) {
        if let Some(job_id) = self
            .analysis
            .exploration
            .as_ref()
            .and_then(|exploration| exploration.snapshot.as_ref())
            .map(|snapshot| snapshot.run.job_id.clone())
        {
            self.navigate_destination(crate::app::Page::Jobs, tx);
            self.open_job(&job_id);
        }
    }

    pub(crate) fn can_return_to_analysis_runbook(&self, job_id: &str) -> bool {
        let Load::Ready(dataset) = &self.analysis.profile else {
            return false;
        };
        self.page == crate::app::Page::Jobs
            && self.analysis_exploration_available()
            && matches!(&self.backend.detail, Load::Ready(detail)
                if detail.job.id == job_id
                    && detail.private_details_available
                    && detail.job.private_details_available
                    && !detail.job.status_only)
            && self
                .analysis
                .exploration
                .as_ref()
                .is_some_and(|exploration| {
                    exploration.scope.dataset == dataset.key
                        && exploration.scope.revision == dataset.revision
                        && exploration
                            .snapshot
                            .as_ref()
                            .is_some_and(|snapshot| snapshot.run.job_id == job_id)
                })
    }

    pub(crate) fn return_to_analysis_runbook(&mut self, job_id: &str, tx: &mut Tx) {
        if !self.can_return_to_analysis_runbook(job_id) {
            return;
        }
        self.navigate_destination(crate::app::Page::Brain, tx);
        self.analysis.data = Some(DataPage::Profile);
        self.open_analysis_exploration(tx);
    }
}

impl Exploration {
    fn apply_bookmark(&mut self, bookmark: &AnalysisBookmark) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let Some(phase) = Phase::from_bookmark(bookmark.stage) else {
            return;
        };
        if snapshot.run.job_id != bookmark.job_id || phase > Phase::current(&snapshot.run) {
            return;
        }
        self.review_phase = Some(phase);
        self.studio.reset_finding();
        let step = bookmark.finding_id.as_ref().and_then(|id| {
            stage_findings(snapshot, phase)
                .iter()
                .position(|(_, finding)| finding.id.as_ref() == Some(id))
        });
        self.review_step = step.unwrap_or(0);
        self.bookmark_error = if bookmark.finding_id.is_some() && step.is_none() {
            Some("The saved finding is unavailable. Opened the saved stage.".to_owned())
        } else {
            None
        };
        self.entry_offset = (0.0, 0.0);
    }

    fn complete(&mut self, operation: Operation, result: Result<AnalysisResponse, String>) {
        self.request = None;
        self.operation = None;
        let bookmark = self.restoring_bookmark.take();
        let error = match (operation, result) {
            (
                Operation::Start | Operation::Read,
                Ok(AnalysisResponse::Exploration(Some(snapshot))),
            ) => {
                let live = bookmark.as_ref().and_then(|bookmark| {
                    self.snapshot
                        .as_ref()
                        .filter(|prior| prior.run.job_id != bookmark.job_id)
                        .cloned()
                });
                if bookmark
                    .as_ref()
                    .is_none_or(|bookmark| bookmark.job_id == snapshot.run.job_id)
                    && self.accept(snapshot)
                {
                    if let Some(bookmark) = &bookmark {
                        if self.bookmark_live.is_none() {
                            self.bookmark_live = live;
                        }
                        self.apply_bookmark(bookmark);
                    }
                    self.checked = true;
                    if self.start_request.is_some() {
                        self.action_error = None;
                    }
                    self.start_request = None;
                    self.read_error = None;
                    return;
                }
                if bookmark.is_some() {
                    "The bookmarked run does not match this dataset revision.".to_owned()
                } else {
                    "The companion returned a different dataset revision.".to_owned()
                }
            }
            (Operation::Read, Ok(AnalysisResponse::Exploration(None)))
                if self.snapshot.is_none() =>
            {
                self.checked = true;
                self.read_error = None;
                return;
            }
            (Operation::Cancel, Ok(AnalysisResponse::Run(run))) => {
                if let Some(snapshot) = self.snapshot.as_mut().filter(|snapshot| {
                    run.job_id == snapshot.run.job_id && run.scope == snapshot.run.scope
                }) {
                    snapshot.run = run;
                    if snapshot.run.status == RunStatus::Cancelled {
                        snapshot.publication = None;
                    }
                    return;
                }
                "The companion returned a different exploration job.".to_owned()
            }
            (_, Err(error)) => error,
            _ => "The exploration job is unavailable.".to_owned(),
        };
        if operation == Operation::Read {
            self.read_error = Some(error);
        } else {
            self.action_error = Some(error);
        }
    }
}

pub(crate) fn stage_findings(
    snapshot: &AnalysisExploration,
    phase: Phase,
) -> Vec<(usize, &Finding)> {
    let run = &snapshot.run;
    if phase < Phase::Explore
        || (phase == Phase::Publish && (snapshot.publication.is_none() || !super::published(run)))
    {
        return Vec::new();
    }
    let mut findings: Vec<_> = run
        .findings
        .iter()
        .enumerate()
        .filter(|(_, finding)| {
            let for_lens = finding.lens.is_none_or(|lens| lens == run.lens);
            let computation = finding.stage < Stage::Verify;
            let supported = !matches!(
                finding.verification,
                Verification::Unsupported | Verification::Rejected
            );
            for_lens
                && match phase {
                    Phase::Explore => computation,
                    Phase::Verify => finding.stage <= Stage::Verify,
                    Phase::Publish => computation && supported,
                    _ => false,
                }
        })
        .collect();
    findings.sort_by_key(|(_, finding)| {
        let preferred_stage = finding.stage == super::lens_stage(run.lens);
        let visual = finding.chart.is_some() || finding.data.is_some();
        (!preferred_stage, !visual)
    });
    findings
}
