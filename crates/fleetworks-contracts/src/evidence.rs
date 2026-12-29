//! Shared provenance for datasets and device observations. Each product owns
//! its subject, revision or epoch, and evidence references.

use serde::Deserialize;
use serde::Serialize;

/// Latest version of the common evidence metadata.
pub const EVIDENCE_METADATA_VERSION: u16 = 1;

/// Last event time and arrival order visible to the producer.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct EvidenceCutoff {
    pub event_time_ms: u64,
    pub arrival_id: u64,
}

impl EvidenceCutoff {
    pub fn new(event_time_ms: u64, arrival_id: u64) -> Self {
        Self {
            event_time_ms,
            arrival_id,
        }
    }
}

/// Counts in the producer's own bounded evidence window.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct EvidenceCoverage {
    pub considered: u32,
    pub omitted: u32,
    pub expired: u32,
    pub gaps: u32,
}

impl EvidenceCoverage {
    pub fn new(considered: u32, omitted: u32, expired: u32, gaps: u32) -> Self {
        Self {
            considered,
            omitted,
            expired,
            gaps,
        }
    }
}

/// What actually produced an output, independently of artifacts in inventory.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum EvidenceProducer {
    Deterministic,
    Statistical,
    Model,
}

/// Outcome of checking the output against authorized source evidence.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum VerificationState {
    NotEvaluated,
    Verified,
    Unresolved,
    Rejected,
}

/// A measured Studio comparison. Only lens identifiers and numeric scores
/// cross this boundary. The scores are logits rounded to millionths.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum LensComparison {
    /// Two admitted proposals, possibly with different settings for one lens.
    Scored {
        selected: crate::analysis::Lens,
        rival: crate::analysis::Lens,
        logits_micros: [i64; 2],
    },
    /// One admitted proposal or the best rejected score against its own cutoff.
    Threshold {
        candidate: crate::analysis::Lens,
        logit_micros: i64,
        cutoff_micros: i64,
    },
    /// The first validated rule plan immediately before a finding was applied.
    Finding { first_rule: crate::analysis::Lens },
}

/// Common metadata. Keep the surrounding receipt optional on legacy records.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[non_exhaustive]
pub struct EvidenceMetadata {
    pub version: u16,
    pub schema: String,
    pub producer: EvidenceProducer,
    pub cutoff: EvidenceCutoff,
    pub coverage: EvidenceCoverage,
    pub verification: VerificationState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<String>,
    /// Optional bounded selection evidence. Older readers ignore this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens_comparison: Option<Box<LensComparison>>,
}

impl EvidenceMetadata {
    pub fn new(
        schema: impl Into<String>,
        producer: EvidenceProducer,
        cutoff: EvidenceCutoff,
        coverage: EvidenceCoverage,
    ) -> Self {
        Self {
            version: EVIDENCE_METADATA_VERSION,
            schema: schema.into(),
            producer,
            cutoff,
            coverage,
            verification: VerificationState::NotEvaluated,
            verification_reason: None,
            model: None,
            artifact_sha256: None,
            calibration: None,
            lens_comparison: None,
        }
    }

    #[must_use]
    pub fn with_verification(
        mut self,
        state: VerificationState,
        reason: impl Into<String>,
    ) -> Self {
        self.verification = state;
        self.verification_reason = Some(reason.into());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_receipt_round_trips_without_claiming_inference() {
        let receipt = EvidenceMetadata::new(
            "source-check-v1",
            EvidenceProducer::Deterministic,
            EvidenceCutoff::new(1000, 2),
            EvidenceCoverage::new(1, 0, 0, 0),
        )
        .with_verification(VerificationState::Unresolved, "Attribution is unavailable");
        let wire = serde_json::to_value(&receipt).unwrap();
        assert!(wire.get("model").is_none());
        assert!(wire.get("lens_comparison").is_none());
        assert!(wire.get("artifact_sha256").is_none());
        assert!(wire.get("calibration").is_none());
        assert_eq!(
            serde_json::from_value::<EvidenceMetadata>(wire).unwrap(),
            receipt
        );
    }
}
