//! Scoped statistical behavior receipts and independent association checks.

use serde::Deserialize;
use serde::Serialize;

use crate::evidence::EvidenceMetadata;

/// Versioned local intelligence receipt capability.
pub const WATCH_INTELLIGENCE_FEATURE: &str = "watch-intelligence-v1";

/// Measurement availability. A missing source never constitutes a zero.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Coverage {
    Disabled,
    Unsupported,
    Denied,
    #[default]
    NotSampled,
    Interrupted,
    Partial,
    Expired,
    MeasuredZero,
    Present,
}

impl Coverage {
    /// An interval was measured with comparable coverage.
    pub fn is_measured(self) -> bool {
        matches!(self, Self::MeasuredZero | Self::Present)
    }

    /// Status text shared by device intelligence views.
    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Disabled",
            Self::Unsupported => "Unsupported",
            Self::Denied => "Permission denied",
            Self::NotSampled => "Waiting for a sample",
            Self::Interrupted => "Interrupted",
            Self::Partial => "Partial coverage",
            Self::Expired => "Evidence expired",
            Self::MeasuredZero => "Measured zero",
            Self::Present => "Measured",
        }
    }
}

/// Detectors have separate inputs, reference windows and evidence scopes.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Domain {
    Files,
    Network,
}

/// Measurements compared independently against their own reference bands.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Metric {
    RevisionsPerMinute,
    BytesSentPerSecond,
    BytesReceivedPerSecond,
    PacketsPerSecond,
}

impl Metric {
    /// Name and unit of the displayed measurement.
    pub fn label(self) -> &'static str {
        match self {
            Self::RevisionsPerMinute => "File revisions per minute",
            Self::BytesSentPerSecond => "Bytes sent per second",
            Self::BytesReceivedPerSecond => "Bytes received per second",
            Self::PacketsPerSecond => "Packets per second",
        }
    }
}

/// Prior reference band, expressed in the same units as its measurement.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Band {
    pub lower: u64,
    pub center: u64,
    pub upper: u64,
}

/// A measured rate, its numerator, and the reference band when ready.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Measurement {
    pub metric: Metric,
    pub count: u64,
    pub rate: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub band: Option<Band>,
}

/// The baseline used for this comparison, before admitting the current point.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BaselineReceipt {
    /// Separately versioned detector and band definition.
    pub definition: String,
    /// Measured intervals accepted for this scope before the current tick.
    pub prior_intervals: u8,
    pub required_intervals: u8,
    /// Timestamp of the oldest contributing sample.
    pub since_ms: Option<u64>,
    /// The age of the most recent accepted reference interval.
    pub age_ms: Option<u64>,
    /// Recent bounded references. Measured-zero windows need not have rows.
    pub observation_ids: Vec<u64>,
}

/// Statistical comparison outcome. This only describes recorded activity.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BehaviorState {
    Learning,
    WithinBand,
    Elevated,
    DriftReview,
}

impl BehaviorState {
    /// Whether the measurement is a candidate for review.
    pub fn needs_review(self) -> bool {
        matches!(self, Self::Elevated | Self::DriftReview)
    }

    /// Label the observed comparison and any baseline restriction.
    pub fn label(self) -> &'static str {
        match self {
            Self::Learning => "Learning the baseline",
            Self::WithinBand => "Within the observed band",
            Self::Elevated => "Above the observed band",
            Self::DriftReview => "Baseline needs review",
        }
    }
}

/// Detection output scoped to one selected root or one interface context.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BehaviorReceipt {
    pub domain: Domain,
    /// Opaque within the registered session epoch.
    pub subject_id: String,
    pub label: String,
    pub from_ms: u64,
    pub through_ms: u64,
    pub state: BehaviorState,
    pub measurements: Vec<Measurement>,
    pub baseline: BaselineReceipt,
    /// Retained observations from this interval, independently selectable.
    pub observation_ids: Vec<u64>,
    pub metadata: EvidenceMetadata,
}

/// Provisional relationship class supported by the recorded coverage.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CorrelationClass {
    Routine,
    FileOnly,
    NetworkOnly,
    Independent,
    Linked,
    Uncertain,
}

/// Why cross-domain resolution stopped or accepted the measured comparison.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CorrelationReason {
    MissingStreams,
    MissingFileCoverage,
    MissingNetworkCoverage,
    InsufficientBaseline,
    NoSharedAttribution,
    MeasuredDomains,
    SharedAttribution,
}

impl CorrelationReason {
    /// Describe the recorded result in the evidence view.
    pub fn label(self) -> &'static str {
        match self {
            Self::MissingStreams => "Comparable file and network measurements are unavailable",
            Self::MissingFileCoverage => "Comparable file measurements are unavailable",
            Self::MissingNetworkCoverage => "Comparable network measurements are unavailable",
            Self::InsufficientBaseline => "The comparison needs more baseline coverage",
            Self::NoSharedAttribution => "Unresolved association · shared attribution unavailable",
            Self::MeasuredDomains => "Compared measurable activity in both domains",
            Self::SharedAttribution => "Observed shared attribution within the evidence window",
        }
    }
}

/// Cross-domain result with the exact evidence selection and its limits.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CorrelationReceipt {
    pub class: CorrelationClass,
    pub reason: CorrelationReason,
    pub file_observation_ids: Vec<u64>,
    pub network_observation_ids: Vec<u64>,
    pub metadata: EvidenceMetadata,
}

/// Available intelligence for a bounded local sampler tick.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct IntelligenceFrame {
    pub epoch: u64,
    pub file_coverage: Coverage,
    pub network_coverage: Coverage,
    pub behavior: Vec<BehaviorReceipt>,
    pub correlation: CorrelationReceipt,
}
