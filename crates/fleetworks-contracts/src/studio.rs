//! Registered Studio investigations and finding review, version 1.

use serde::Deserialize;
use serde::Serialize;

use crate::analysis::AnalysisScope;
use crate::analysis::DatasetKey;

/// Negotiated support for personal investigations and finding review.
pub const CAPABILITY: &str = "studio.cases.v1";
/// Negotiated support for paging currently authorized reviewed findings.
pub const REVIEW_LIST_CAPABILITY: &str = "studio.reviews.v1";
/// Adds reopened dispositions and the number of reviewable findings per run.
pub const REVIEW_PROGRESS_CAPABILITY: &str = "studio.reviews.v2";
/// Typed Studio endpoint in the HTTP and IPC transports.
pub const STUDIO_PATH: &str = "/api/v1/workstation/studio";
/// Current investigation record schema.
pub const SCHEMA_VERSION: u16 = 1;
/// Maximum cases returned in one list request.
pub const MAX_PAGE_SIZE: u16 = 24;
/// Maximum ordered sources in an investigation.
pub const MAX_MEMBERS: usize = 32;

/// Exact finding identity. Continuing a run does not transfer review disposition.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct FindingRef {
    pub dataset: DatasetKey,
    pub revision: String,
    pub job_id: String,
    pub finding_id: String,
}

impl FindingRef {
    /// Pin a unique finding inside its originating job and source revision.
    #[must_use]
    pub fn new(dataset: DatasetKey, revision: String, job_id: String, finding_id: String) -> Self {
        Self {
            dataset,
            revision,
            job_id,
            finding_id,
        }
    }
}

/// Source identities are resolved again every time a case is opened.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum Source {
    Dataset {
        dataset: DatasetKey,
        revision: String,
    },
    Run {
        dataset: DatasetKey,
        revision: String,
        job_id: String,
    },
    Finding(FindingRef),
    Observation {
        observation_id: u64,
    },
    Actor {
        actor_id: String,
    },
}

impl Source {
    fn valid(&self) -> bool {
        match self {
            Self::Dataset { dataset, revision } => valid_scope(dataset, revision),
            Self::Run {
                dataset,
                revision,
                job_id,
            } => valid_scope(dataset, revision) && valid_text(job_id, 256),
            Self::Finding(finding) => {
                valid_scope(&finding.dataset, &finding.revision)
                    && valid_text(&finding.job_id, 256)
                    && valid_text(&finding.finding_id, 256)
            }
            Self::Observation { observation_id } => (1..=i64::MAX as u64).contains(observation_id),
            Self::Actor { actor_id } => valid_text(actor_id, 256),
        }
    }
}

/// Explicit changes to a case at a known revision.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum CaseChange {
    Rename { title: String },
    Archive,
    Restore,
    Add { source: Source },
    Remove { member_id: String },
    Move { member_id: String, position: u16 },
}

/// Studio operations for one registered workstation. Request IDs belong to writes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum StudioRequest {
    List {
        after: Option<String>,
        limit: u16,
    },
    Get {
        case_id: String,
    },
    Create {
        request_id: String,
        title: String,
        source: Source,
    },
    Update {
        request_id: String,
        case_id: String,
        expected_revision: u64,
        change: CaseChange,
    },
    GetReview {
        finding: FindingRef,
    },
    ListReviewProgress {
        after: Option<String>,
        limit: u16,
    },
    ListReviews {
        after: Option<String>,
        limit: u16,
    },
    SetReview {
        request_id: String,
        finding: FindingRef,
        expected_revision: u64,
        reviewed: bool,
    },
}

impl StudioRequest {
    /// Returns whether the request changes durable state.
    #[must_use]
    pub fn is_write(&self) -> bool {
        matches!(
            self,
            Self::Create { .. } | Self::Update { .. } | Self::SetReview { .. }
        )
    }

