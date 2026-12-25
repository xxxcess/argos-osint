//! Embedded-only dataset intelligence contracts. Dataset and row keys are opaque
//! references whose authority is checked by the companion on every request.

use std::collections::BTreeSet;
use std::fmt;

mod charts;
mod exploration;
mod products;
mod provenance;
mod roadmap;
mod selection;

pub use charts::ChartData;
pub use charts::ChartKind;
pub use charts::ChartMark;
pub use exploration::AnalysisExploration;
pub use exploration::ExplorationContext;
pub use exploration::FieldHistogram;
pub use exploration::PairGrid;
pub use products::tentative_products;
pub use products::DatasetProduct;
pub use products::DatasetProfile;
pub use products::ProductBuildAttempt;
pub use products::ProductBuildConfig;
pub use products::ProductBuildCoverage;
pub use products::ProductBuildFact;
pub use products::ProductBuildPlan;
pub use products::ProductBuildPublication;
pub use products::ProductStatus;
pub use products::ProfileColumn;
pub use products::PublishedProduct;
pub use provenance::EvidenceResolution;
pub use provenance::EvidenceUnavailableReason;
pub use provenance::FindingProducer;
pub use provenance::FindingProvenance;
pub use provenance::FindingRole;
pub use provenance::OracleEvaluationIdentity;
pub use provenance::UNKNOWN_PROVENANCE;
pub use roadmap::ExplorationCandidate;
pub use roadmap::ExplorationFieldRoles;
pub use roadmap::ExplorationRoadmap;
pub use roadmap::ExplorationRoadmapRequest;
pub use roadmap::FieldRelationship;
pub use roadmap::FieldRelationshipSupport;
pub use roadmap::PreviousExplorationVerification;
pub use selection::ModelActivation;
pub use selection::ModelActivationStatus;
pub use selection::ModelArtifactSource;
pub use selection::ModelRejection;
pub use selection::SelectionCounts;
pub use selection::SelectionFunnel;
pub use selection::SelectionProducer;
pub use selection::SelectionReceipt;
pub use selection::SelectionStage;

use serde::Deserialize;
use serde::Serialize;

/// Capability advertised only by companions with analysis enabled.
pub const DATASET_ANALYSIS_FEATURE: &str = "dataset-analysis-v1";

/// Columns stored by the weekly Change Investigation reducer.
pub const CHANGE_COMPARISON_COLUMNS: [&str; 8] = [
    "Group",
    "Earlier mean",
    "Later mean",
    "Earlier usable",
    "Later usable",
    "Within-group",
    "Mix",
    "Contribution",
];
/// Optional trailing columns on older-compatible Change Investigation tables.
pub const CHANGE_COMPARISON_TOTALS: [&str; 2] = ["Earlier total", "Later total"];
/// Capability for profile-based recommendations and confirmed build attempts.
pub const ANALYSIS_RECOMMENDATIONS_FEATURE: &str = "analysis-recommendations-v1";
/// Capability for a pinned dataset exploration run.
pub const ANALYSIS_EXPLORATION_FEATURE: &str = "analysis-exploration-v1";
/// Capability for explicitly continuing a published exploration with a distinct lens.
pub const ANALYSIS_EXPLORATION_NEXT_FEATURE: &str = "analysis-exploration-next-v1";
/// Capability for choosing the exact eligible lens of an exploration successor.
pub const ANALYSIS_EXPLORATION_LENS_CHOICE_FEATURE: &str = "analysis-exploration-lens-choice-v1";
/// Capability for a versioned exploration roadmap and field relationships read.
pub const ANALYSIS_EXPLORATION_ROADMAP_FEATURE: &str = "analysis-exploration-roadmap-v1";
/// Selection provenance for a lens chosen by the operator from the saved run.
pub const OPERATOR_SELECTED_EXPLORATION_POLICY: &str = "operator-selected-lens-v1";

/// The exact byte ceiling for an uploaded analysis CSV.
pub const MAX_ANALYSIS_CSV_BYTES: u64 = 1024 * 1024 * 1024;
/// The workstation's bounded catalog of ingested CSV datasets.
pub const MAX_CSV_DATASETS: usize = 100;
/// The maximum display name or column header length.
pub const MAX_ANALYSIS_FIELD_BYTES: usize = 128;
/// The maximum number of columns admitted to the analysis pipeline.
pub const MAX_ANALYSIS_FIELDS: usize = 64;
/// The maximum UTF-8 value length exposed by the CSV adapter.
pub const MAX_ANALYSIS_VALUE_BYTES: usize = 4096;

const MAX_IDENTIFIER_BYTES: usize = 192;

