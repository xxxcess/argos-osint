//! Finding provenance and explicit evidence-availability contracts.

use serde::Deserialize;
use serde::Serialize;

use super::AnalysisCoverage;
use super::AnalysisRow;
use super::SelectionProducer;

/// Explicit sentinel for provenance fields absent from legacy receipts.
pub const UNKNOWN_PROVENANCE: &str = "unknown";

fn unknown_provenance() -> String {
    UNKNOWN_PROVENANCE.to_owned()
}

/// Ordered role-to-column binding captured when a finding is produced.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct FindingRole {
    #[serde(default = "unknown_provenance")]
    pub role: String,
    #[serde(default = "unknown_provenance")]
    pub field: String,
}

impl FindingRole {
    #[must_use]
    pub fn new(role: String, field: String) -> Self {
        Self { role, field }
    }
}

/// Component that computed a finding or selected its analysis run.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum FindingProducer {
    #[default]
    Unknown,
    ExplicitRun,
    DeterministicRule {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        policy_version: Option<String>,
    },
    NeuralPolicy {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    FindingsContinuation {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous_job_id: Option<String>,
    },
    /// Locally fitted on this revision. Distinct from a policy that selected a lens.
    NeuralAnalysis {
        model: String,
        sha256: String,
    },
    /// Deterministic calculation in the analysis engine.
    DeterministicAnalysis,
    /// Local all-MiniLM-L6-v2 embeddings scored by cosine similarity.
    MiniLmTextEmbedding,
    /// Directed preview traversal computed by SurrealDB.
    SurrealDbGraph,
}

impl FindingProducer {
    #[must_use]
    pub fn from_selection(
        producer: SelectionProducer,
        model_or_policy: Option<String>,
        previous_job_id: Option<String>,
    ) -> Self {
        match producer {
            SelectionProducer::NeuralPolicy => Self::NeuralPolicy {
                model: model_or_policy,
            },
            SelectionProducer::DeterministicRule => Self::DeterministicRule {
                policy_version: model_or_policy,
            },
            SelectionProducer::FindingsContinuation => {
                Self::FindingsContinuation { previous_job_id }
            }
        }
    }
}

/// Versioned identities for the fitted Oracle computation and its evaluation split.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct OracleEvaluationIdentity {
    /// Identity of the numeric network fit or categorical majority-rule fit.
    pub fit_id: String,
    /// Identity of the actual training, validation, and holdout membership.
    pub split_id: String,
}

impl OracleEvaluationIdentity {
    #[must_use]
    pub fn new(fit_id: String, split_id: String) -> Self {
        Self { fit_id, split_id }
    }
}

/// Durable provenance bound to a finding at save/publication time.
///
/// Legacy receipts lacking provenance fields decode with explicit `unknown`
/// values rather than silently substituting defaults.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct FindingProvenance {
    #[serde(default = "unknown_provenance")]
    pub owner: String,
    #[serde(default = "unknown_provenance")]
    pub revision: String,
    #[serde(default = "unknown_provenance")]
    pub method: String,
    #[serde(default)]
    pub roles: Vec<FindingRole>,
    /// Null when the receipt does not establish the calculation's input coverage.
    #[serde(default)]
    pub coverage: Option<AnalysisCoverage>,
    #[serde(default)]
    pub evidence_ids: Vec<String>,
    #[serde(default)]
    pub producer: FindingProducer,
}

impl FindingProvenance {
    #[must_use]
    pub fn new(
        owner: String,
        revision: String,
        method: String,
        roles: Vec<FindingRole>,
        coverage: Option<AnalysisCoverage>,
        evidence_ids: Vec<String>,
        producer: FindingProducer,
    ) -> Self {
        Self {
            owner,
            revision,
            method,
            roles,
            coverage,
            evidence_ids,
            producer,
        }
    }

    /// Explicit fallback used when reading a legacy receipt without provenance.
    #[must_use]
    pub fn unknown(
        method: String,
        coverage: Option<AnalysisCoverage>,
        evidence_ids: Vec<String>,
    ) -> Self {
        Self {
            owner: unknown_provenance(),
            revision: unknown_provenance(),
            method: if method.trim().is_empty() {
                unknown_provenance()
            } else {
                method
            },
            roles: Vec::new(),
            coverage,
            evidence_ids,
            producer: FindingProducer::Unknown,
        }
    }
}

/// Explicit reason an evidence reference could not be resolved.
/// Never substitutes another source, revision, or owner.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum EvidenceUnavailableReason {
    SourceExpiredOrRemoved,
    RevisionChanged,
    UnauthorizedOrMissing,
    RowMissing,
}

/// Explicit status for resolving a cited evidence row.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum EvidenceResolution {
    Available {
        row: AnalysisRow,
    },
    Unavailable {
        reason: EvidenceUnavailableReason,
        row_id: String,
        revision: String,
    },
}

impl EvidenceResolution {
    #[must_use]
    pub fn available(row: AnalysisRow) -> Self {
        Self::Available { row }
    }

    #[must_use]
    pub fn unavailable(
        reason: EvidenceUnavailableReason,
        row_id: String,
        revision: String,
    ) -> Self {
        Self::Unavailable {
            reason,
            row_id,
            revision,
        }
    }

    #[must_use]
    pub const fn is_unavailable(&self) -> bool {
        matches!(self, Self::Unavailable { .. })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn partial_legacy_provenance_serializes_unknown_fields_explicitly() {
        let provenance: FindingProvenance = serde_json::from_value(json!({
            "owner": "legacy-owner",
            "producer": { "kind": "neural_policy" },
            "evidence_ids": ["row-1"]
        }))
        .unwrap();
        assert_eq!(
            provenance.producer,
            FindingProducer::NeuralPolicy { model: None }
        );
        assert_eq!(
            serde_json::to_value(&provenance).unwrap(),
            json!({
                "owner": "legacy-owner",
                "revision": "unknown",
                "method": "unknown",
                "roles": [],
                "coverage": null,
                "evidence_ids": ["row-1"],
                "producer": { "kind": "neural_policy" }
            })
        );
    }
}
