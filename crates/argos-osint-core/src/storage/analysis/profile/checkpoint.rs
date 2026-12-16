//! Shared by the Embedded profiler and the offline sample-policy trainer.
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::DatasetRef;
use serde::Deserialize;
use serde::Serialize;

use super::eligibility::ColumnFacts;
use super::recommendation::JointSample;

#[path = "distributions.rs"]
mod distributions;

pub(super) const POLICY_VERSION: &str = "dataset-profile-v2";

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Checkpoint {
    #[serde(
        default,
        skip_serializing_if = "fleetworks_contracts::analysis::StudioDecoding::is_baseline"
    )]
    pub(super) decoding: fleetworks_contracts::analysis::StudioDecoding,
    pub(super) scope: AnalysisScope,
    pub(super) job_id: String,
    pub(super) rows_profiled: u64,
    pub(super) total_rows: Option<u64>,
    pub(super) stored_value_bytes: u64,
    pub(super) columns: Vec<ColumnFacts>,
    #[serde(default)]
    pub(super) joint_sample: JointSample,
    // A pre-summary checkpoint must not publish aggregates over only a suffix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) distributions: Option<distributions::Distributions>,
    pub(super) next_cursor: Option<String>,
}

impl Checkpoint {
    pub(super) fn new(scope: AnalysisScope, dataset: &DatasetRef, job_id: String) -> Self {
        Self {
            scope,
            job_id,
            decoding: crate::analysis::decoding(),
            rows_profiled: 0,
            total_rows: dataset.row_count,
            stored_value_bytes: 0,
            columns: dataset
                .fields
                .iter()
                .cloned()
                .map(ColumnFacts::new)
                .collect(),
            joint_sample: JointSample::default(),
            distributions: Some(distributions::Distributions::default()),
            next_cursor: None,
        }
    }
}
