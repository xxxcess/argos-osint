//! Best-effort comparisons of actual policy options, independent of stdout.
use fleetworks_contracts::bbk::telemetry::{Basis, Decision, Mode};

use crate::bbk::decision;
use crate::bbk::observed_policy::PrimitiveCandidate;

pub(crate) fn report(comparison: Option<Decision>) {
    #[cfg(unix)]
    if let Some(value) = comparison {
        fleetworks_launch::report_training_decision(value);
    }
    #[cfg(not(unix))]
    let _ = comparison;
}

/// Keep the chosen action and strongest competing action in original order.
/// An unscored random sample has no privileged runner-up. Use the first other
/// option as its comparison and leave both scores absent.
pub(crate) fn comparison(
    mode: Mode,
    candidates: &[PrimitiveCandidate],
    chosen: usize,
    basis: Basis,
    score: impl Fn(usize) -> Option<f64>,
) -> Option<Decision> {
    if chosen >= candidates.len() || candidates.len() < 2 {
        return None;
    }
    let mut other = usize::from(chosen == 0);
    for i in 0..candidates.len() {
        if i != chosen && score(i) > score(other) {
            other = i;
        }
    }
    let pair = [chosen.min(other), chosen.max(other)];
    let scores = score(pair[0]).zip(score(pair[1])).map(|(a, b)| [a, b]);
    let d = Decision {
        mode,
        options: pair.map(|i| decision::choice(&candidates[i].command)),
        initial: None,
        before: None,
        after: scores,
        winner: u8::from(chosen == pair[1]),
        basis: if scores.is_some_and(|[a, b]| a == b) {
            Basis::TieBreak
        } else {
            basis
        },
    };
    d.is_valid().then_some(d)
}