/// An analysis request exceeded its structural and byte limits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct AnalysisContractError;

impl fmt::Display for AnalysisContractError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("invalid dataset analysis request")
    }
}

impl std::error::Error for AnalysisContractError {}

/// A source in the registered workstation's dataset catalog.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum DatasetKey {
    Actors,
    Bbk {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    Csv {
        id: String,
    },
}

impl DatasetKey {
    /// Validate the key shape without establishing access to the source.
    pub fn validate(&self) -> Result<(), AnalysisContractError> {
        match self {
            Self::Bbk {
                session_id: Some(id),
            }
            | Self::Csv { id }
                if !valid_identifier(id) =>
            {
                Err(AnalysisContractError)
            }
            _ => Ok(()),
        }
    }
}

/// A source descriptor. Revisions pin the view used for a run.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct DatasetRef {
    pub key: DatasetKey,
    pub title: String,
    pub revision: String,
    pub fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_count: Option<u64>,
}

impl DatasetRef {
    #[must_use]
    pub fn new(key: DatasetKey, title: String, revision: String, fields: Vec<String>) -> Self {
        Self {
            key,
            title,
            revision,
            fields,
            row_count: None,
        }
    }

    /// Check an advertised source descriptor before presenting or using it.
    pub fn validate(&self) -> Result<(), AnalysisContractError> {
        self.key.validate()?;
        if valid_identifier(&self.revision)
            && valid_label(&self.title)
            && !self.fields.is_empty()
            && valid_fields(&self.fields)
        {
            Ok(())
        } else {
            Err(AnalysisContractError)
        }
    }
}

/// Select a revision and optionally narrow its analysis fields. A blank field
/// list retains the source columns. Group, order, and target choices are explicit.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AnalysisScope {
    pub dataset: DatasetKey,
    pub revision: String,
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_field: Option<String>,
}

impl AnalysisScope {
    #[must_use]
    pub fn new(dataset: DatasetKey, revision: String) -> Self {
        Self {
            dataset,
            revision,
            fields: Vec::new(),
            group_field: None,
            order_field: None,
            target_field: None,
        }
    }

    /// Check shape before the companion resolves revision and field membership.
    pub fn validate(&self) -> Result<(), AnalysisContractError> {
        self.dataset.validate()?;
        if !valid_identifier(&self.revision)
            || !valid_fields(&self.fields)
            || [&self.group_field, &self.order_field, &self.target_field]
                .into_iter()
                .filter_map(Option::as_deref)
                .any(|field| !valid_label(field))
        {
            return Err(AnalysisContractError);
        }
        Ok(())
    }
}

/// One authorized source row. Values appear in the source descriptor's field order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AnalysisRow {
    pub id: String,
    pub values: Vec<Option<String>>,
}

impl AnalysisRow {
    #[must_use]
    pub fn new(id: String, values: Vec<Option<String>>) -> Self {
        Self { id, values }
    }
}

/// App views over the reusable dataset analysis stages.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Lens {
    Spectrum,
    Sentinel,
    Resolve,
    Nexus,
    Ensemble,
    Pulse,
    Oracle,
    ChangeInvestigation,
    EntityLinkReview,
    ModelReadiness,
}

impl Lens {
    /// Primitive lenses evaluated by a full analysis run.
    pub const ALL: [Self; 7] = [
        Self::Spectrum,
        Self::Sentinel,
        Self::Resolve,
        Self::Nexus,
        Self::Ensemble,
        Self::Pulse,
        Self::Oracle,
    ];

    /// Products that combine lenses in one pinned run.
    pub const COMBINED: [Self; 3] = [
        Self::ChangeInvestigation,
        Self::EntityLinkReview,
        Self::ModelReadiness,
    ];

    /// Every product that can be selected or reopened in Data.
    pub fn products() -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().chain(Self::COMBINED)
    }

    #[must_use]
    pub const fn is_combined(self) -> bool {
        matches!(
            self,
            Self::ChangeInvestigation | Self::EntityLinkReview | Self::ModelReadiness
        )
    }

    /// Outcome evaluation always requires an explicit choice by the operator.
    #[must_use]
    pub const fn requires_target(self) -> bool {
        matches!(self, Self::Oracle | Self::ModelReadiness)
    }

    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Spectrum => "spectrum",
            Self::Sentinel => "sentinel",
            Self::Resolve => "resolve",
            Self::Nexus => "nexus",
            Self::Ensemble => "ensemble",
            Self::Pulse => "pulse",
            Self::Oracle => "oracle",
            Self::ChangeInvestigation => "change_investigation",
            Self::EntityLinkReview => "entity_link_review",
            Self::ModelReadiness => "model_readiness",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Spectrum => "Spectrum",
            Self::Sentinel => "Sentinel",
            Self::Resolve => "Resolve",
            Self::Nexus => "Nexus",
            Self::Ensemble => "Ensemble",
            Self::Pulse => "Pulse",
            Self::Oracle => "Oracle",
            Self::ChangeInvestigation => "Change investigation",
            Self::EntityLinkReview => "Entity link review",
            Self::ModelReadiness => "Model readiness",
        }
    }
}

