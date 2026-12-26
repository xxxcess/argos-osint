use std::collections::VecDeque;

use fleetworks_contracts::watch::intelligence::Band;
use fleetworks_contracts::watch::intelligence::BaselineReceipt;
use fleetworks_contracts::watch::intelligence::BehaviorState;
use fleetworks_contracts::watch::intelligence::Measurement;
use fleetworks_contracts::watch::intelligence::Metric;

use super::MAX_EVIDENCE;

const MIN_SUPPORT: usize = 8;
const MAX_SUPPORT: usize = 32;
const MAX_REFERENCE_AGE_MS: u64 = 10 * 60 * 1_000;
const STALE_AFTER_MS: u64 = 2 * 60 * 1_000;
const CONSECUTIVE_ELEVATED_FOR_DRIFT: u8 = 3;

#[derive(Clone)]
struct Point {
    at_ms: u64,
    rates: Vec<u64>,
    ids: Vec<u64>,
}

#[derive(Clone, Default)]
pub(super) struct Baseline {
    points: VecDeque<Point>,
    elevated: u8,
}

impl Baseline {
    /// Compare against prior measured intervals. Elevated and stale points
    /// remain excluded until ordinary activity returns or the scope resets.
    pub(super) fn assess(
        &mut self,
        at_ms: u64,
        definition: &str,
        measurements: &mut [Measurement],
        ids: &[u64],
    ) -> (BehaviorState, BaselineReceipt) {
        let age = self.points.back().map(|point| at_ms - point.at_ms);
        let stale = self.points.len() >= MIN_SUPPORT && age.is_some_and(|ms| ms > STALE_AFTER_MS);
        if !stale {
            while self
                .points
                .front()
                .is_some_and(|point| at_ms - point.at_ms > MAX_REFERENCE_AGE_MS)
            {
                self.points.pop_front();
            }
        }
        let basis = BaselineReceipt {
            definition: definition.to_owned(),
            prior_intervals: self.points.len() as u8,
            required_intervals: MIN_SUPPORT as u8,
            since_ms: self.points.front().map(|point| point.at_ms),
            age_ms: self.points.back().map(|point| at_ms - point.at_ms),
            observation_ids: self
                .points
                .iter()
                .rev()
                .flat_map(|point| point.ids.iter().copied())
                .take(MAX_EVIDENCE)
                .collect(),
        };
        if self.points.len() >= MIN_SUPPORT {
            for (index, measurement) in measurements.iter_mut().enumerate() {
                measurement.band = Some(self.band(index, measurement.metric));
            }
        }
        if stale {
            return (BehaviorState::DriftReview, basis);
        }
        if measurements
            .iter()
            .any(|point| point.band.is_some_and(|band| point.rate > band.upper))
        {
            self.elevated = self.elevated.saturating_add(1);
            let state = if self.elevated >= CONSECUTIVE_ELEVATED_FOR_DRIFT {
                BehaviorState::DriftReview
            } else {
                BehaviorState::Elevated
            };
            return (state, basis);
        }
        let state = if self.points.len() >= MIN_SUPPORT {
            BehaviorState::WithinBand
        } else {
            BehaviorState::Learning
        };
        self.elevated = 0;
        if self.points.len() == MAX_SUPPORT {
            self.points.pop_front();
        }
        self.points.push_back(Point {
            at_ms,
            rates: measurements.iter().map(|point| point.rate).collect(),
            ids: ids.to_vec(),
        });
        (state, basis)
    }

    fn band(&self, index: usize, metric: Metric) -> Band {
        let mut ordered: Vec<_> = self.points.iter().map(|point| point.rates[index]).collect();
        ordered.sort_unstable();
        let center = ordered[ordered.len() / 2];
        for value in &mut ordered {
            *value = value.abs_diff(center);
        }
        ordered.sort_unstable();
        let noise_floor = match metric {
            Metric::RevisionsPerMinute => 12,
            Metric::BytesSentPerSecond | Metric::BytesReceivedPerSecond => 1_024,
            Metric::PacketsPerSecond => 4,
            _ => 1,
        };
        let width = ordered[ordered.len() / 2]
            .max(noise_floor)
            .saturating_mul(6);
        Band {
            lower: center.saturating_sub(width),
            center,
            upper: center.saturating_add(width),
        }
    }
}
