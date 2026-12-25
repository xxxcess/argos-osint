//! A bounded exploration decision and relationship candidates on a pinned profile.

use serde::Deserialize;
use serde::Serialize;

use super::validate_build_registration;
use super::validate_identifier;
use super::validate_profile_scope;
use super::validate_request_id;
use super::AnalysisContractError;
use super::AnalysisScope;
use super::Lens;
use super::ProductBuildCoverage;
use super::StageReceipt;

/// Roadmap-aware variants of the existing authorized exploration reads.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "lookup", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum ExplorationRoadmapRequest {
    Job {
        job_id: String,
    },
    Latest {
        scope: AnalysisScope,
    },
    Status {
        request_id: String,
        registration_id: String,
    },
}

impl ExplorationRoadmapRequest {
    pub(super) fn validate(&self) -> Result<(), AnalysisContractError> {
        match self {
            Self::Job { job_id } => validate_identifier(job_id),
            Self::Latest { scope } => validate_profile_scope(scope),
            Self::Status {
                request_id,
                registration_id,
            } => {
                validate_build_registration(registration_id)?;
                validate_request_id(request_id)
            }
        }
    }
}

/// Field indexes into the containing exploration's `observed_fields`.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExplorationFieldRoles {
    pub fields: Vec<usize>,
    pub group: Option<usize>,
    pub order: Option<usize>,
    pub target: Option<usize>,
}

/// An admitted proposal. Choice and execution still pass through Jobs.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExplorationCandidate {
    pub lens: Lens,
    pub roles: ExplorationFieldRoles,
    pub reason: String,
    pub coverage: ProductBuildCoverage,
    /// One unit reserves one lens in the journey. Coverage records the scan bounds separately.
    pub lens_cost: u8,
}

/// The independent verifier receipt from an authorized predecessor.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PreviousExplorationVerification {
    pub job_id: String,
    pub lens: Lens,
    pub receipt: StageReceipt,
}

/// Comparison statistic and interpretation tied to the actual kind of profile evidence.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum FieldRelationshipSupport {
    /// Pearson correlation of the centers of equal-width bins, in thousandths.
    NumericAssociation { binned_pearson_milli: i16 },
    /// Repeated co-membership in bounded value blocks from the same sample.
    RepeatedLinkCandidate {
        corroborated_rows: u64,
        independent_blocks: u64,
        conflicting_rows: u64,
    },
}

/// A measured profile comparison or a link candidate. Identity and causality
/// require separate evidence. Neither kind is an independently verified claim.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FieldRelationship {
    pub fields: [usize; 2],
    pub support: FieldRelationshipSupport,
    pub jointly_usable_rows: u64,
    pub examined_rows: u64,
    pub source_rows: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<crate::evidence::EvidenceMetadata>,
}

/// A decision snapshot stored with the admitted Jobs run, independent of its result.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExplorationRoadmap {
    pub selected: ExplorationCandidate,
    pub alternatives: Vec<ExplorationCandidate>,
    pub remaining_lenses: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_verification: Option<PreviousExplorationVerification>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relationships: Vec<FieldRelationship>,
}