/// The ordered pipeline. Stages use receipts from the same pinned scope.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Stage {
    Ingest,
    Extract,
    Vet,
    Organize,
    Analyze,
    Verify,
    Publish,
}

impl Stage {
    pub const ALL: [Self; 7] = [
        Self::Ingest,
        Self::Extract,
        Self::Vet,
        Self::Organize,
        Self::Analyze,
        Self::Verify,
        Self::Publish,
    ];

    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Ingest => "ingest",
            Self::Extract => "extract",
            Self::Vet => "vet",
            Self::Organize => "organize",
            Self::Analyze => "analyze",
            Self::Verify => "verify",
            Self::Publish => "publish",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ingest => "Ingest",
            Self::Extract => "Extract",
            Self::Vet => "Vet",
            Self::Organize => "Organize",
            Self::Analyze => "Analyze",
            Self::Verify => "Verify",
            Self::Publish => "Publish",
        }
    }
}

/// Execution scope for one submitted job.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RunMode {
    Stage(Stage),
    Continue,
    Full,
}

/// Current state of a stage for the run's exact source revision.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum StageStatus {
    Pending,
    Running,
    Complete,
    Skipped,
    Failed,
    Cancelled,
}

impl StageStatus {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Running => "Running",
            Self::Complete => "Complete",
            Self::Skipped => "Skipped",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }
}

/// A durable stage receipt with counts from the actual computation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct StageReceipt {
    pub stage: Stage,
    pub status: StageStatus,
    pub rows_read: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows_total: Option<u64>,
    /// Coverage reported by the computation. Older receipts carry counts only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<AnalysisCoverage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_millis: Option<u64>,
    /// Outcome of source recomputation, when recorded by the Verify stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<VerificationReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl StageReceipt {
    #[must_use]
    pub const fn new(stage: Stage, status: StageStatus) -> Self {
        Self {
            stage,
            status,
            rows_read: 0,
            rows_total: None,
            coverage: None,
            elapsed_millis: None,
            verification: None,
            detail: None,
        }
    }
}

/// Evidence from the verifier rather than the surrounding job status. Passed
/// recomputation still requires a separate, committed publication receipt.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum VerificationReceipt {
    NotRun,
    Passed {
        /// Number of distinct row references retained in the verification finding.
        cited_rows: usize,
    },
    Failed,
}

/// The source-reading method used for a stage or finding.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CoverageMethod {
    Window,
    FullScan,
    Mixed,
    Sample,
}

impl CoverageMethod {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Window => "Source window",
            Self::FullScan => "Full revision scan",
            Self::Mixed => "Full scan and bounded lenses",
            Self::Sample => "Bounded source sample",
        }
    }
}

/// Coverage describes the input the stage examined. A finding's denominator
/// can be smaller when its calculation applies to a subset of that input.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AnalysisCoverage {
    pub method: CoverageMethod,
    pub rows_examined: u64,
    pub total_rows: Option<u64>,
}

impl AnalysisCoverage {
    #[must_use]
    pub const fn new(method: CoverageMethod, rows_examined: u64, total_rows: Option<u64>) -> Self {
        Self {
            method,
            rows_examined,
            total_rows,
        }
    }
}

/// The nature or verification state of a reported finding.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Verification {
    Observed,
    Estimated,
    Inferred,
    Verified,
    Unsupported,
    Rejected,
}

impl Verification {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Observed => "Observed",
            Self::Estimated => "Estimated",
            Self::Inferred => "Inferred",
            Self::Verified => "Verified",
            Self::Unsupported => "Unsupported",
            Self::Rejected => "Rejected",
        }
    }
}

/// One deterministic result and its evidence within the job's pinned scope.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Finding {
    /// Content-derived identity from the run that computed the finding.
    /// A continuation preserves IDs for inherited findings. Legacy findings may lack IDs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub stage: Stage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens: Option<Lens>,
    pub title: String,
    pub detail: String,
    pub method: String,
    pub verification: Verification,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub denominator: Option<u64>,
    /// Per-calculation input, including the bounded lenses of a mixed run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<AnalysisCoverage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limitations: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<FindingData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chart: Option<ChartData>,
    /// Durable provenance bound when saved. Absent on legacy receipts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<FindingProvenance>,
    /// Exact fit and split identities on a completed Oracle evaluation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oracle_evaluation: Option<OracleEvaluationIdentity>,
}