    /// Check limits and identity syntax before resolving authorization.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        match self {
            Self::List { after, limit }
            | Self::ListReviews { after, limit }
            | Self::ListReviewProgress { after, limit } => {
                (1..=MAX_PAGE_SIZE).contains(limit) && after.as_deref().is_none_or(valid_id)
            }
            Self::Get { case_id } => valid_id(case_id),
            Self::Create {
                request_id,
                title,
                source,
            } => valid_id(request_id) && valid_text(title, 160) && source.valid(),
            Self::Update {
                request_id,
                case_id,
                expected_revision,
                change,
            } => {
                valid_id(request_id)
                    && valid_id(case_id)
                    && *expected_revision > 0
                    && match change {
                        CaseChange::Rename { title } => valid_text(title, 160),
                        CaseChange::Archive | CaseChange::Restore => true,
                        CaseChange::Add { source } => source.valid(),
                        CaseChange::Remove { member_id } => valid_id(member_id),
                        CaseChange::Move {
                            member_id,
                            position,
                        } => valid_id(member_id) && usize::from(*position) < MAX_MEMBERS,
                    }
            }
            Self::GetReview { finding } => Source::Finding(finding.clone()).valid(),
            Self::SetReview {
                request_id,
                finding,
                ..
            } => valid_id(request_id) && Source::Finding(finding.clone()).valid(),
        }
    }
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn valid_text(text: &str, max_bytes: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max_bytes && !text.chars().any(char::is_control)
}

fn valid_scope(dataset: &DatasetKey, revision: &str) -> bool {
    AnalysisScope::new(dataset.clone(), revision.to_owned())
        .validate()
        .is_ok()
}

/// A retained member can survive withdrawal of its underlying source.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Availability {
    Available,
    Unavailable,
    Expired,
}

/// Ordered presentation of a case member. Hidden source identities are excluded.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Member {
    pub id: String,
    pub source: Option<Source>,
    pub availability: Availability,
    pub label: Option<String>,
    /// UTC epoch milliseconds from the linked source. Findings and runs use their
    /// run submission time, while Vigil uses the observation timestamp.
    /// This wall-clock reading does not establish ordering across sources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at_ms: Option<u64>,
}

impl Member {
    /// Project one source using its fresh authorization and availability.
    #[must_use]
    pub fn new(
        id: String,
        source: Source,
        availability: Availability,
        label: Option<String>,
    ) -> Self {
        Self {
            id,
            source: (availability == Availability::Available).then_some(source),
            availability,
            label: if availability == Availability::Available {
                label
            } else {
                None
            },
            recorded_at_ms: None,
        }
    }

    /// Attach a fresh timestamp when the source is currently available.
    #[must_use]
    pub fn with_recorded_at_ms(mut self, recorded_at_ms: Option<u64>) -> Self {
        if self.availability == Availability::Available {
            self.recorded_at_ms = recorded_at_ms;
        }
        self
    }
}

/// A durable personal investigation with its current resolved member presentation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Case {
    pub id: String,
    pub schema_version: u16,
    pub revision: u64,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    pub archived: bool,
    pub members: Vec<Member>,
}

impl Case {
    /// Construct case metadata for a new or decoded stored record.
    #[must_use]
    pub fn new(id: String, title: String, created_at: String) -> Self {
        Self {
            id,
            schema_version: SCHEMA_VERSION,
            revision: 1,
            title,
            updated_at: created_at.clone(),
            created_at,
            archived: false,
            members: Vec::new(),
        }
    }
}

/// A bounded list of case metadata. Fetch a case to resolve its member sources.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct CasePage {
    pub cases: Vec<Case>,
    pub next_cursor: Option<String>,
}

impl CasePage {
    /// Construct a page of authoritative case metadata.
    #[must_use]
    pub fn new(cases: Vec<Case>, next_cursor: Option<String>) -> Self {
        Self { cases, next_cursor }
    }
}

/// Human review state independent from verification and publication.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Review {
    pub finding: FindingRef,
    pub reviewed: bool,
    /// Revision zero means no human disposition has been recorded.
    pub revision: u64,
    pub updated_at: Option<String>,
    pub reviewer: Option<String>,
}

impl Review {
    /// Represent an authorized finding with no recorded human review yet.
    #[must_use]
    pub fn new(finding: FindingRef) -> Self {
        Self {
            finding,
            reviewed: false,
            revision: 0,
            updated_at: None,
            reviewer: None,
        }
    }
}

/// A currently authorized review and its freshly resolved finding title.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ReviewSummary {
    /// Available only on v2 pages, after resolving the exact run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewable: Option<usize>,
    pub review: Review,
    pub title: String,
}

