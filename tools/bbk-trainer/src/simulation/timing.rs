//! Compare completed decisions against the deployed exchange deadline.
//! A budget miss here does not terminate inference or imply a worker timeout.

use std::time::Duration;

use fleetworks_contracts::bbk::GameMode;
use serde::Serialize;

// Matches DECISION_TIMEOUT in argos-osint-api/src/bbk/neural_worker.rs.
// The benchmark also charges candidate generation to both policies.
const BUDGET_US: u64 = 750_000;

#[derive(Serialize)]
pub(super) struct ModeTiming {
    pub(super) mode: GameMode,
    /// Policy order is always [candidate, planner], independent of seats.
    pub(super) decisions: [usize; 2],
    p50_decision_us: [u64; 2],
    p95_decision_us: [u64; 2],
    decision_budget_us: u64,
    over_budget: [usize; 2],
}

#[derive(Clone, Default)]
pub(super) struct DecisionTimes([Vec<u64>; 2]);

impl DecisionTimes {
    pub(super) fn record(&mut self, slot: usize, elapsed: Duration) {
        // Round up so even a one-nanosecond overrun is counted.
        let us = elapsed.as_nanos().div_ceil(1_000);
        self.0[slot].push(u64::try_from(us).unwrap_or(u64::MAX));
    }

    pub(super) fn summarize(mut self, mode: GameMode) -> ModeTiming {
        for times in &mut self.0 {
            times.sort_unstable();
        }
        let percentile = |percent: usize| {
            self.0.each_ref().map(|times| {
                let rank = (times.len() * percent).div_ceil(100).saturating_sub(1);
                times.get(rank).copied().unwrap_or_default()
            })
        };
        ModeTiming {
            mode,
            decisions: self.0.each_ref().map(Vec::len),
            p50_decision_us: percentile(50),
            p95_decision_us: percentile(95),
            decision_budget_us: BUDGET_US,
            over_budget: self
                .0
                .each_ref()
                .map(|times| times.len() - times.partition_point(|us| *us <= BUDGET_US)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_overruns_outside_p95_without_mixing_policies() {
        let mut times = DecisionTimes::default();
        let budget = Duration::from_micros(BUDGET_US);
        times.record(0, budget + Duration::from_nanos(1));
        times.record(1, budget);
        for us in (1..=19).rev() {
            times.record(0, Duration::from_micros(us));
        }
        let mode = times.summarize(GameMode::Classic);
        assert_eq!(mode.decisions, [20, 1]);
        assert_eq!(mode.p50_decision_us, [10, BUDGET_US]);
        assert_eq!(mode.p95_decision_us, [19, BUDGET_US]);
        assert_eq!(mode.over_budget, [1, 0]);
    }
}
