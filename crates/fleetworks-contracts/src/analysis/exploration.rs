//! Authorized exploration receipts for the Data journey.

use serde::Deserialize;
use serde::Serialize;

use super::AnalysisRun;
use super::Lens;
use super::ProfileColumn;
use super::PublishedProduct;

/// Observed dataset-to-field graph and the rule-based choice used to start a run.
/// The profile contains schema and aggregate counts only.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ExplorationContext {
    pub source_title: String,
    pub profile_job_id: String,
    pub observed_fields: Vec<ProfileColumn>,
    pub rows_profiled: u64,
    pub eligible_lenses: Vec<Lens>,
    pub selection_reason: String,
    pub policy_version: String,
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
            source_title,
            profile_job_id,
            observed_fields,
            rows_profiled,
            eligible_lenses,
            selection_reason,
            policy_version: "rule-based-v1".to_owned(),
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
}
