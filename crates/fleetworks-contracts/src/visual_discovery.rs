//! Deterministic selection of complementary, evidence-backed visual discoveries.
//! @tag:visual-discovery
//!
//! This is a presentation policy, not an evidence generator or authorization
//! boundary. Callers must supply candidates from the same authorized snapshot
//! and reject unsupported computations and visual encodings before ranking.

use std::collections::BTreeSet;

/// The analytical question a view answers, independent of its chart renderer.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Family {
    Distribution,
    Comparison,
    Association,
    Time,
    Relationship,
    Sequence,
    Coverage,
}

/// An eligible visual discovery within one already-authorized snapshot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Candidate {
    key: String,
    family: Family,
    score: u16,
    evidence_count: usize,
}

impl Candidate {
    /// Create a candidate from a semantic key, question, relative priority and
    /// supporting record count. The key identifies the measure, scope, unit,
    /// grouping and reference, not the visual encoding. Higher scores rank
    /// first; a score is an ordinal preference, never a confidence estimate.
    pub fn new(key: String, family: Family, score: u16, evidence_count: usize) -> Self {
        Self {
            key,
            family,
            score,
            evidence_count,
        }
    }
}

/// Select up to `max` candidate indices without duplicates. Empty keys, zero
/// evidence and zero priority are excluded. Start with the highest-priority
/// result; prefer distinct analytical families for the remaining slots, then
/// fill any spare slots with different semantic keys. Order is deterministic;
/// a lexical key tie-break avoids dependence on catalog iteration order.
///
/// This does not compute results, establish significance, confer access,
/// select tools, or widen the source scope. Candidates from different
/// revisions or scopes must not be mixed by callers.
pub fn select(candidates: &[Candidate], max: usize) -> Vec<usize> {
    if max == 0 {
        return Vec::new();
    }

    let mut ranked: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter(|(_, candidate)| {
            !candidate.key.trim().is_empty() && candidate.evidence_count > 0 && candidate.score > 0
        })
        .map(|(index, _)| index)
        .collect();

    ranked.sort_by(|&left, &right| {
        let left = &candidates[left];
        let right = &candidates[right];
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.key.cmp(&right.key))
            .then_with(|| left.family.cmp(&right.family))
    });

    let mut keys = BTreeSet::new();
    let mut families = BTreeSet::new();
    let mut selected = Vec::new();
    let mut deferred = Vec::new();

    for index in ranked {
        let candidate = &candidates[index];
        if !keys.insert(candidate.key.as_str()) {
            continue;
        }
        if families.insert(candidate.family) {
            selected.push(index);
            if selected.len() == max {
                return selected;
            }
        } else {
            deferred.push(index);
        }
    }
    selected.extend(deferred.into_iter().take(max - selected.len()));
    selected
}

#[cfg(test)]
mod tests {
    use super::{Candidate, Family, select};

    fn candidate(key: &str, family: Family, score: u16) -> Candidate {
        Candidate::new(key.into(), family, score, 10)
    }

    #[test]
    fn prioritizes_distinct_questions_then_fills_spare_slots() {
        let candidates = [
            candidate("before-after", Family::Comparison, 95),
            candidate("region delta", Family::Comparison, 90),
            candidate("timeline", Family::Time, 80),
            candidate("coverage", Family::Coverage, 60),
        ];
        assert_eq!(select(&candidates, 3), vec![0, 2, 3]);
        assert_eq!(select(&candidates, 4), vec![0, 2, 3, 1]);
        assert_eq!(select(&candidates, 1), vec![0]);
    }

    #[test]
    fn keeps_only_highest_priority_representation_of_same_semantics() {
        let candidates = [
            candidate("source/count/day", Family::Time, 60),
            candidate("source/count/day", Family::Comparison, 95),
            candidate("source/coverage", Family::Coverage, 50),
        ];
        assert_eq!(select(&candidates, 3), vec![1, 2]);
    }

    #[test]
    fn rejects_empty_evidence_unranked_and_unidentified_candidates() {
        let candidates = [
            Candidate::new("missing".into(), Family::Time, 100, 0),
            candidate("unranked", Family::Sequence, 0),
            candidate(" ", Family::Coverage, 100),
            candidate("supported", Family::Relationship, 1),
        ];
        assert_eq!(select(&candidates, 10), vec![3]);
        assert!(select(&candidates, 0).is_empty());
        assert!(select(&[], 3).is_empty());
    }

    #[test]
    fn breaks_priority_ties_by_semantics_not_source_iteration() {
        let candidates = [
            candidate("z", Family::Association, 50),
            candidate("a", Family::Time, 50),
        ];
        assert_eq!(select(&candidates, 2), vec![1, 0]);
    }
}
