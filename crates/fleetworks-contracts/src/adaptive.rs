//! Budgeted, review-only recommendations. Eligibility is resolved by the
//! domain before ranking. No model output authorizes an action.
//! @tag:visual-discovery
mod pack;
mod shadow;

use std::collections::BTreeSet;

use serde::Deserialize;
use serde::Serialize;

pub use pack::shadow_available;
pub use pack::shadow_inventory;
pub use shadow::vigil_shadow;
pub use shadow::workstation_shadow;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Domain {
    Workstation,
    Vigil,
}

#[derive(Clone, Debug)]
pub struct Cue {
    pub key: String,
    pub support: u32,
    pub cost: u32,
    pub attempted: bool,
    pub relationship: bool,
    pub temporal: bool,
}

/// Greedy itinerary in work units. Prefer supported paths in a table and
/// temporal comparisons in a stream. The score is ordinal, not confidence.
/// A previous attempt excludes all aliases of the same semantic question.
#[must_use]
pub fn rank(domain: Domain, cues: &[Cue], mut remaining: u32) -> Vec<usize> {
    let mut seen: BTreeSet<_> = cues
        .iter()
        .filter(|c| c.attempted)
        .map(|c| c.key.trim())
        .collect();
    let mut order: Vec<_> = cues
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            !c.key.trim().is_empty() && c.cost > 0 && c.support > 0 && c.cost <= remaining
        })
        .collect();
    let utility = |c: &Cue| {
        let preferred = match domain {
            Domain::Workstation => c.relationship,
            Domain::Vigil => c.temporal,
        };
        u64::from(1 + c.support.ilog2() + u32::from(preferred))
    };
    order.sort_by(|(_, a), (_, b)| {
        (utility(b) * u64::from(a.cost))
            .cmp(&(utility(a) * u64::from(b.cost)))
            .then_with(|| a.cost.cmp(&b.cost))
            .then_with(|| a.key.cmp(&b.key))
    });
    let mut plan = Vec::new();
    for (index, cue) in order {
        if cue.cost <= remaining && seen.insert(cue.key.trim()) {
            remaining -= cue.cost;
            plan.push(index);
        }
    }
    plan
}

/// Stored inside an owner-scoped Job or observation. Snapshot identity and
/// policy provenance remain on that parent, so old records need no migration.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Admission {
    pub schema: u8,
    pub domain: Domain,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_cutoff_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrival_cutoff: Option<u64>,
    /// Workstation lens IDs. Vigil uses its parent eligible_mask and cutoff_id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub eligible: Vec<String>,
    pub support: u64,
    pub work_units: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_stale_aliases_and_charges_cumulative_work() {
        let cue = |key: &str, cost, attempted, support| Cue {
            key: key.into(),
            cost,
            attempted,
            support,
            relationship: key == "pair",
            temporal: key == "time",
        };
        let cues = [
            cue("pair", 2, false, 4),
            cue("time", 2, false, 4),
            cue("pair", 2, false, 4),
            cue(" old ", 1, true, 9),
            cue("old", 1, false, 12),
            cue("none", 1, false, 0),
            cue("free", 0, false, 4),
        ];
        assert_eq!(rank(Domain::Workstation, &cues, 3), [0]);
        assert_eq!(rank(Domain::Vigil, &cues, 3), [1]);
        assert_eq!(rank(Domain::Workstation, &cues, 8), [0, 1]);
        assert!(rank(Domain::Vigil, &cues, 0).is_empty());
    }
}
