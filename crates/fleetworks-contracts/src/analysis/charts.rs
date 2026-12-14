//! Numeric chart values and their references to the finding's evidence.

use serde::Deserialize;
use serde::Serialize;
use serde_json::Number;

/// The chart selected by the analysis from the shape of its output.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ChartKind {
    Bars,
    Dots,
    Line,
    Points,
    Histogram,
    Paired,
}

/// A compact visualization of a reproducible finding on the run's pinned scope.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ChartData {
    pub kind: ChartKind,
    /// The unit of the quantitative axis, such as records, minutes, or percent.
    pub unit: String,
    /// Label of the ordered axis or the field represented by histogram bins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_label: Option<String>,
    /// In a paired view, the earlier and later period names, in that order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison_labels: Option<[String; 2]>,
    pub marks: Vec<ChartMark>,
}

impl ChartData {
    #[must_use]
    pub fn new(kind: ChartKind, unit: impl Into<String>, marks: Vec<ChartMark>) -> Self {
        Self {
            kind,
            unit: unit.into(),
            x_label: None,
            comparison_labels: None,
            marks,
        }
    }
}

/// An exact plotted value and optional evidence for the same bucket or record.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ChartMark {
    pub label: String,
    pub value: Number,
    /// Bucket index for a line, or the observed coordinate for ordered points.
    /// A missing bucket index breaks a line segment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
    /// Histogram bin boundaries or the lower and upper fences on an outlier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[Number; 2]>,
    /// The earlier value of a pair. The main value represents the later period.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<Number>,
    /// Comparable series or partition, such as validation or holdout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    /// Observations represented by the mark, or the numerator for a rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    /// Eligible observations used to calculate a rate for this mark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub denominator: Option<u64>,
    /// Zero-based row of the associated evidence table, when one is present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table_row: Option<usize>,
    /// Authorized source examples specific to this mark.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
}

impl ChartMark {
    #[must_use]
    pub fn new(label: impl Into<String>, value: Number) -> Self {
        Self {
            label: label.into(),
            value,
            position: None,
            bounds: None,
            comparison: None,
            section: None,
            count: None,
            denominator: None,
            table_row: None,
            evidence: Vec::new(),
        }
    }

    /// Construct a mark when the computed value is finite.
    #[must_use]
    pub fn numeric(label: impl Into<String>, value: f64) -> Option<Self> {
        Some(Self::new(label, Number::from_f64(value)?))
    }
}