impl Finding {
    /// A locally fitted result, distinct from the policy that chose a lens.
    #[must_use]
    pub fn is_learned_analysis(&self) -> bool {
        self.provenance
            .as_ref()
            .is_some_and(|p| matches!(p.producer, FindingProducer::NeuralAnalysis { .. }))
    }

    #[must_use]
    pub fn new(title: String, detail: String, method: String, verification: Verification) -> Self {
        Self {
            id: None,
            stage: Stage::Analyze,
            lens: None,
            title,
            detail,
            method,
            verification,
            denominator: None,
            coverage: None,
            evidence: Vec::new(),
            limitations: Vec::new(),
            data: None,
            chart: None,
            provenance: None,
            oracle_evaluation: None,
        }
    }

    #[must_use]
    pub fn with_stage(mut self, stage: Stage) -> Self {
        self.stage = stage;
        self
    }

    #[must_use]
    pub fn with_provenance(mut self, provenance: FindingProvenance) -> Self {
        self.provenance = Some(provenance);
        self
    }

    /// Collect all cited row IDs from this finding and its chart marks in
    /// deterministic first-seen order.
    #[must_use]
    pub fn collected_evidence_ids(&self) -> Vec<String> {
        let mut seen = BTreeSet::new();
        let mut ids = Vec::new();
        for id in &self.evidence {
            if seen.insert(id.as_str()) {
                ids.push(id.clone());
            }
        }
        if let Some(chart) = &self.chart {
            for mark in &chart.marks {
                for id in &mark.evidence {
                    if seen.insert(id.as_str()) {
                        ids.push(id.clone());
                    }
                }
            }
        }
        ids
    }

    /// Return bound provenance or an explicit `unknown` fallback for legacy receipts.
    #[must_use]
    pub fn resolved_provenance(&self) -> FindingProvenance {
        self.provenance.clone().unwrap_or_else(|| {
            FindingProvenance::unknown(
                self.method.clone(),
                self.coverage,
                self.collected_evidence_ids(),
            )
        })
    }
}

/// Compact evidence tables or typed graph inputs retained with a finding.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum FindingData {
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Graph {
        nodes: Vec<GraphNode>,
        edges: Vec<GraphEdge>,
    },
}

/// A bounded graph node appears at most once per graph finding.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct GraphNode {
    pub id: String,
    pub label: String,
}

impl GraphNode {
    #[must_use]
    pub fn new(id: String, label: String) -> Self {
        Self { id, label }
    }
}

/// Recorded, shared attribute, and candidate relationships remain distinguishable.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum GraphEdgeKind {
    Recorded,
    SharedAttribute,
    Candidate,
}

/// A relationship between nodes in this finding's bounded graph.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct GraphEdge {
    pub from: String,
    pub to: String,
    pub kind: GraphEdgeKind,
}

impl GraphEdge {
    #[must_use]
    pub fn new(from: String, to: String, kind: GraphEdgeKind) -> Self {
        Self { from, to, kind }
    }
}

/// State of the durable job that owns an analysis run.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RunStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl RunStatus {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Running => "Running",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }
}

/// Operator-selected interpretation pinned to each registered analysis.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StudioDecoding {
    #[default]
    Baseline,
    Calendar,
    Numeric,
    CalendarNumeric,
}

impl StudioDecoding {
    #[must_use]
    pub fn is_baseline(&self) -> bool {
        *self == Self::Baseline
    }
}

/// The public snapshot of one registered workstation's durable analysis job.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AnalysisRun {
    #[serde(default, skip_serializing_if = "StudioDecoding::is_baseline")]
    pub decoding: StudioDecoding,
    pub job_id: String,
    pub scope: AnalysisScope,
    pub lens: Lens,
    pub mode: RunMode,
    pub status: RunStatus,
    pub receipts: Vec<StageReceipt>,
    pub findings: Vec<Finding>,
}

impl AnalysisRun {
    #[must_use]
    pub fn new(job_id: String, scope: AnalysisScope, lens: Lens, mode: RunMode) -> Self {
        Self {
            job_id,
            scope,
            lens,
            mode,
            decoding: StudioDecoding::Baseline,
            status: RunStatus::Queued,
            receipts: Vec::new(),
            findings: Vec::new(),
        }
    }

