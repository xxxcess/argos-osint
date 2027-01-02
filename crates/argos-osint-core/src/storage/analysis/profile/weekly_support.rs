//! Early evidence for Change Investigation. Compare the actual proposed roles
//! together, before model scoring. Builds still verify the pinned source.
use std::collections::BTreeMap;

use super::{Checkpoint, Roles, ValueKind};

pub(super) const MIX_NOTE: &str =
    "Compare the group mix. Fewer than two groups have repeated measurements in both weeks. Treat changes within individual groups cautiously.";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Support {
    Insufficient,
    // Entering and leaving groups are valid contributions to a mix change.
    Mix,
    Recurring,
}

/// None means unknown. In particular, a sample that missed a group cannot
/// establish its absence, and a legacy row may lack its week assignment.
pub(super) fn assess(profile: &Checkpoint, roles: Roles) -> Option<Support> {
    if profile.total_rows != Some(profile.rows_profiled)
        || profile.next_cursor.is_some()
        || profile.joint_sample.0.len() as u64 != profile.rows_profiled
    {
        return None;
    }
    let (order, _) = roles.order?;
    let group = roles.group?;
    let (target, _) = roles.target?;
    let weeks = profile.columns[order].recent_weeks.as_ref()?;
    let (&first, &before) = weeks.first_key_value()?;
    let (&last, &after) = weeks.last_key_value()?;
    if last.checked_sub(first) != Some(1) {
        return None;
    }
    let mut dated = [0_u64; 2];
    let mut eligible = [0_u64; 2];
    let mut groups = BTreeMap::<u32, [u64; 2]>::new();
    for row in profile.joint_sample.0.values() {
        if !row.supports(order, ValueKind::Temporal) {
            continue;
        }
        let preceding = row.temporal & ((1_u64 << order) - 1);
        let week = i64::from(*row.weeks.get(preceding.count_ones() as usize)?);
        if week != first && week != last {
            continue;
        }
        let side = usize::from(week == last);
        dated[side] += 1;
        if row.supports(group, ValueKind::Present) && row.supports(target, ValueKind::Numeric) {
            eligible[side] += 1;
            groups.entry(*row.fingerprints.get(group)?).or_default()[side] += 1;
        }
    }
    if dated != [before, after] {
        return None;
    }
    // The native reducer needs two usable rows on each side. For a
    // second opinion after abstention, require two well-represented groups.
    if eligible.iter().any(|&count| count < 2) {
        Some(Support::Insufficient)
    } else if groups
        .values()
        .filter(|counts| counts[0] >= 2 && counts[1] >= 2)
        .nth(1)
        .is_some()
    {
        Some(Support::Recurring)
    } else {
        Some(Support::Mix)
    }
}
