//! Live presentation state for the companion's pinned exploration job.

mod guided_history;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::AnalysisRequest;
use fleetworks_contracts::analysis::AnalysisResponse;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::ExplorationRoadmapRequest;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::analysis::ANALYSIS_EXPLORATION_FEATURE;
use fleetworks_contracts::analysis::ANALYSIS_EXPLORATION_LENS_CHOICE_FEATURE;
use fleetworks_contracts::analysis::ANALYSIS_EXPLORATION_NEXT_FEATURE;
use fleetworks_contracts::analysis::ANALYSIS_EXPLORATION_ROADMAP_FEATURE;
use fleetworks_contracts::context::Permission;
use fleetworks_workstation::native::canonical_target_origin;
use fleetworks_workstation::native::AnalysisBookmark;
use fleetworks_workstation::native::AnalysisPresentation;
use rune::Tx;
use sha2::Digest;
use sha2::Sha256;

use crate::app::Load;
use crate::app::State;
use crate::connection::RequestTask;
use crate::evidence_inspector;

use super::DataPage;
use super::ProductModal;
use super::ProductView;

pub(crate) const ENTRY_KEY: &str = "analysis-exploration-open";
pub(crate) const BACK_KEY: &str = "analysis-exploration-back";
pub(crate) const PRODUCT_KEY: &str = "analysis-exploration-product";
pub(crate) const SOURCE_EXAMPLES_KEY: &str = "analysis-studio-source-examples";
pub(crate) const EVIDENCE_KEY: &str = "analysis-studio-open-evidence";
pub(crate) const EVIDENCE_BACK_KEY: &str = evidence_inspector::RETURN_KEY;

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

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum StudioLesson {
    #[default]
    Result,
    Questions,
    NextLens,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ExplorationPanel {
    Roadmap,
    Relationships,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RelationshipSelection {
    Field(usize),
    Edge(usize),
}

/// Product selection is independent from the analytical lens and active mark.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProductFamily {
    Atlas,
    Pulse,
    Frontier,
    Synthesis,
}

/// Presentation state for one saved run. Switching runs resets all filters and selections.
#[derive(Clone, Default)]
pub(crate) struct StudioView {
    pub(crate) discovery: super::PatternView,
    pub(crate) product_overview: bool,
    pub(crate) product_chapter: usize,
    pub(crate) product_cursor: usize,
    pub(crate) product_expanded: bool,
    pub(crate) product_family: Option<ProductFamily>,
    pub(crate) frontier_choice: Option<Lens>,
    pub(crate) frontier_shadow: bool,
    pub(crate) reviewing_frontier: bool,
    pub(crate) full_controls: bool,
    pub(crate) guide: crate::guided::review::Selection,
    pub(crate) profile_field: usize,
    pub(crate) profile_slide: Option<usize>,
    pub(crate) profile_bin: Option<usize>,
    pub(crate) intelligence_panel: Option<ExplorationPanel>,
    pub(crate) relationship_selection: Option<RelationshipSelection>,
    pub(crate) relationship_opener: Option<String>,
    pub(crate) return_to_roadmap: bool,
    pub(crate) lesson: StudioLesson,
    pub(crate) focus: bool,
    pub(crate) table: bool,
    pub(crate) compare_counts: bool,
    pub(crate) combine_fields: bool,
    pub(crate) selected_mark: Option<usize>,
    pub(crate) graph_node: Option<String>,
    pub(crate) graph_origin: Option<String>,
    pub(crate) graph_kind: Option<GraphEdgeKind>,
    pub(crate) graph_extended: bool,
    pub(crate) filter: Option<usize>,
    pub(crate) evidence_opener: Option<String>,
    pub(crate) findings_query: rune::TextEdit,
    pub(crate) show_menu: bool,
    pub(crate) show_findings: bool,
    pub(crate) show_filters: bool,
}

impl StudioView {
    fn reset_finding(&mut self) {
        self.product_cursor = 0;
        self.product_chapter = 0;
        self.guide = Default::default();
        self.lesson = StudioLesson::Result;
        self.reviewing_frontier = false;
        self.profile_slide = None;
        self.profile_bin = None;
        self.intelligence_panel = None;
        self.relationship_selection = None;
        self.relationship_opener = None;
        self.return_to_roadmap = false;
        self.compare_counts = false;
        self.combine_fields = false;
        self.selected_mark = None;
        self.graph_node = None;
        self.graph_origin = None;
        self.graph_kind = None;
        self.graph_extended = false;
        self.filter = None;
        self.evidence_opener = None;
        self.show_filters = false;
    }

    pub(crate) fn inspect_evidence(&mut self, opener: &str, tx: &mut Tx) {
        self.evidence_opener = Some(opener.to_owned());
        tx.scroll_into_view(EVIDENCE_BACK_KEY);
        tx.focus(EVIDENCE_BACK_KEY, tx.focus_visible());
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
    pub(crate) scroll_y: Rc<Cell<f32>>,
    restore_scroll_y: Option<f32>,
    bookmark_presentation: AnalysisPresentation,
    pub(crate) bookmark_error: Option<String>,
    pub(crate) bookmark_loading: bool,
    restoring_bookmark: Option<AnalysisBookmark>,
    pub(crate) bookmark_live: Option<Box<AnalysisExploration>>,
    pub(crate) show_guided_history: bool,
    guided: guided_history::GuidedHistory,
    pub(crate) checked: bool,
    pub(crate) read_error: Option<String>,
    pub(crate) action_error: Option<String>,
    request: Option<RequestTask>,
    operation: Option<Operation>,
    start_request: Option<AnalysisRequest>,
    pending_manual_start: bool,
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
            scroll_y: Rc::default(),
            restore_scroll_y: None,
            bookmark_presentation: AnalysisPresentation::default(),
            bookmark_error: None,
            bookmark_loading: false,
            restoring_bookmark: None,
            bookmark_live: None,
            show_guided_history: false,
            guided: guided_history::GuidedHistory::default(),
            checked: false,
            read_error: None,
            action_error: None,
            request: None,
            operation: None,
            start_request: None,
            pending_manual_start: false,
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
            .filter(|snapshot| !self.viewing_guided_history() && snapshot.can_advance())
            .map(|snapshot| snapshot.run.job_id.as_str())
    }

    fn accept(&mut self, snapshot: Box<AnalysisExploration>, update_history: bool) -> bool {
        let scope = &snapshot.run.scope;
        if scope.dataset != self.scope.dataset || scope.revision != self.scope.revision {
            return false;
        }
        let changed_run = self
            .snapshot
            .as_ref()
            .is_none_or(|prior| prior.run.job_id != snapshot.run.job_id);
        if changed_run && update_history {
            self.remember_guided_predecessor(&snapshot);
        }
        if self.viewing_guided_history() {
            // Update the active job without overwriting the earlier result's view.
            self.snapshot = Some(snapshot);
            return true;
        }
        if self.snapshot.as_ref().is_some_and(|prior| {
            prior.run.scope != snapshot.run.scope || prior.run.findings != snapshot.run.findings
        }) {
            self.studio.discovery = Default::default();
        }
        if changed_run {
            self.review_phase = self.pending_manual_start.then_some(Phase::Ingest);
            self.review_step = 0;
            self.studio = StudioView::default();
            self.entry_offset = (0.0, 0.0);
            self.details = false;
            self.evidence_path = false;
            if self.pending_manual_start {
                self.restore_scroll_y = Some(0.0);
            }
        } else if let Some(prior) = self
            .snapshot
            .as_ref()
            .filter(|prior| prior.run.findings != snapshot.run.findings)
        {
            let prior_phase = self
                .review_phase
                .unwrap_or_else(|| Phase::current(&prior.run));
            let current_phase = self
                .review_phase
                .unwrap_or_else(|| Phase::current(&snapshot.run));
            let before = stage_findings(prior, prior_phase);
            let next = stage_findings(&snapshot, current_phase);
            let selected = before.get(self.review_step).and_then(|(_, finding)| {
                let id = finding.id.as_deref()?;
                prior.run.finding(id)?;
                snapshot.run.finding(id)?;
                let position = next
                    .iter()
                    .position(|(_, candidate)| candidate.id.as_deref() == Some(id))?;
                Some((position, *finding, next[position].1))
            });
            if let Some((position, before, after)) = selected {
                self.review_step = position;
                if before.chart != after.chart {
                    self.studio.compare_counts = false;
                }
                let old_mark = self.studio.selected_mark;
                self.studio.selected_mark = old_mark
                    .and_then(|index| resolve_fingerprint(after, &fingerprint(before, index)?));
                if old_mark.is_some() && self.studio.selected_mark.is_none() {
                    self.action_error =
                        Some("The selected datum is unavailable in the updated result.".to_owned());
                }
                self.studio.filter = self
                    .studio
                    .filter
                    .and_then(|index| resolve_fingerprint(after, &fingerprint(before, index)?));
                if !matches!(&after.data, Some(FindingData::Graph { nodes, .. })
                    if self.studio.graph_node.as_ref().is_some_and(|id| nodes.iter().any(|node| &node.id == id)))
                {
                    self.studio.graph_node = None;
                }
            } else {
                self.review_step = 0;
                self.studio.reset_finding();
            }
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

    pub(crate) fn analysis_exploration_roadmap_supported(&self) -> bool {
        self.analysis_exploration_supported()
            && self
                .connection
                .capabilities
                .as_ref()
                .is_some_and(|capabilities| {
                    capabilities
                        .features
                        .iter()
                        .any(|feature| feature == ANALYSIS_EXPLORATION_ROADMAP_FEATURE)
                })
    }

    fn exploration_job_request(&self, job_id: String) -> AnalysisRequest {
        if self.analysis_exploration_roadmap_supported() {
            AnalysisRequest::ExplorationRoadmap(ExplorationRoadmapRequest::Job { job_id })
        } else {
            AnalysisRequest::ExplorationJob { job_id }
        }
    }

    pub(crate) fn analysis_exploration_lens_choice_supported(&self) -> bool {
        self.analysis_exploration_next_supported()
            && self
                .connection
                .capabilities
                .as_ref()
                .is_some_and(|capabilities| {
                    capabilities
                        .features
                        .iter()
                        .any(|feature| feature == ANALYSIS_EXPLORATION_LENS_CHOICE_FEATURE)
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
        use crate::workspace_navigation::WorkspaceRoute;
        let from = self.workspace_route();
        self.workspace_destination = Some(WorkspaceRoute::Studio);
        if from != WorkspaceRoute::Studio {
            self.set_workspace_return(from, ENTRY_KEY.to_owned());
        }
        if let Some(exploration) = &mut self.analysis.exploration {
            exploration.open = true;
        }
        self.read_analysis_exploration();
        self.analysis_bookmark_effect(None);
        tx.focus(BACK_KEY, tx.focus_visible());
        tx.scroll_into_view(BACK_KEY.to_owned());
    }

    pub(crate) fn fixture_accept_guided_snapshot(
        &mut self,
        snapshot: Box<AnalysisExploration>,
    ) -> bool {
        self.fixture
            && self
                .analysis
                .exploration
                .as_mut()
                .is_some_and(|exploration| exploration.accept(snapshot, true))
    }

    // Reuse the bookmark fence for origin, registration, access epoch and dataset revision.
    // A guided history step can display a different job on that same revision.
    pub(crate) fn studio_discovery(&self) -> Option<(&AnalysisExploration, String)> {
        let exploration = self.analysis.exploration.as_ref()?;
        let snapshot = exploration.displayed_snapshot()?;
        let scope = &snapshot.run.scope;
        if !exploration.open
            || !published_snapshot(snapshot)
            || scope.dataset != exploration.scope.dataset
            || scope.revision != exploration.scope.revision
            || self.analysis_scope_revision_changed(scope)
        {
            return None;
        }
        let owner = self.analysis_bookmark_scope()?;
        let key = serde_json::to_vec(&(owner, &snapshot.run.job_id, scope)).ok()?;
        Some((snapshot, format!("{:x}", Sha256::digest(key))))
    }

    fn analysis_bookmark_scope(&self) -> Option<String> {
        let exploration = self.analysis.exploration.as_ref()?;
        if !self.analysis_exploration_supported() {
            return None;
        }
        self.analysis_source_pin(&exploration.scope)
    }

    pub(crate) fn analysis_source_pin(&self, dataset: &AnalysisScope) -> Option<String> {
        let context = self.registration.context.as_ref()?;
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
            &dataset.dataset,
            &dataset.revision,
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
                    && !exploration.viewing_guided_history()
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
        let candidates = stage_findings(snapshot, phase);
        let finding = candidates
            .get(exploration.review_step)
            .map(|(_, finding)| *finding);
        let finding_id = finding
            .and_then(|finding| finding.id.as_ref())
            .filter(|id| snapshot.run.finding(id).is_some())
            .cloned();
        let selection_fingerprint = exploration
            .studio
            .selected_mark
            .and_then(|index| fingerprint(finding?, index));
        let node_fingerprint = exploration
            .studio
            .graph_node
            .as_deref()
            .map(graph_node_fingerprint);
        self.analysis_bookmark_effect(Some((
            AnalysisBookmark {
                job_id: snapshot.run.job_id.clone(),
                stage: phase.bookmark_stage(),
                finding_id,
            },
            AnalysisPresentation {
                table: exploration.studio.table,
                focused: exploration.studio.focus,
                inspect_evidence: exploration.studio.evidence_opener.is_some(),
                assistant_was_open: false,
                selection_fingerprint,
                graph_node_fingerprint: node_fingerprint,
                scroll_y: exploration.scroll_y.get() as u32,
            },
        )));
    }

    fn analysis_bookmark_effect(&mut self, save: Option<(AnalysisBookmark, AnalysisPresentation)>) {
        if self.fixture {
            if let (Some(exploration), Some((bookmark, presentation))) =
                (&mut self.analysis.exploration, save)
            {
                exploration.bookmark = Some(bookmark);
                exploration.bookmark_presentation = presentation;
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
                if let Some((bookmark, presentation)) = save {
                    container.save_analysis_position(&storage_key, bookmark, presentation)?;
                }
                container.analysis_position(&storage_key)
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
                    Ok(Ok(Some((bookmark, presentation)))) => {
                        exploration.bookmark = Some(bookmark);
                        exploration.bookmark_presentation = presentation;
                    }
                    Ok(Ok(None)) => exploration.bookmark = None,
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
            tx.scroll_to_y(
                "analysis-exploration-scroll",
                exploration.restore_scroll_y.take().unwrap_or(0.0),
            );
            return;
        }
        let job_id = bookmark.job_id.clone();
        exploration.restoring_bookmark = Some(bookmark);
        self.send_analysis_exploration(self.exploration_job_request(job_id), Operation::Read);
        tx.scroll_to_y("analysis-exploration-scroll", 0.0);
    }

    pub(crate) fn return_to_analysis_live(&mut self, tx: &mut Tx) {
        let Some(exploration) = &mut self.analysis.exploration else {
            return;
        };
        if exploration.return_from_guided_history(tx) {
            self.refresh_active_studio_review();
            return;
        }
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

    pub(crate) fn studio_inspector_available(&self) -> bool {
        if self.analysis_pinned_product_visible() {
            return self.analysis.product_modal.as_ref().is_some_and(
                |modal| matches!(&modal.run, Load::Ready(run) if !run.findings.is_empty()),
            );
        }
        !self.studio_observation_open() && self.active_studio_finding().is_some()
    }

    pub(crate) fn studio_inspector_open(&self) -> bool {
        if self.analysis_pinned_product_visible() {
            return self
                .analysis
                .product_modal
                .as_ref()
                .is_some_and(|modal| modal.view != ProductView::Overview);
        }
        self.studio_inspector_available()
            && self
                .analysis
                .exploration
                .as_ref()
                .is_some_and(|exploration| exploration.studio.evidence_opener.is_some())
    }

    pub(crate) fn restore_studio_scroll(&self, tx: &mut Tx) {
        if let Some(exploration) = &self.analysis.exploration {
            tx.scroll_to_y("analysis-exploration-scroll", exploration.scroll_y.get());
        }
    }

    pub(crate) fn studio_inspector_toggle(&mut self, tx: &mut Tx) {
        if self.analysis_pinned_product_visible() && self.studio_inspector_available() {
            let next = if self.studio_inspector_open() {
                ProductView::Overview
            } else {
                ProductView::Evidence
            };
            self.select_analysis_product_view(next, tx);
            return;
        }
        if self.studio_inspector_open() {
            self.close_studio_inspector(tx);
        } else if self.studio_inspector_available() {
            if let Some(exploration) = &mut self.analysis.exploration {
                exploration.studio.inspect_evidence("toolbar-inspector", tx);
            }
        }
    }

    pub(crate) fn close_studio_inspector(&mut self, tx: &mut Tx) {
        // Inline evidence shares the page scroll. Reveal the original control on return.
        if let Some(exploration) = &mut self.analysis.exploration {
            exploration.studio.leave_evidence(tx);
        }
    }

    pub(crate) fn open_studio_assistant(&mut self, tx: &mut Tx) {
        let Some((run, finding)) = self.active_studio_finding() else {
            return;
        };
        let Some(id) = finding.id.as_deref().filter(|id| run.finding(id).is_some()) else {
            return;
        };
        let Some(source) = self.analysis_finding_assistant_source(run, finding) else {
            return;
        };
        let title = self
            .analysis_source_title(run)
            .unwrap_or_else(|| run.lens.label().to_owned());
        let selection = (id.to_owned(), finding.title.clone());
        let scope = run.scope.clone();
        let route = self.workspace_route();
        if self.open_analysis_assistant_route(
            &source,
            &scope,
            &title,
            Some((&selection.0, &selection.1)),
            tx,
        ) && self.workspace_route() != route
        {
            self.set_workspace_return(route, crate::analysis::ASK_PRODUCT.to_owned());
        }
    }

    pub(crate) fn active_studio_finding(&self) -> Option<(&AnalysisRun, &Finding)> {
        let exploration = self
            .analysis
            .exploration
            .as_ref()
            .filter(|value| value.open)?;
        let snapshot = exploration.displayed_snapshot()?;
        let phase = exploration
            .review_phase
            .unwrap_or_else(|| Phase::current(&snapshot.run));
        stage_findings(snapshot, phase)
            .get(exploration.review_step)
            .map(|(_, finding)| (&snapshot.run, *finding))
    }

    pub(crate) fn select_studio_finding(&mut self, phase: Phase, step: usize, _tx: &mut Tx) {
        let Some(exploration) = &mut self.analysis.exploration else {
            return;
        };
        let Some(snapshot) = exploration.displayed_snapshot() else {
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
        if phase == Phase::Publish {
            // An explicit finding is a drill-down, unlike a fresh publication.
            exploration.studio.discovery.collapsed = true;
        }
        if previous != step || previous_phase != phase {
            let guided = exploration.studio.guide.open && previous_phase == phase;
            exploration.studio.reset_finding();
            exploration.studio.guide.open = guided;
        }
        exploration.studio.show_findings = false;
        exploration.entry_offset = (0.0, if step >= previous { 14.0 } else { -14.0 });
        self.refresh_active_studio_review();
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
        let Some(snapshot) = exploration.displayed_snapshot() else {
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
        exploration.studio.graph_node = None;
        if let Some(opener) = evidence_opener {
            exploration.studio.inspect_evidence(opener, tx);
        }
    }

    pub(crate) fn select_studio_node(
        &mut self,
        finding_index: usize,
        id: &str,
        opener: &str,
        tx: &mut Tx,
    ) {
        let Some((run, finding)) = self.active_studio_finding() else {
            return;
        };
        if run.findings.get(finding_index) != Some(finding)
            || !matches!(&finding.data, Some(FindingData::Graph { nodes, .. }) if nodes.iter().any(|node| node.id == id))
        {
            return;
        }
        if let Some(exploration) = &mut self.analysis.exploration {
            exploration.studio.graph_node = Some(id.to_owned());
            exploration.studio.selected_mark = None;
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
        let Some(snapshot) = exploration.displayed_snapshot() else {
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
        }
        self.refresh_active_studio_review();
        tx.focus(phase.key(), tx.focus_visible());
        tx.scroll_to_y("analysis-exploration-scroll", 0.0);
    }

    pub(crate) fn hide_analysis_exploration(&mut self) {
        if let Some(exploration) = &mut self.analysis.exploration {
            exploration.open = false;
        }
    }

    pub(crate) fn close_analysis_exploration(&mut self, tx: &mut Tx) {
        self.hide_analysis_exploration();
        if self
            .workspace_return
            .as_ref()
            .is_some_and(|point| point.focus == ENTRY_KEY)
        {
            self.return_to_workspace_route(tx);
        } else {
            tx.focus(ENTRY_KEY, tx.focus_visible());
            tx.scroll_into_view(ENTRY_KEY.to_owned());
        }
    }

    pub(crate) fn read_analysis_exploration(&mut self) {
        let Some(exploration) = &self.analysis.exploration else {
            return;
        };
        let roadmap = self.analysis_exploration_roadmap_supported();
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
            if roadmap {
                AnalysisRequest::ExplorationRoadmap(ExplorationRoadmapRequest::Status {
                    request_id: request_id.clone(),
                    registration_id: registration_id.clone(),
                })
            } else {
                AnalysisRequest::ExplorationStatus {
                    request_id: request_id.clone(),
                    registration_id: registration_id.clone(),
                }
            }
        } else if let Some(snapshot) = &exploration.snapshot {
            self.exploration_job_request(snapshot.run.job_id.clone())
        } else if roadmap {
            AnalysisRequest::ExplorationRoadmap(ExplorationRoadmapRequest::Latest {
                scope: exploration.scope.clone(),
            })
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
            if exploration.viewing_guided_history() {
                return;
            }
            exploration.automatic_remaining = 3;
        }
        self.start_analysis_exploration_with_lens(None, false, tx);
    }

    pub(crate) fn stop_automatic_analysis_exploration(&mut self) {
        if let Some(exploration) = &mut self.analysis.exploration {
            exploration.automatic_remaining = 0;
        }
    }

    pub(crate) fn start_analysis_exploration(&mut self, tx: &mut Tx) {
        self.start_analysis_exploration_with_lens(None, true, tx);
    }

    pub(crate) fn start_analysis_exploration_lens(
        &mut self,
        previous_job_id: &str,
        lens: Lens,
        tx: &mut Tx,
    ) {
        if self.analysis_exploration_lens_choice_supported() {
            self.start_analysis_exploration_with_lens(Some((previous_job_id, lens)), true, tx);
        }
    }

    fn start_analysis_exploration_with_lens(
        &mut self,
        choice: Option<(&str, Lens)>,
        manual: bool,
        tx: &mut Tx,
    ) {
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
            || exploration.viewing_guided_history()
            || !exploration.checked
            || exploration.operation.is_some()
            || exploration
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| super::active(&snapshot.run))
        {
            return;
        }
        if let Some((previous_job_id, lens)) = choice {
            if exploration.start_request.is_some()
                || exploration.next_job() != Some(previous_job_id)
                || !exploration.snapshot.as_ref().is_some_and(|snapshot| {
                    lens != snapshot.run.lens && snapshot.context.eligible_lenses.contains(&lens)
                })
            {
                return;
            }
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
                    lens: choice.map(|(_, lens)| lens),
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
            exploration.pending_manual_start = manual;
            exploration.automatic_remaining = exploration.automatic_remaining.saturating_sub(1);
        }
        // A lost submission reply must not create a second exploration job.
        exploration.start_request = Some(request.clone());
        self.send_analysis_exploration(request, Operation::Start);
    }

    pub(crate) fn cancel_analysis_exploration(&mut self) {
        if self
            .analysis
            .exploration
            .as_ref()
            .is_some_and(Exploration::viewing_guided_history)
        {
            return;
        }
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
            let refresh = (operation == Operation::Cancel && result.is_ok())
                || (operation == Operation::Start
                    && matches!(&result, Ok(AnalysisResponse::Exploration(Some(_))))
                    && state.analysis_exploration_roadmap_supported());
            if let Some(exploration) = &mut state.analysis.exploration {
                // Bookmarks and saved steps are historical reads, not new work.
                let live =
                    exploration.restoring_bookmark.is_none() && exploration.bookmark_live.is_none();
                let submitted = operation == Operation::Start
                    || operation == Operation::Read && exploration.start_request.is_some();
                exploration.complete(operation, result);
                let accepted = match operation {
                    Operation::Read => exploration.read_error.is_none(),
                    Operation::Start | Operation::Cancel => exploration.action_error.is_none(),
                };
                if let Some(snapshot) = exploration.snapshot.as_ref().filter(|_| live && accepted) {
                    state.analysis.progress.observe(
                        &snapshot.run,
                        submitted,
                        &mut state.cloud,
                        state.clock,
                    );
                    if operation != Operation::Cancel && !exploration.viewing_guided_history() {
                        if let Some(decision) = state
                            .analysis
                            .progress
                            .selection(snapshot, submitted, refresh)
                        {
                            state.cloud.record_decision(decision, state.clock);
                        }
                    }
                }
                if refresh {
                    state.read_analysis_exploration();
                }
            }
            state.refresh_active_studio_review();
            if state
                .analysis
                .exploration
                .as_ref()
                .is_some_and(|exploration| {
                    exploration.show_guided_history && exploration.guided_history_error().is_none()
                })
            {
                state.refresh_guided_history();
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
        if let Some(offset) = self
            .analysis
            .exploration
            .as_mut()
            .and_then(|exploration| exploration.restore_scroll_y.take())
        {
            tx.scroll_to_y("analysis-exploration-scroll", offset);
        }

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
                if exploration.viewing_guided_history()
                    || exploration.review_phase.is_some()
                    || exploration.studio.lesson == StudioLesson::NextLens
                {
                    return false;
                }
                if can_continue
                    && exploration.read_error.is_none()
                    && exploration.action_error.is_none()
                    && exploration.next_job().is_some()
                {
                    self.start_analysis_exploration_with_lens(None, false, tx);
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

    pub(crate) fn show_exploration_product(&mut self, opener: &str, tx: &mut Tx) {
        let Some(snapshot) = self
            .analysis
            .exploration
            .as_ref()
            .filter(|exploration| exploration.open)
            .and_then(|exploration| exploration.displayed_snapshot())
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
            compare_finding: None,
            from_inbox: false,
            require_publication: true,
            job_id: publication.job_id.clone(),
            scope: Some(snapshot.run.scope.clone()),
            exact_scope: true,
            lens: Some(publication.lens),
            opener: opener.to_owned(),
        };
        if opener == PRODUCT_KEY {
            self.show_studio_analysis_output(modal, tx);
        } else {
            self.show_analysis_output(modal, tx);
        }
    }

    pub(crate) fn open_analysis_exploration_job(&mut self, tx: &mut Tx) {
        if let Some(job_id) = self
            .analysis
            .exploration
            .as_ref()
            .and_then(|exploration| exploration.displayed_snapshot())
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
                            .displayed_snapshot()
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
        let candidates = stage_findings(snapshot, phase);
        let step = bookmark
            .finding_id
            .as_ref()
            .filter(|id| snapshot.run.finding(id).is_some())
            .and_then(|id| {
                candidates
                    .iter()
                    .position(|(_, finding)| finding.id.as_ref() == Some(id))
            });
        self.review_step = step.unwrap_or(0);
        self.bookmark_error = if bookmark.finding_id.is_some() && step.is_none() {
            Some("The saved finding is unavailable. Opened the saved stage.".to_owned())
        } else {
            None
        };
        if let Some((_, finding)) = step.and_then(|step| candidates.get(step)) {
            if phase == Phase::Publish {
                self.studio.discovery.collapsed = true;
            }
            let presentation = &self.bookmark_presentation;
            self.studio.table = presentation.table;
            self.studio.focus = presentation.focused;
            if let Some(saved) = &presentation.selection_fingerprint {
                self.studio.selected_mark = resolve_fingerprint(finding, saved);
                if self.studio.selected_mark.is_none() {
                    self.bookmark_error =
                        Some("The saved datum is unavailable. Opened its finding.".into());
                }
            }
            if presentation.inspect_evidence {
                self.studio.evidence_opener = Some(EVIDENCE_KEY.to_owned());
            }
            if let Some(saved) = &presentation.graph_node_fingerprint {
                if let Some(FindingData::Graph { nodes, .. }) = &finding.data {
                    let mut matches = nodes
                        .iter()
                        .filter(|node| graph_node_fingerprint(&node.id) == *saved);
                    self.studio.graph_node = matches
                        .next()
                        .filter(|_| matches.next().is_none())
                        .map(|node| node.id.clone());
                }
                if self.studio.graph_node.is_none() {
                    self.bookmark_error =
                        Some("The saved entity is unavailable. Opened its finding.".into());
                }
            }
            self.restore_scroll_y = Some(presentation.scroll_y as f32);
        }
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
                    && self.accept(snapshot, bookmark.is_none())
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
                    self.pending_manual_start = false;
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

fn graph_node_fingerprint(id: &str) -> String {
    format!("{:x}", Sha256::digest(id.as_bytes()))
}

fn fingerprint(finding: &Finding, index: usize) -> Option<String> {
    let data = match (&finding.chart, &finding.data) {
        (Some(chart), _) => serde_json::to_vec(chart.marks.get(index)?),
        (None, Some(FindingData::Graph { edges, .. })) => serde_json::to_vec(edges.get(index)?),
        (None, Some(FindingData::Table { rows, .. })) => serde_json::to_vec(rows.get(index)?),
        _ => return None,
    }
    .ok()?;
    Some(format!("{:x}", Sha256::digest(data)))
}

fn resolve_fingerprint(finding: &Finding, target: &str) -> Option<usize> {
    let mut matching =
        (0..32).filter(|&index| fingerprint(finding, index).as_deref() == Some(target));
    let selection = matching.next()?;
    matching.next().is_none().then_some(selection)
}

pub(crate) fn published_snapshot(snapshot: &AnalysisExploration) -> bool {
    let run = &snapshot.run;
    snapshot
        .publication
        .as_ref()
        .is_some_and(|p| p.job_id == run.job_id && p.lens == run.lens)
        && super::published(run)
}

pub(crate) fn stage_findings(
    snapshot: &AnalysisExploration,
    phase: Phase,
) -> Vec<(usize, &Finding)> {
    let run = &snapshot.run;
    if phase < Phase::Explore || (phase == Phase::Publish && !published_snapshot(snapshot)) {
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
        (!finding.is_learned_analysis(), !preferred_stage, !visual)
    });
    findings
}
