//! Candidate discovery on the existing bounded joint sample. Headers are not
//! evidence. Only the subsequent analysis can establish actual record matches.
use std::cmp::Reverse;
use std::collections::BTreeMap;

use super::covers;
use super::Checkpoint;
use super::ValueKind;
use super::SAMPLE_ROWS;

const MIN_BLOCKS: usize = 2;
const MAX_BLOCK: usize = 24;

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
    fn read(profile: &Checkpoint, index: usize) -> Option<Self> {
        let field = &profile.columns[index];
        let stats = &field.column;
        let present = profile.rows_profiled.checked_sub(stats.missing)?;
        let integer = field.integer_values == present;
        // Process metadata can partition records exactly like an entity. A
        // known batch or release is context, not independent identity evidence.
        // Keep these fields available for a directed review.
        if field.named(&["batch", "lot", "version", "release"])
            || !covers(present, profile.rows_profiled)
            || stats.temporal != 0
            || (stats.numeric != 0 && !integer)
            || !field.comparable_block()
            || stats.distinct_at_least < profile.rows_profiled.div_ceil(12).clamp(3, 8)
        {
            return None;
        }

        let mut groups = BTreeMap::<u32, Vec<usize>>::new();
        let mut values = Vec::with_capacity(profile.joint_sample.0.len());
        for (i, row) in profile.joint_sample.0.values().enumerate() {
            let value = if row.supports(index, ValueKind::Present)
                && row.non_attribute & (1 << index) == 0
            {
                Some(*row.fingerprints.get(index)?)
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
        (recurring >= MIN_BLOCKS).then_some(Self {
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

fn evidence(a: &Field, b: &Field) -> Option<Evidence> {
    if a.integer && b.integer {
        return None;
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
    if !covers(populated as u64, n as u64) || copies * 10 >= populated * 9 {
        return None;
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
    if independent < MIN_BLOCKS
        || consistent_left.max(consistent_right) * 10 < joint_blocks * 9
        // Nested batches can track nearly every row but are not corroborating
        // identities. Dense matches need consistent blocks in both directions.
        || ((imbalanced || corroborated * 2 > populated) && consistent_left.min(consistent_right) * 2 < joint_blocks)
        || ((a.integer || b.integer) && matched * 2 < a.comparisons.max(b.comparisons))
        || matched * populated * (populated - 1) / 2 <= 3 * a.comparisons * b.comparisons
    {
        return None;
    }
    Some(Evidence {
        corroborated_rows: corroborated,
        independent_blocks: independent,
        conflicts: Reverse(a.comparisons + b.comparisons - 2 * matched),
        populated,
        width_difference: Reverse(a.mean_width.abs_diff(b.mean_width)),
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

pub(super) fn strongest(profile: &Checkpoint) -> Option<[usize; 2]> {
    let n = profile.joint_sample.0.len();
    if n == 0
        || n > SAMPLE_ROWS
        || profile.columns.len() > fleetworks_contracts::analysis::MAX_ANALYSIS_FIELDS
    {
        return None;
    }
    // Consider all columns before reducing to a single candidate. Capping the
    // list by header or marginal frequencies first hides useful pairs on wide CSVs.
    let fields: Vec<_> = (0..profile.columns.len())
        .filter_map(|i| Field::read(profile, i))
        .collect();
    let mut best = None;
    for (i, a) in fields.iter().enumerate() {
        for b in &fields[i + 1..] {
            let Some(score) = evidence(a, b) else {
                continue;
            };
            let mut indices = [a.index, b.index];
            indices.sort_by_key(|&j| &profile.columns[j].column.name);
            let names = indices.map(|j| &profile.columns[j].column.name);
            let key = (score, Reverse(names));
            if best.as_ref().is_none_or(|(old, _)| key > *old) {
                best = Some((key, indices));
            }
        }
    }
    best.map(|(_, indices)| indices)
}