    /// Resolve a stable finding ID, refusing ambiguous or legacy references.
    #[must_use]
    pub fn finding(&self, id: &str) -> Option<&Finding> {
        let mut matching = self
            .findings
            .iter()
            .filter(|finding| finding.id.as_deref() == Some(id));
        let finding = matching.next()?;
        matching.next().is_none().then_some(finding)
    }
}

/// The user can resolve ambiguous automatic delimiter detection explicitly.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CsvDelimiter {
    #[default]
    Auto,
    Comma,
    Tab,
    Semicolon,
}

impl CsvDelimiter {
    #[must_use]
    pub const fn byte(self) -> Option<u8> {
        match self {
            Self::Auto => None,
            Self::Comma => Some(b','),
            Self::Tab => Some(b'\t'),
            Self::Semicolon => Some(b';'),
        }
    }
}

/// Declare and stage exact bytes from a file without sending its path.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct CsvUploadRequest {
    pub title: String,
    pub sha256: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub delimiter: CsvDelimiter,
}

impl CsvUploadRequest {
    /// Construct a validated upload declaration for an open file.
    pub fn new(
        title: String,
        sha256: String,
        size_bytes: u64,
        delimiter: CsvDelimiter,
    ) -> Result<Self, AnalysisContractError> {
        let request = Self {
            title,
            sha256: sha256.to_ascii_lowercase(),
            size_bytes,
            delimiter,
        };
        request.validate()?;
        Ok(request)
    }

    /// Validate the declaration. The companion hashes the bytes independently.
    pub fn validate(&self) -> Result<(), AnalysisContractError> {
        if !valid_label(&self.title)
            || self.size_bytes == 0
            || self.size_bytes > MAX_ANALYSIS_CSV_BYTES
            || self.sha256.len() != 64
            || !self.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(AnalysisContractError);
        }
        Ok(())
    }
}

/// Typed local requests. Availability and registration are checked at dispatch.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "request",
    content = "args",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[non_exhaustive]
pub enum AnalysisRequest {
    List,
    Dataset(DatasetKey),
    Profile {
        scope: AnalysisScope,
    },
    Recommend {
        scope: AnalysisScope,
    },
    ValidateBuild {
        config: ProductBuildConfig,
    },
    Build {
        config: ProductBuildConfig,
        plan_id: String,
        request_id: String,
        registration_id: String,
    },
    BuildStatus {
        request_id: String,
        registration_id: String,
    },
    BuildStatusWithEvidence {
        request_id: String,
        registration_id: String,
    },
    ExplorationStart {
        scope: AnalysisScope,
        request_id: String,
        registration_id: String,
    },
    ExplorationNext {
        previous_job_id: String,
        /// Omit to keep the companion's automatic continuation policy.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lens: Option<Lens>,
        request_id: String,
        registration_id: String,
    },
    ExplorationStatus {
        request_id: String,
        registration_id: String,
    },
    ExplorationJob {
        job_id: String,
    },
    LatestExploration {
        scope: AnalysisScope,
    },
    ExplorationRoadmap(ExplorationRoadmapRequest),
    Run {
        scope: AnalysisScope,
        lens: Lens,
        mode: RunMode,
        request_id: String,
    },
    Latest {
        scope: AnalysisScope,
        lens: Lens,
    },
    Status {
        job_id: String,
    },
    Cancel {
        job_id: String,
        request_id: String,
    },
    Evidence {
        scope: AnalysisScope,
        row_id: String,
    },
    UploadStart(CsvUploadRequest),
}

