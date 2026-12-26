//! Selection provenance shared by recommendations and saved exploration jobs.

use serde::Deserialize;
use serde::Serialize;

/// Component that produced the selected, validated plan.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SelectionProducer {
    NeuralPolicy,
    DeterministicRule,
    FindingsContinuation,
}

/// Furthest selection stage reached or the reason the neural path stopped.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SelectionStage {
    #[default]
    ProfileIneligible,
    ModelUnavailable,
    NoConfiguration,
    AllPlansRejected,
    NoValidObservation,
    AllScoresBelowThreshold,
    Encoded,
    Selected,
    Error,
}

/// How model activation resolved the requested artifact.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ModelActivationStatus {
    Loaded,
    BundledDefault,
    BundledRecovery,
    Unavailable,
}

/// Activation boundary that rejected a request.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ModelRejection {
    Registry,
    RequestedArtifact,
    BundledArtifact,
}

/// Source of the artifact that the runtime actually loaded.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ModelArtifactSource {
    Bundled,
    Staged,
    RollbackPrevious,
    BundledFallback,
    Unavailable,
}

/// Artifact identities established at activation. Identities contain a schema or
/// an artifact digest and never include a path, raw input, or error text.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ModelActivation {
    pub status: ModelActivationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection: Option<ModelRejection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundled_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_source: Option<ModelArtifactSource>,
}

impl ModelActivation {
    #[must_use]
    pub const fn new(status: ModelActivationStatus) -> Self {
        Self {
            status,
            requested: None,
            rejected: None,
            rejection: None,
            loaded: None,
            bundled_digest: None,
            staged_digest: None,
            loaded_digest: None,
            fallback_digest: None,
            artifact_source: None,
        }
    }
}

/// Counts for the neural path, tied to the receipt's model stage.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SelectionCounts {
    pub configurations: usize,
    pub plans: usize,
    pub observations: usize,
    pub score_calls: usize,
    pub scores: usize,
    pub above_threshold: usize,
}

/// Counts and sample provenance from one neural ranking invocation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SelectionFunnel {
    pub counts: SelectionCounts,
    pub sample_count: usize,
    pub sample_id_scheme: String,
}

impl SelectionFunnel {
    #[must_use]
    pub fn new(counts: SelectionCounts, sample_count: usize, sample_id_scheme: String) -> Self {
        Self {
            counts,
            sample_count,
            sample_id_scheme,
        }
    }
}

/// Bounded provenance for a selected plan. The enclosing plan or exploration
/// pins the profile, source revision, lens, and authorization context.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SelectionReceipt {
    pub schema_version: u8,
    pub producer: SelectionProducer,
    /// Absent when a verified finding chose a continuation before neural ranking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_stage: Option<SelectionStage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelActivation>,
    /// Exact identity of the model that actually ran, even if rules won.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_model: Option<String>,
    /// SHA-256 of the artifact that scored candidates, if recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_model_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_funnel: Option<SelectionFunnel>,
    /// Evidence considered by the selector in the pinned profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<crate::evidence::EvidenceMetadata>,
}

impl SelectionReceipt {
    #[must_use]
    pub const fn new(producer: SelectionProducer) -> Self {
        Self {
            schema_version: 1,
            producer,
            model_stage: None,
            model: None,
            used_model: None,
            used_model_digest: None,
            model_funnel: None,
            evidence: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_receipt_keeps_unknown_artifact_provenance() {
        let serialized = serde_json::json!({
            "schema_version": 1,
            "producer": "neural_policy",
            "model_stage": "selected",
            "model": {
                "status": "loaded",
                "requested": "old-request",
                "loaded": "old-checkpoint"
            },
            "used_model": "old-checkpoint"
        });
        let receipt: SelectionReceipt = serde_json::from_value(serialized.clone()).unwrap();
        assert!(receipt.used_model_digest.is_none());
        let restored = serde_json::to_value(&receipt).unwrap();
        assert_eq!(restored, serialized);
    }
}
