//! Authorized exploration receipts for the Data journey.

use serde::Deserialize;
use serde::Serialize;

use super::AnalysisRun;
use super::ExplorationRoadmap;
use super::Lens;
use super::ProfileColumn;
use super::PublishedProduct;
use super::RunStatus;
use super::SelectionReceipt;
use super::Stage;
use super::StageStatus;

/// Counts in eight equal-width, left-closed, right-open numeric bins.
/// Field indexes refer to the same revision's observed_fields.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FieldHistogram {
    pub field: usize,
    pub edges: Vec<String>,
    pub counts: Vec<u64>,
}

/// Co-occurrence counts for numeric values on the same row. The cell at
/// y_bin * 8 + x_bin uses the corresponding FieldHistogram edges on each axis.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PairGrid {
    pub x: usize,
    pub y: usize,
    pub counts: Vec<u64>,
}

/// Observed dataset-to-field graph and the policy choice used to start a run.
/// The profile contains schema and aggregate counts only.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ExplorationContext {
    /// Bounded admission at selection time. Absent for older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<crate::adaptive::Admission>,
    pub source_title: String,
    pub profile_job_id: String,
    pub observed_fields: Vec<ProfileColumn>,
    pub rows_profiled: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub histograms: Vec<FieldHistogram>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scatter: Vec<PairGrid>,
    /// Lenses available when this run was selected, including the selected lens.
    /// A successor drops the previous lens from this list.
    pub eligible_lenses: Vec<Lens>,
    pub selection_reason: String,
    pub policy_version: String,
    /// Run that this selection followed, when a verified run was advanced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_job_id: Option<String>,
    /// Exact selector provenance when recorded during admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_receipt: Option<SelectionReceipt>,
    /// Saved for runs admitted by the roadmap-aware companion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roadmap: Option<ExplorationRoadmap>,
}

impl ExplorationContext {
    #[must_use]
    pub fn new(
        source_title: String,
        profile_job_id: String,
        observed_fields: Vec<ProfileColumn>,
        rows_profiled: u64,
        eligible_lenses: Vec<Lens>,
        selection_reason: String,
    ) -> Self {
        Self {
            admission: None,
            source_title,
            profile_job_id,
            observed_fields,
            rows_profiled,
            histograms: Vec::new(),
            scatter: Vec::new(),
            eligible_lenses,
            selection_reason,
            policy_version: "rule-based-v1".to_owned(),
            previous_job_id: None,
            selection_receipt: None,
            roadmap: None,
        }
    }
}

/// An exact Jobs snapshot with the initial graph and fenced publication.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AnalysisExploration {
    pub run: AnalysisRun,
    pub context: ExplorationContext,
    /// Present only after the verified result and Jobs completion commit together.
    pub publication: Option<PublishedProduct>,
}

impl AnalysisExploration {
    #[must_use]
    pub fn new(run: AnalysisRun, context: ExplorationContext) -> Self {
        Self {
            run,
            context,
            publication: None,
        }
    }

    /// Whether this run has a fenced publication and leaves another eligible lens.
    #[must_use]
    pub fn can_advance(&self) -> bool {
        self.run.status == RunStatus::Completed
            && self.publication.as_ref().is_some_and(|publication| {
                publication.job_id == self.run.job_id && publication.lens == self.run.lens
            })
            && [Stage::Verify, Stage::Publish].into_iter().all(|stage| {
                self.run.receipts.iter().any(|receipt| {
                    receipt.stage == stage && receipt.status == StageStatus::Complete
                })
            })
            && self
                .context
                .eligible_lenses
                .iter()
                .any(|lens| *lens != self.run.lens)
    }

    /// Explain a terminal run that cannot start another exploration stage.
    #[must_use]
    pub fn stop_reason(&self) -> Option<&'static str> {
        match self.run.status {
            RunStatus::Cancelled => Some("Exploration cancelled."),
            RunStatus::Failed
                if self.run.receipts.iter().any(|receipt| {
                    receipt.stage == Stage::Analyze && receipt.status == StageStatus::Skipped
                }) =>
            {
                Some("This lens produced no supported finding.")
            }
            RunStatus::Failed => Some("The run failed. Open its stage receipts for details."),
            RunStatus::Completed if self.publication.is_none() => {
                Some("No verified publication was saved for this run.")
            }
            RunStatus::Completed if !self.can_advance() => {
                Some("No unused compatible lenses remain for this revision.")
            }
            _ => None,
        }
    }
}