impl AnalysisRequest {
    /// Validate shape. This never substitutes for backend authorization.
    pub fn validate(&self) -> Result<(), AnalysisContractError> {
        match self {
            Self::List => Ok(()),
            Self::Dataset(key) => key.validate(),
            Self::Profile { scope }
            | Self::Recommend { scope }
            | Self::LatestExploration { scope } => validate_profile_scope(scope),
            Self::ExplorationRoadmap(request) => request.validate(),
            Self::ValidateBuild { config } => config.validate(),
            Self::Build {
                config,
                plan_id,
                request_id,
                registration_id,
            } => {
                config.validate()?;
                if plan_id.len() != 64 || !plan_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    return Err(AnalysisContractError);
                }
                validate_build_registration(registration_id)?;
                validate_request_id(request_id)
            }
            Self::BuildStatus {
                request_id,
                registration_id,
            }
            | Self::BuildStatusWithEvidence {
                request_id,
                registration_id,
            }
            | Self::ExplorationStatus {
                request_id,
                registration_id,
            } => {
                validate_build_registration(registration_id)?;
                validate_request_id(request_id)
            }
            Self::ExplorationStart {
                scope,
                request_id,
                registration_id,
            } => {
                validate_profile_scope(scope)?;
                validate_build_registration(registration_id)?;
                validate_request_id(request_id)
            }
            Self::ExplorationNext {
                previous_job_id,
                request_id,
                registration_id,
                ..
            } => {
                validate_identifier(previous_job_id)?;
                validate_build_registration(registration_id)?;
                validate_request_id(request_id)
            }
            Self::Run {
                scope,
                lens,
                mode,
                request_id,
            } => {
                scope.validate()?;
                if lens.is_combined() && *mode == RunMode::Full {
                    return Err(AnalysisContractError);
                }
                validate_request_id(request_id)
            }
            Self::Latest { scope, .. } => scope.validate(),
            Self::Status { job_id } | Self::ExplorationJob { job_id } => {
                validate_identifier(job_id)
            }
            Self::Cancel { job_id, request_id } => {
                validate_identifier(job_id)?;
                validate_request_id(request_id)
            }
            Self::Evidence { scope, row_id } => {
                scope.validate()?;
                validate_identifier(row_id)
            }
            Self::UploadStart(request) => request.validate(),
        }
    }
}

/// The local companion response contains no machine paths or remote upload routes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(
    tag = "response",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[non_exhaustive]
pub enum AnalysisResponse {
    Datasets(Vec<DatasetRef>),
    Dataset(DatasetRef),
    Profile(DatasetProfile),
    Recommendation(Option<Box<ProductBuildPlan>>),
    BuildPlan(Box<ProductBuildPlan>),
    BuildInvalid(String),
    BuildAttempt(Option<Box<ProductBuildAttempt>>),
    Exploration(Option<Box<AnalysisExploration>>),
    Run(AnalysisRun),
    Latest(Option<AnalysisRun>),
    Evidence(AnalysisRow),
    EvidenceUnavailable {
        reason: EvidenceUnavailableReason,
        row_id: String,
        revision: String,
    },
    UploadTicket {
        upload_id: String,
    },
}

fn validate_profile_scope(scope: &AnalysisScope) -> Result<(), AnalysisContractError> {
    scope.validate()?;
    if !scope.fields.is_empty()
        || scope.group_field.is_some()
        || scope.order_field.is_some()
        || scope.target_field.is_some()
    {
        return Err(AnalysisContractError);
    }
    Ok(())
}

fn valid_fields(fields: &[String]) -> bool {
    let mut seen = BTreeSet::new();
    fields.len() <= MAX_ANALYSIS_FIELDS
        && fields
            .iter()
            .all(|field| valid_label(field) && seen.insert(field))
}

fn valid_label(value: &str) -> bool {
    value.len() <= MAX_ANALYSIS_FIELD_BYTES
        && !value.trim().is_empty()
        && !value.chars().any(char::is_control)
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_IDENTIFIER_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':' | b'.'))
}

fn validate_identifier(value: &str) -> Result<(), AnalysisContractError> {
    if valid_identifier(value) {
        Ok(())
    } else {
        Err(AnalysisContractError)
    }
}

fn validate_build_registration(value: &str) -> Result<(), AnalysisContractError> {
    if value.len() > 128 {
        return Err(AnalysisContractError);
    }
    validate_identifier(value)
}

fn validate_request_id(value: &str) -> Result<(), AnalysisContractError> {
    if (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        Ok(())
    } else {
        Err(AnalysisContractError)
    }
}

#[cfg(test)]
mod tests {
    use super::AnalysisCoverage;
    use super::AnalysisRequest;
    use super::AnalysisResponse;
    use super::AnalysisRun;
    use super::AnalysisScope;
    use super::CoverageMethod;
    use super::CsvDelimiter;
    use super::CsvUploadRequest;
    use super::DatasetKey;
    use super::EvidenceResolution;
    use super::EvidenceUnavailableReason;
    use super::ExplorationContext;
    use super::Finding;
    use super::FindingProducer;
    use super::FindingProvenance;
    use super::FindingRole;
    use super::Lens;
    use super::ProductBuildAttempt;
    use super::ProductBuildConfig;
    use super::ProductBuildCoverage;
    use super::ProductBuildPlan;
    use super::RunMode;
    use super::SelectionProducer;
    use super::SelectionReceipt;
    use super::StageReceipt;
    use super::MAX_ANALYSIS_CSV_BYTES;
    use super::UNKNOWN_PROVENANCE;