impl ReviewSummary {
    /// Pair the durable disposition with a title resolved through current source access.
    #[must_use]
    pub fn new(review: Review, title: String) -> Self {
        Self {
            review,
            title,
            reviewable: None,
        }
    }
}

/// A bounded page of recorded dispositions. Expired or denied sources can shorten a page.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ReviewPage {
    pub reviews: Vec<ReviewSummary>,
    pub next_cursor: Option<String>,
}

impl ReviewPage {
    /// Construct a page with its continuation into the current registered owner's inventory.
    #[must_use]
    pub fn new(reviews: Vec<ReviewSummary>, next_cursor: Option<String>) -> Self {
        Self {
            reviews,
            next_cursor,
        }
    }
}

/// Result of one typed Studio operation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
#[non_exhaustive]
pub enum StudioResponse {
    Cases(CasePage),
    Case(Case),
    Review(Review),
    Reviews(ReviewPage),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_payload_preserves_exact_source_and_bounds() {
        let finding = FindingRef::new(
            DatasetKey::Actors,
            "revision-one".into(),
            "run-one".into(),
            "finding-one".into(),
        );
        let request = StudioRequest::Create {
            request_id: "create-1".into(),
            title: "Analyze this finding".into(),
            source: Source::Finding(finding),
        };
        assert!(request.is_valid());
        let encoded = serde_json::to_value(&request).unwrap();
        assert_eq!(encoded["source"]["job_id"], "run-one");
        assert_eq!(encoded["source"]["revision"], "revision-one");
        assert!(matches!(
            crate::IpcOperation::from_post_bytes(STUDIO_PATH, &serde_json::to_vec(&encoded).unwrap())
                .unwrap(),
            crate::IpcOperation::Studio(ipc) if ipc == request
        ));
        assert_eq!(
            serde_json::from_value::<StudioRequest>(encoded).unwrap(),
            request
        );

        assert!(!StudioRequest::List {
            after: None,
            limit: MAX_PAGE_SIZE + 1
        }
        .is_valid());
        assert!(!StudioRequest::Create {
            request_id: "bad-observation".into(),
            title: "Invalid observation".into(),
            source: Source::Observation { observation_id: 0 },
        }
        .is_valid());
    }

    #[test]
    fn investigations_can_start_from_exact_actor_and_observation_ids() {
        for source in [
            Source::Observation { observation_id: 3 },
            Source::Actor {
                actor_id: "actor-7".into(),
            },
        ] {
            let request = StudioRequest::Create {
                request_id: "create-case".into(),
                title: "Evidence review".into(),
                source,
            };
            assert!(request.is_valid());
            let encoded = serde_json::to_vec(&request).unwrap();
            assert_eq!(
                serde_json::from_slice::<StudioRequest>(&encoded).unwrap(),
                request
            );
        }
    }

    #[test]
    fn expired_member_omits_retained_source_identity_and_cached_label() {
        let member = Member::new(
            "member-id".into(),
            Source::Observation { observation_id: 31 },
            Availability::Expired,
            Some("revoked label".into()),
        )
        .with_recorded_at_ms(Some(1_800_000_000_000));
        let encoded = serde_json::to_string(&member).unwrap();
        assert!(!encoded.contains("observation_id"));
        assert!(!encoded.contains("recorded_at_ms"));
        assert!(!encoded.contains("revoked label"));
        assert_eq!(member.availability, Availability::Expired);
    }

    #[test]
    fn retained_member_keeps_observation_id_separate_from_optional_wall_clock() {
        let member = Member::new(
            "member-id".into(),
            Source::Observation { observation_id: 31 },
            Availability::Available,
            Some("Retained observation".into()),
        )
        .with_recorded_at_ms(Some(1_800_000_000_000));
        let mut encoded = serde_json::to_value(&member).unwrap();
        assert_eq!(encoded["source"]["observation_id"], 31);
        assert_eq!(encoded["recorded_at_ms"], 1_800_000_000_000u64);
        encoded.as_object_mut().unwrap().remove("recorded_at_ms");
        let from_older_projection: Member = serde_json::from_value(encoded).unwrap();
        assert_eq!(from_older_projection.source, member.source);
        assert_eq!(from_older_projection.recorded_at_ms, None);
    }
}
