//! Candidate discovery on the existing bounded joint sample. Headers are not
//! evidence. Only the subsequent analysis can establish actual record matches.
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use fleetworks_contracts::analysis::FieldRelationship;
use fleetworks_contracts::analysis::FieldRelationshipSupport;
use serde::Serialize;

use super::covers;
use super::Checkpoint;
use super::SAMPLE_ROWS;

const MIN_BLOCKS: usize = 2;
const MAX_BLOCK: usize = 24;

/// Policy controlling how conflicting multi-label identity pairs (e.g. a code
/// like `KOR / 410` spanning multiple country labels) are handled.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ConflictPolicy {
    /// Admit the pair with mandatory conflict disclosure metadata.
    #[default]
    Disclose,
    /// Refuse to admit the pair if any value spans multiple labels without explicit resolution.
    RefuseUndisclosed,
}

/// Summary of conflicting multi-label mappings observed in the bounded sample.
/// Contains only counts — never raw cell text.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub(crate) struct PairConflictDisclosure {
    pub(super) left_multi_label_values: usize,
    pub(super) right_multi_label_values: usize,
    pub(super) conflicting_rows: usize,
}

impl PairConflictDisclosure {
    #[must_use]
    pub(super) fn has_conflicts(self) -> bool {
        self.left_multi_label_values > 0 || self.right_multi_label_values > 0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(super) struct DisclosedPairConflict {
    pub(super) fields: [usize; 2],
    pub(super) disclosure: PairConflictDisclosure,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct RankedPair {
    pub(super) fields: [usize; 2],
    pub(super) disclosure: PairConflictDisclosure,
}

#[derive(Default, Serialize)]
pub(crate) struct Diagnostics {
    available: bool,
    fields_considered: usize,
    fields_admitted: usize,
    field_rejections: BTreeMap<FieldRejection, usize>,
    pairs_considered: usize,
    pairs_admitted: usize,
    #[serde(skip)]
    pub(super) alternatives: Vec<[usize; 2]>,
    pair_rejections: BTreeMap<PairRejection, usize>,
    examples: Vec<RejectedPair>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) conflict_disclosures: Vec<DisclosedPairConflict>,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
enum FieldRejection {
    InvalidCounts,
    ProcessMetadata,
    Coverage,
    Temporal,
    NonIntegerNumeric,
    NoComparableBlock,
    Cardinality,
    UnclassifiedSample,
    InsufficientRecurringSampleBlocks,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
enum PairRejection {
    BothInteger,
    Coverage,
    NearCopy,
    InsufficientIndependentBlocks,
    DirectionalInconsistency,
    Nesting,
    IntegerAgreement,
    InsufficientLift,
    UndisclosedIdentityConflict,
}

#[derive(Serialize)]
struct RejectedPair {
    fields: [usize; 2],
    reason: PairRejection,
}

struct Field {
    index: usize,
    integer: bool,
    mean_width: u64,
    distinct: usize,
    values: Vec<Option<u32>>,
    // For each row in a reviewable block, point to its first representative.
    blocks: Vec<Option<usize>>,
    comparisons: usize,
    sizes: Vec<usize>,
}

impl Field {
    fn read(profile: &Checkpoint, index: usize) -> Result<Self, FieldRejection> {
        let field = &profile.columns[index];
        let stats = &field.column;
        let present = profile
            .rows_profiled
            .checked_sub(stats.missing)
            .ok_or(FieldRejection::InvalidCounts)?;
        let integer = field.integer_values == present;
        // Process metadata can partition records exactly like an entity. A
        // known batch or release is context, not independent identity evidence.
        // Keep these fields available for a directed review.
        if field.named(&["batch", "lot", "version", "release"]) {
            return Err(FieldRejection::ProcessMetadata);
        }
        if !covers(present, profile.rows_profiled) {
            return Err(FieldRejection::Coverage);
        }
        if stats.temporal != 0 {
            return Err(FieldRejection::Temporal);
        }
        if stats.numeric != 0 && !integer {
            return Err(FieldRejection::NonIntegerNumeric);
        }
        if !field.comparable_block() {
            return Err(FieldRejection::NoComparableBlock);
        }
        if stats.distinct_at_least < profile.rows_profiled.div_ceil(12).clamp(3, 8) {
            return Err(FieldRejection::Cardinality);
        }

        let mut groups = BTreeMap::<u32, Vec<usize>>::new();
        let mut values = Vec::with_capacity(profile.joint_sample.0.len());
        for (i, row) in profile.joint_sample.0.values().enumerate() {
            let value = if row.has_link_value(index) {
                Some(
                    *row.fingerprints
                        .get(index)
                        .ok_or(FieldRejection::UnclassifiedSample)?,
                )
            } else {
                None
            };
            if let Some(v) = value {
                groups.entry(v).or_default().push(i);
            }
            values.push(value);
        }
        let mut blocks = vec![None; values.len()];
        let mut comparisons = 0;
        let mut sizes = vec![0; values.len()];
        let mut recurring = 0;
        for group in groups.values() {
            if (2..=MAX_BLOCK).contains(&group.len()) {
                sizes[group[0]] = group.len();
                comparisons += group.len() * (group.len() - 1) / 2;
                recurring += 1;
                for &row in group {
                    blocks[row] = Some(group[0]);
                }
            }
        }
        if recurring < MIN_BLOCKS {
            return Err(FieldRejection::InsufficientRecurringSampleBlocks);
        }
        Ok(Self {
            index,
            integer,
            distinct: groups.len(),
            mean_width: field.value_bytes.saturating_mul(100) / present.max(1),
            values,
            blocks,
            comparisons,
            sizes,
        })
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
struct Evidence {
    corroborated_rows: usize,
    independent_blocks: usize,
    // Prefer the pair with fewer unmatched same-value comparisons.
    conflicts: Reverse<usize>,
    populated: usize,
    // If several fields induce the same partition, use value lengths before names.
    width_difference: Reverse<u64>,
}

fn evidence(a: &Field, b: &Field) -> Result<Evidence, PairRejection> {
    if a.integer && b.integer {
        return Err(PairRejection::BothInteger);
    }
    let n = a.values.len();
    let mut populated = 0;
    let mut copies = 0;
    let mut paired = BTreeMap::<(usize, usize), usize>::new();
    for i in 0..n {
        if let (Some(x), Some(y)) = (a.values[i], b.values[i]) {
            populated += 1;
            copies += usize::from(x == y);
            if let (Some(left), Some(right)) = (a.blocks[i], b.blocks[i]) {
                *paired.entry((left, right)).or_default() += 1;
            }
        }
    }
    if !covers(populated as u64, n as u64) {
        return Err(PairRejection::Coverage);
    }
    if copies * 10 >= populated * 9 {
        return Err(PairRejection::NearCopy);
    }

    let mut left = [false; SAMPLE_ROWS];
    let mut right = [false; SAMPLE_ROWS];
    let mut corroborated = 0;
    let mut matched = 0;
    let mut joint_blocks = 0;
    let mut consistent_left = 0;
    let mut consistent_right = 0;
    for ((x, y), count) in paired {
        if count >= 2 {
            joint_blocks += 1;
            consistent_left += usize::from(a.sizes[x] == count);
            consistent_right += usize::from(b.sizes[y] == count);
            left[x] = true;
            right[y] = true;
            corroborated += count;
            matched += count * (count - 1) / 2;
        }
    }
    let distinct = |blocks: [bool; SAMPLE_ROWS]| blocks.into_iter().filter(|&v| v).count();
    let independent = distinct(left).min(distinct(right));
    // Under independent assignments the expected intersection of the two
    // matching-pair sets is |A|*|B| / choose(populated, 2). Require lift
    // over that baseline as well as distinct corroborating values on both sides.
    // Two unrelated partitions of a sequence can share many adjacent
    // rows. Require one side to stay intact across most shared blocks.
    let imbalanced = 2 * a.distinct.max(b.distinct) > 3 * a.distinct.min(b.distinct);
    if independent < MIN_BLOCKS {
        return Err(PairRejection::InsufficientIndependentBlocks);
    }
    if consistent_left.max(consistent_right) * 10 < joint_blocks * 9 {
        return Err(PairRejection::DirectionalInconsistency);
    }
    // Nested batches can track nearly every row but are not corroborating
    // identities. Dense matches need consistent blocks in both directions.
    if (imbalanced || corroborated * 2 > populated)
        && consistent_left.min(consistent_right) * 2 < joint_blocks
    {
        return Err(PairRejection::Nesting);
    }
    if (a.integer || b.integer) && matched * 2 < a.comparisons.max(b.comparisons) {
        return Err(PairRejection::IntegerAgreement);
    }
    if matched * populated * (populated - 1) / 2 <= 3 * a.comparisons * b.comparisons {
        return Err(PairRejection::InsufficientLift);
    }
    Ok(Evidence {
        corroborated_rows: corroborated,
        independent_blocks: independent,
        conflicts: Reverse(a.comparisons + b.comparisons - 2 * matched),
        populated,
        width_difference: Reverse(a.mean_width.abs_diff(b.mean_width)),
    })
}

/// Summarize the same bounded row support used for an admitted link review.
pub(in super::super) fn repeated_field_link(
    profile: &Checkpoint,
    fields: [usize; 2],
) -> Option<FieldRelationship> {
    let [left, right] = fields;
    if left == right
        || left.max(right) >= profile.columns.len()
        || profile.joint_sample.0.len() > SAMPLE_ROWS
        || !profile.joint_sample.classifies_attributes()
    {
        return None;
    }
    let left = Field::read(profile, left).ok()?;
    let right = Field::read(profile, right).ok()?;
    let support = evidence(&left, &right).ok()?;
    let conflict = detect_conflicts_from_values(&left.values, &right.values);
    Some(FieldRelationship {
        fields,
        support: FieldRelationshipSupport::RepeatedLinkCandidate {
            corroborated_rows: support.corroborated_rows as u64,
            independent_blocks: support.independent_blocks as u64,
            conflicting_rows: conflict.conflicting_rows as u64,
        },
        jointly_usable_rows: support.populated as u64,
        examined_rows: profile.joint_sample.0.len() as u64,
        source_rows: profile.rows_profiled,
        evidence: None,
    })
}

fn version_token(value: &str) -> bool {
    let Some(body) = value.strip_prefix(['v', 'V']) else {
        return false;
    };
    body.contains('.')
        && body
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
}

/// Exclude structured metadata and lists even under anonymous headers.
pub(super) fn non_attribute(value: &str) -> bool {
    let value = value.trim();
    value.len() > super::analysis::MAX_ATTRIBUTE_BYTES
        || version_token(value)
        || value.contains(['|', '\n', '\r'])
        || value.strip_prefix("PT").is_some_and(|body| {
            body.ends_with(['H', 'M', 'S'])
                && body.bytes().any(|c| c.is_ascii_digit())
                && body
                    .bytes()
                    .all(|c| c.is_ascii_digit() || matches!(c, b'.' | b'H' | b'M' | b'S'))
        })
}

fn detect_conflicts_from_values(
    left_values: &[Option<u32>],
    right_values: &[Option<u32>],
) -> PairConflictDisclosure {
    let mut left_to_right = BTreeMap::<u32, BTreeSet<u32>>::new();
    let mut right_to_left = BTreeMap::<u32, BTreeSet<u32>>::new();
    for (&left, &right) in left_values.iter().zip(right_values) {
        if let (Some(x), Some(y)) = (left, right) {
            left_to_right.entry(x).or_default().insert(y);
            right_to_left.entry(y).or_default().insert(x);
        }
    }
    let left_multi_label_values = left_to_right
        .values()
        .filter(|targets| targets.len() > 1)
        .count();
    let right_multi_label_values = right_to_left
        .values()
        .filter(|targets| targets.len() > 1)
        .count();
    let mut conflicting_rows = 0;
    if left_multi_label_values > 0 || right_multi_label_values > 0 {
        for (&left, &right) in left_values.iter().zip(right_values) {
            if let (Some(x), Some(y)) = (left, right) {
                let left_conflict = left_to_right
                    .get(&x)
                    .is_some_and(|targets| targets.len() > 1);
                let right_conflict = right_to_left
                    .get(&y)
                    .is_some_and(|targets| targets.len() > 1);
                if left_conflict || right_conflict {
                    conflicting_rows += 1;
                }
            }
        }
    }
    PairConflictDisclosure {
        left_multi_label_values,
        right_multi_label_values,
        conflicting_rows,
    }
}

/// Inspect two columns in the bounded joint sample for conflicting multi-label mappings.
#[must_use]
pub(super) fn pair_conflicts(
    profile: &Checkpoint,
    left: usize,
    right: usize,
) -> Option<PairConflictDisclosure> {
    if left >= profile.columns.len() || right >= profile.columns.len() {
        return None;
    }
    let mut left_values = Vec::with_capacity(profile.joint_sample.0.len());
    let mut right_values = Vec::with_capacity(profile.joint_sample.0.len());
    for row in profile.joint_sample.0.values() {
        let l = row
            .has_link_value(left)
            .then(|| row.fingerprints.get(left).copied())
            .flatten();
        let r = row
            .has_link_value(right)
            .then(|| row.fingerprints.get(right).copied())
            .flatten();
        left_values.push(l);
        right_values.push(r);
    }
    Some(detect_conflicts_from_values(&left_values, &right_values))
}

pub(super) fn ranked_pairs_diagnosed(
    profile: &Checkpoint,
    mut diagnostics: Option<&mut Diagnostics>,
    limit: usize,
    conflict_policy: ConflictPolicy,
) -> Vec<RankedPair> {
    let n = profile.joint_sample.0.len();
    if n == 0
        || n > SAMPLE_ROWS
        || limit == 0
        || !profile.joint_sample.classifies_attributes()
        || profile.columns.len() > fleetworks_contracts::analysis::MAX_ANALYSIS_FIELDS
    {
        return Vec::new();
    }
    // Consider all columns before reducing to a bounded candidate set. Capping
    // by header or marginal frequencies first hides useful pairs on wide CSVs.
    let mut fields = Vec::new();
    for i in 0..profile.columns.len() {
        match Field::read(profile, i) {
            Ok(field) => fields.push(field),
            Err(reason) => {
                if let Some(diagnostics) = diagnostics.as_deref_mut() {
                    *diagnostics.field_rejections.entry(reason).or_default() += 1;
                }
            }
        }
    }
    if let Some(diagnostics) = diagnostics.as_deref_mut() {
        diagnostics.available = true;
        diagnostics.fields_considered = profile.columns.len();
        diagnostics.fields_admitted = fields.len();
    }
    let mut ranked = Vec::new();
    for (i, a) in fields.iter().enumerate() {
        for b in &fields[i + 1..] {
            if let Some(diagnostics) = diagnostics.as_deref_mut() {
                diagnostics.pairs_considered += 1;
            }
            let score = match evidence(a, b) {
                Ok(score) => score,
                Err(reason) => {
                    if let Some(diagnostics) = diagnostics.as_deref_mut() {
                        *diagnostics.pair_rejections.entry(reason).or_default() += 1;
                        if diagnostics.examples.len() < 8 {
                            diagnostics.examples.push(RejectedPair {
                                fields: [a.index, b.index],
                                reason,
                            });
                        }
                    }
                    continue;
                }
            };
            let mut indices = [a.index, b.index];
            indices.sort_by_key(|&j| &profile.columns[j].column.name);
            let disclosure = if indices[0] == a.index {
                detect_conflicts_from_values(&a.values, &b.values)
            } else {
                detect_conflicts_from_values(&b.values, &a.values)
            };
            if disclosure.has_conflicts() {
                if let Some(diagnostics) = diagnostics.as_deref_mut() {
                    diagnostics
                        .conflict_disclosures
                        .push(DisclosedPairConflict {
                            fields: indices,
                            disclosure,
                        });
                }
                if conflict_policy == ConflictPolicy::RefuseUndisclosed {
                    if let Some(diagnostics) = diagnostics.as_deref_mut() {
                        *diagnostics
                            .pair_rejections
                            .entry(PairRejection::UndisclosedIdentityConflict)
                            .or_default() += 1;
                        if diagnostics.examples.len() < 8 {
                            diagnostics.examples.push(RejectedPair {
                                fields: indices,
                                reason: PairRejection::UndisclosedIdentityConflict,
                            });
                        }
                    }
                    continue;
                }
            }
            if let Some(diagnostics) = diagnostics.as_deref_mut() {
                diagnostics.pairs_admitted += 1;
            }
            let names = indices.map(|j| &profile.columns[j].column.name);
            let key = (score, Reverse(names));
            ranked.push((
                key,
                RankedPair {
                    fields: indices,
                    disclosure,
                },
            ));
            ranked.sort_unstable_by_key(|(rank, _)| Reverse(*rank));
            ranked.truncate(limit);
        }
    }
    if let Some(diagnostics) = diagnostics {
        diagnostics.alternatives = ranked
            .iter()
            .skip(1)
            .take(super::ALTERNATIVE_LIMIT)
            .map(|(_, pair)| pair.fields)
            .collect();
    }
    ranked.into_iter().map(|(_, pair)| pair).collect()
}

pub(super) fn strongest_diagnosed(
    profile: &Checkpoint,
    diagnostics: Option<&mut Diagnostics>,
) -> Option<[usize; 2]> {
    ranked_pairs_diagnosed(
        profile,
        diagnostics,
        super::ALTERNATIVE_LIMIT + 1,
        ConflictPolicy::Disclose,
    )
    .into_iter()
    .next()
    .map(|pair| pair.fields)
}