    #[test]
    fn product_build_response_variants_keep_the_wire_value_shape() {
        let scope = AnalysisScope::new(DatasetKey::Actors, "rev-1".to_owned());
        let config = ProductBuildConfig::new(
            scope.clone(),
            Lens::Spectrum,
            RunMode::Continue,
            "profile-1".to_owned(),
        );
        let plan = ProductBuildPlan::new(config, ProductBuildCoverage::new(4, true, 4, 4));
        let run = AnalysisRun::new(
            "analysis-1".to_owned(),
            scope,
            Lens::Spectrum,
            RunMode::Continue,
        );
        let attempt = ProductBuildAttempt::new(run, &plan);
        let fixtures = [
            (
                AnalysisResponse::Recommendation(Some(Box::new(plan.clone()))),
                serde_json::json!({"response": "recommendation", "value": &plan}),
            ),
            (
                AnalysisResponse::BuildPlan(Box::new(plan.clone())),
                serde_json::json!({"response": "build_plan", "value": &plan}),
            ),
            (
                AnalysisResponse::BuildAttempt(Some(Box::new(attempt.clone()))),
                serde_json::json!({"response": "build_attempt", "value": &attempt}),
            ),
        ];
        for (response, expected) in fixtures {
            assert_eq!(serde_json::to_value(&response).unwrap(), expected);
            assert_eq!(
                serde_json::from_value::<AnalysisResponse>(expected).unwrap(),
                response
            );
        }
    }

    #[test]
    fn exploration_starts_bind_a_profile_scope_and_original_registration() {
        let mut scope = AnalysisScope::new(DatasetKey::Actors, "rev-1".to_owned());
        let start = |scope, registration_id| AnalysisRequest::ExplorationStart {
            scope,
            request_id: "explore-1".to_owned(),
            registration_id,
        };
        let request = start(scope.clone(), "reg-1".to_owned());
        assert!(request.validate().is_ok());
        let wire = serde_json::to_value(&request).unwrap();
        assert_eq!(wire["request"], "exploration_start");
        assert_eq!(wire["args"]["registration_id"], "reg-1");
        assert_eq!(
            serde_json::from_value::<AnalysisRequest>(wire).unwrap(),
            request
        );

        assert!(start(scope.clone(), "".to_owned()).validate().is_err());
        scope.target_field = Some("outcome".to_owned());
        assert!(start(scope, "reg-1".to_owned()).validate().is_err());
    }

    #[test]
    fn exploration_next_binds_a_previous_job_and_original_request() {
        let next = |previous_job_id: &str, lens| AnalysisRequest::ExplorationNext {
            previous_job_id: previous_job_id.to_owned(),
            lens,
            request_id: "explore-next-1".to_owned(),
            registration_id: "reg-1".to_owned(),
        };
        for lens in [None, Some(Lens::Sentinel)] {
            let request = next("analysis-1", lens);
            assert!(request.validate().is_ok());
            let wire = serde_json::to_value(&request).unwrap();
            assert_eq!(wire["request"], "exploration_next");
            assert_eq!(wire["args"]["previous_job_id"], "analysis-1");
            if lens.is_some() {
                assert_eq!(wire["args"]["lens"], "sentinel");
            } else {
                assert!(wire["args"].get("lens").is_none());
            }
            assert_eq!(
                serde_json::from_value::<AnalysisRequest>(wire).unwrap(),
                request
            );
        }
        assert!(next("another/job", None).validate().is_err());
    }

    #[test]
    fn older_exploration_and_verify_receipts_leave_provenance_unrecorded() {
        let context = serde_json::json!({
            "source_title": "Deliveries",
            "profile_job_id": "profile-1",
            "observed_fields": [],
            "rows_profiled": 10,
            "eligible_lenses": ["pulse"],
            "selection_reason": "Usable observations",
            "policy_version": "rule-based-v1"
        });
        let mut decoded: ExplorationContext = serde_json::from_value(context.clone()).unwrap();
        assert!(decoded.selection_receipt.is_none());
        assert_eq!(serde_json::to_value(&decoded).unwrap(), context);
        decoded.selection_receipt =
            Some(SelectionReceipt::new(SelectionProducer::DeterministicRule));
        assert_eq!(
            serde_json::from_value::<ExplorationContext>(serde_json::to_value(&decoded).unwrap())
                .unwrap(),
            decoded
        );

        let receipt = serde_json::json!({"stage":"verify", "status":"complete", "rows_read":10});
        let decoded: StageReceipt = serde_json::from_value(receipt.clone()).unwrap();
        assert!(decoded.verification.is_none());
        assert_eq!(serde_json::to_value(&decoded).unwrap(), receipt);
    }

