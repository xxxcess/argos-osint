//! Read-only rechecks of retained correlation evidence.

use serde::Deserialize;
use serde::Serialize;

use crate::evidence::EvidenceMetadata;

/// The original assessment stays on the observation. The recheck records
/// present-day access to the proof under its original time and arrival cutoff.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CorrelationRecheck {
    pub observation_id: u64,
    pub checked_at_ms: u64,
    pub file_observation_ids: Vec<u64>,
    pub network_observation_ids: Vec<u64>,
    pub metadata: EvidenceMetadata,
}