    #[test]
    fn scope_keys_columns_and_request_ids_are_bounded() {
        let mut scope = AnalysisScope::new(DatasetKey::Actors, "rev-1".into());
        let make_request = |scope, request_id| AnalysisRequest::Run {
            scope,
            lens: Lens::Spectrum,
            mode: RunMode::Full,
            request_id,
        };
        assert!(make_request(scope.clone(), "req_1".into())
            .validate()
            .is_ok());
        assert!(make_request(scope.clone(), "parent/child".into())
            .validate()
            .is_err());

        scope.fields = vec!["category".into(), "category".into()];
        assert!(scope.validate().is_err());
        scope.fields.clear();
        scope.dataset = DatasetKey::Csv {
            id: "../other".into(),
        };
        assert!(scope.validate().is_err());
        assert!(CsvUploadRequest::new(
            "Synthetic".into(),
            "a".repeat(64),
            MAX_ANALYSIS_CSV_BYTES + 1,
            CsvDelimiter::Auto,
        )
        .is_err());
    }

    #[test]
    fn legacy_findings_preserve_explicit_unknown_provenance_and_bound_provenance_round_trips() {
        let legacy = serde_json::json!({
            "stage": "analyze",
            "title": "Legacy finding",
            "detail": "Computed before provenance binding.",
            "method": "Legacy reducer v1",
            "verification": "verified",
            "evidence": ["row-1", "row-2"]
        });
        let decoded: Finding = serde_json::from_value(legacy.clone()).unwrap();
        assert!(decoded.provenance.is_none());
        assert_eq!(serde_json::to_value(&decoded).unwrap(), legacy);

        let fallback = decoded.resolved_provenance();
        assert_eq!(fallback.owner, UNKNOWN_PROVENANCE);
        assert_eq!(fallback.revision, UNKNOWN_PROVENANCE);
        assert_eq!(fallback.method, "Legacy reducer v1");
        assert!(fallback.roles.is_empty());
        assert_eq!(fallback.evidence_ids, ["row-1", "row-2"]);
        assert_eq!(fallback.producer, FindingProducer::Unknown);

        let partial: FindingProvenance = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(partial.owner, UNKNOWN_PROVENANCE);
        assert_eq!(partial.revision, UNKNOWN_PROVENANCE);
        assert_eq!(partial.method, UNKNOWN_PROVENANCE);
        assert_eq!(partial.producer, FindingProducer::Unknown);

        let bound = FindingProvenance::new(
            "ws-owner-1".to_owned(),
            "rev-immutable-1".to_owned(),
            "Weekly change v1".to_owned(),
            vec![
                FindingRole::new("order".to_owned(), "event_time".to_owned()),
                FindingRole::new("group".to_owned(), "region".to_owned()),
                FindingRole::new("target".to_owned(), "delivery_minutes".to_owned()),
            ],
            Some(AnalysisCoverage::new(
                CoverageMethod::FullScan,
                48_000,
                Some(48_000),
            )),
            vec!["row-1".to_owned(), "row-2".to_owned()],
            FindingProducer::NeuralPolicy {
                model: Some("deep-sets-sample-v1:test".to_owned()),
            },
        );
        let with_bound = decoded.with_provenance(bound.clone());
        let encoded = serde_json::to_value(&with_bound).unwrap();
        let reparsed: Finding = serde_json::from_value(encoded).unwrap();
        assert_eq!(reparsed.provenance.as_ref(), Some(&bound));
        assert_eq!(reparsed.resolved_provenance(), bound);
    }

    #[test]
    fn evidence_unavailable_status_round_trips_without_substitution() {
        let resolution = EvidenceResolution::unavailable(
            EvidenceUnavailableReason::SourceExpiredOrRemoved,
            "42".to_owned(),
            "rev-expired".to_owned(),
        );
        assert!(resolution.is_unavailable());
        let wire = serde_json::to_value(&resolution).unwrap();
        assert_eq!(wire["status"], "unavailable");
        assert_eq!(wire["reason"], "source_expired_or_removed");
        assert_eq!(
            serde_json::from_value::<EvidenceResolution>(wire).unwrap(),
            resolution
        );

        let response = AnalysisResponse::EvidenceUnavailable {
            reason: EvidenceUnavailableReason::RevisionChanged,
            row_id: "42".to_owned(),
            revision: "rev-old".to_owned(),
        };
        let wire = serde_json::to_value(&response).unwrap();
        assert_eq!(wire["response"], "evidence_unavailable");
        assert_eq!(
            serde_json::from_value::<AnalysisResponse>(wire).unwrap(),
            response
        );
    }
}
