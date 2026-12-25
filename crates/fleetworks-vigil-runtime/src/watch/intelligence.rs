//! Bounded, session-local statistical comparisons over committed observations.

mod baseline;
mod correlation;

pub use correlation::verify_shared_job;
pub use correlation::JobEvidence;
pub use correlation::LinkVerification;
pub use correlation::LinkWindow;

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use fleetworks_contracts::evidence::EvidenceCoverage;
use fleetworks_contracts::evidence::EvidenceCutoff;
use fleetworks_contracts::evidence::EvidenceMetadata;
use fleetworks_contracts::evidence::EvidenceProducer;
use fleetworks_contracts::evidence::VerificationState;
use fleetworks_contracts::watch::intelligence::BehaviorReceipt;
use fleetworks_contracts::watch::intelligence::BehaviorState;
use fleetworks_contracts::watch::intelligence::Coverage;
use fleetworks_contracts::watch::intelligence::Domain;
use fleetworks_contracts::watch::intelligence::IntelligenceFrame;
use fleetworks_contracts::watch::intelligence::Measurement;
use fleetworks_contracts::watch::intelligence::Metric;
use fleetworks_contracts::watch::sources::SourceKind;
use fleetworks_contracts::watch::Kind;
use fleetworks_contracts::watch::Observation;
use sha2::Digest;
use sha2::Sha256;

use self::baseline::Baseline;

const FILE_BASELINE: &str = "vigil-file-rate-mad-v1";
const NETWORK_BASELINE: &str = "vigil-interface-rate-mad-v1";
const MAX_BATCH: usize = 256;
const MAX_INTERFACE_CONTEXTS: usize = 8;
const MAX_CONTEXT_BYTES: usize = 128;
const MAX_INTERVAL_MS: u64 = 30_000;
const MAX_EVIDENCE: usize = 8;

/// One bounded, authorized window. Coverage comes from the sampler, because
/// an empty observation stream cannot establish zero activity by itself.
pub struct Tick<'a> {
    pub epoch: u64,
    pub cutoff_id: u64,
    pub at_ms: u64,
    pub file_coverage: Coverage,
    pub network_coverage: Coverage,
    pub observations: &'a [Observation],
}

/// Detector state is owned by one authorized monitor. Stage assessment on a
/// clone when a failed observation transaction could otherwise advance it.
/// Reset the state when monitoring stops, authority changes or a scope changes.
#[derive(Clone, Default)]
pub struct Detector {
    owner_scope: [u8; 32],
    epoch: Option<u64>,
    previous: Option<EvidenceCutoff>,
    file_complete: bool,
    file: Baseline,
    interfaces: BTreeMap<String, InterfaceState>,
}

#[derive(Clone)]
struct InterfaceState {
    baseline: Baseline,
    through_ms: u64,
}

impl Detector {
    /// Separate receipt subject identifiers across registered owners.
    #[must_use]
    pub fn for_owner(owner: &str) -> Self {
        Self {
            owner_scope: Sha256::digest(owner).into(),
            ..Self::default()
        }
    }

    /// Compare this tick with earlier comparable measurements. Invalid or
    /// replayed ticks never update live state.
    #[must_use]
    pub fn assess(&mut self, tick: Tick<'_>) -> Option<IntelligenceFrame> {
        if self.epoch.is_some_and(|epoch| epoch != tick.epoch)
            || tick.observations.len() > MAX_BATCH
            || tick.at_ms == 0
        {
            return None;
        }
        let prior_id = self.previous.map_or(0, |cutoff| cutoff.arrival_id);
        if tick.cutoff_id < prior_id
            || self.previous.is_some_and(|cutoff| {
                tick.cutoff_id == cutoff.arrival_id && tick.at_ms == cutoff.event_time_ms
            })
        {
            return None;
        }
        let cutoff = EvidenceCutoff::new(tick.at_ms, tick.cutoff_id);
        let interval = self.previous.and_then(|before| {
            tick.at_ms
                .checked_sub(before.event_time_ms)
                .filter(|elapsed| (1..=MAX_INTERVAL_MS).contains(elapsed))
        });
        if interval.is_none() {
            self.file = Baseline::default();
            self.file_complete = false;
            self.interfaces.clear();
        }

        let window = Window::new(&tick, prior_id, interval.map(|ms| tick.at_ms - ms));
        let mut behavior = Vec::new();
        let file_coverage = self.files(&tick, cutoff, interval, &window, &mut behavior);
        let network_coverage = self.network(&tick, cutoff, &window, &mut behavior);
        let correlation = correlation::resolve(cutoff, file_coverage, network_coverage, &behavior);
        self.epoch = Some(tick.epoch);
        self.previous = Some(cutoff);
        Some(IntelligenceFrame {
            epoch: tick.epoch,
            file_coverage,
            network_coverage,
            behavior,
            correlation,
        })
    }

    fn files(
        &mut self,
        tick: &Tick<'_>,
        cutoff: EvidenceCutoff,
        interval: Option<u64>,
        window: &Window<'_>,
        behavior: &mut Vec<BehaviorReceipt>,
    ) -> Coverage {
        let availability = tick.file_coverage;
        let was_complete = self.file_complete;
        self.file_complete = availability.is_measured() && !window.file_gap;
        if !self.file_complete {
            if !matches!(availability, Coverage::Partial | Coverage::NotSampled) || window.file_gap
            {
                self.file = Baseline::default();
            }
            return if window.file_gap && availability.is_measured() {
                Coverage::Interrupted
            } else {
                availability
            };
        }
        let Some(duration) = interval.filter(|_| was_complete) else {
            return Coverage::NotSampled;
        };
        let count = window.files.len() as u64;
        let ids: Vec<_> = window
            .files
            .iter()
            .rev()
            .take(MAX_EVIDENCE)
            .map(|row| row.id)
            .collect();
        let coverage = EvidenceCoverage::new(
            window.files.len() as u32,
            window.omitted_files + (window.files.len() - ids.len()) as u32,
            0,
            0,
        );
        let scope = Interval {
            label: "Scoped files",
            owner_scope: &self.owner_scope,
            epoch: tick.epoch,
            domain: Domain::Files,
            definition: FILE_BASELINE,
            cutoff,
            at_ms: tick.at_ms,
            duration,
        };
        behavior.push(scope.compare(
            &mut self.file,
            vec![measurement(
                Metric::RevisionsPerMinute,
                count,
                duration,
                60_000,
            )],
            ids,
            coverage,
        ));
        if count == 0 {
            Coverage::MeasuredZero
        } else {
            Coverage::Present
        }
    }

    fn network(
        &mut self,
        tick: &Tick<'_>,
        cutoff: EvidenceCutoff,
        window: &Window<'_>,
        behavior: &mut Vec<BehaviorReceipt>,
    ) -> Coverage {
        let availability = tick.network_coverage;
        if !availability.is_measured() && availability != Coverage::Partial {
            self.interfaces.clear();
            return availability;
        }

        // Missing contexts and counter resets end only the affected baseline.
        self.interfaces.retain(|key, _| {
            window.interfaces.contains_key(key.as_str())
                && !window.interface_gaps.contains(key.as_str())
        });
        let mut measured = 0;
        let mut interval_gaps = 0;
        let mut nonzero = false;
        for (label, row) in &window.interfaces {
            if window.interface_gaps.contains(label) {
                continue;
            }
            let duration = row.duration_ms;
            let start = row.at_ms - duration;
            let state = self
                .interfaces
                .entry((*label).to_owned())
                .or_insert_with(|| InterfaceState {
                    baseline: Baseline::default(),
                    through_ms: start,
                });
            if start < state.through_ms {
                interval_gaps += 1;
                continue;
            }
            if start > state.through_ms {
                state.baseline = Baseline::default();
            }
            state.through_ms = row.at_ms;
            let scope = Interval {
                label,
                owner_scope: &self.owner_scope,
                epoch: tick.epoch,
                domain: Domain::Network,
                definition: NETWORK_BASELINE,
                cutoff,
                at_ms: row.at_ms,
                duration,
            };
            let measurements = vec![
                measurement(Metric::BytesSentPerSecond, row.sent, duration, 1_000),
                measurement(
                    Metric::BytesReceivedPerSecond,
                    row.received,
                    duration,
                    1_000,
                ),
                measurement(Metric::PacketsPerSecond, row.count, duration, 1_000),
            ];
            behavior.push(scope.compare(
                &mut state.baseline,
                measurements,
                vec![row.id],
                EvidenceCoverage::new(1, window.omitted_network, 0, window.network_gaps()),
            ));
            measured += 1;
            nonzero |= row.sent > 0 || row.received > 0 || row.count > 0;
        }
        let gaps = window.network_gaps() + interval_gaps;
        if measured == 0 {
            if gaps > 0 {
                Coverage::Interrupted
            } else {
                Coverage::NotSampled
            }
        } else if availability == Coverage::Partial || gaps > 0 {
            Coverage::Partial
        } else if nonzero {
            Coverage::Present
        } else {
            Coverage::MeasuredZero
        }
    }
}

struct Window<'a> {
    files: Vec<&'a Observation>,
    interfaces: BTreeMap<&'a str, &'a Observation>,
    interface_gaps: BTreeSet<&'a str>,
    file_gap: bool,
    network_gap: bool,
    omitted_files: u32,
    omitted_network: u32,
}

impl<'a> Window<'a> {
    fn new(tick: &Tick<'a>, mut last: u64, interval_start: Option<u64>) -> Self {
        let mut window = Self {
            files: Vec::new(),
            interfaces: BTreeMap::new(),
            interface_gaps: BTreeSet::new(),
            file_gap: false,
            network_gap: false,
            omitted_files: 0,
            omitted_network: 0,
        };
        for row in tick.observations {
            if row.id <= last || row.id > tick.cutoff_id {
                window.exclude(row);
                continue;
            }
            last = row.id;
            if !tick
                .at_ms
                .checked_sub(row.at_ms)
                .is_some_and(|age| age <= MAX_INTERVAL_MS)
            {
                window.exclude(row);
                continue;
            }
            match (row.kind, row.source) {
                (Kind::File | Kind::Removed, Some(SourceKind::FileMetadata)) => {
                    if interval_start.is_some_and(|start| row.at_ms < start) {
                        window.exclude(row);
                    } else {
                        window.files.push(row);
                    }
                }
                (Kind::Gap, _) => window.flag_unusable(row),
                (Kind::Interface, Some(SourceKind::Interfaces)) => window.add_interface(row),
                _ => {}
            }
        }
        window
    }

    fn add_interface(&mut self, row: &'a Observation) {
        let key = row.subject.as_str();
        if key.is_empty()
            || key.len() > MAX_CONTEXT_BYTES
            || row.at_ms < row.duration_ms
            || !(1..=MAX_INTERVAL_MS).contains(&row.duration_ms)
            || self.interfaces.len() == MAX_INTERFACE_CONTEXTS
        {
            self.omitted_network += 1;
            self.interface_gaps.insert(key);
            return;
        }
        if self.interfaces.insert(key, row).is_some() {
            self.omitted_network += 1;
            self.interface_gaps.insert(key);
        }
    }

    fn exclude(&mut self, row: &'a Observation) {
        match (row.kind, row.source) {
            (Kind::File | Kind::Removed, Some(SourceKind::FileMetadata)) => self.omitted_files += 1,
            (Kind::Interface, Some(SourceKind::Interfaces)) => self.omitted_network += 1,
            _ => {}
        }
        self.flag_unusable(row);
    }

    fn flag_unusable(&mut self, row: &'a Observation) {
        match (row.kind, row.source) {
            (Kind::File | Kind::Removed | Kind::Gap, Some(SourceKind::FileMetadata)) => {
                self.file_gap = true;
            }
            (Kind::Interface, Some(SourceKind::Interfaces)) => {
                self.interface_gaps.insert(&row.subject);
            }
            (Kind::Gap, Some(SourceKind::Interfaces)) if row.subject == "Interfaces" => {
                self.network_gap = true;
            }
            (Kind::Gap, Some(SourceKind::Interfaces)) => {
                self.interface_gaps.insert(&row.subject);
            }
            _ => {}
        }
    }

    fn network_gaps(&self) -> u32 {
        self.interface_gaps.len() as u32 + u32::from(self.network_gap)
    }
}

struct Interval<'a> {
    label: &'a str,
    owner_scope: &'a [u8; 32],
    epoch: u64,
    domain: Domain,
    definition: &'static str,
    cutoff: EvidenceCutoff,
    at_ms: u64,
    duration: u64,
}

impl Interval<'_> {
    fn compare(
        self,
        baseline: &mut Baseline,
        mut measurements: Vec<Measurement>,
        observation_ids: Vec<u64>,
        coverage: EvidenceCoverage,
    ) -> BehaviorReceipt {
        let (state, baseline) = baseline.assess(
            self.at_ms,
            self.definition,
            &mut measurements,
            &observation_ids,
        );
        let metadata = EvidenceMetadata::new(
            self.definition,
            EvidenceProducer::Statistical,
            self.cutoff,
            coverage,
        );
        let metadata = if state == BehaviorState::DriftReview {
            metadata.with_verification(VerificationState::Unresolved, "Baseline needs review")
        } else {
            metadata
        };
        BehaviorReceipt {
            domain: self.domain,
            subject_id: subject_id(self.owner_scope, self.epoch, self.definition, self.label),
            label: self.label.to_owned(),
            from_ms: self.at_ms - self.duration,
            through_ms: self.at_ms,
            state,
            measurements,
            baseline,
            observation_ids,
            metadata,
        }
    }
}

fn subject_id(owner_scope: &[u8; 32], epoch: u64, definition: &str, label: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(owner_scope);
    digest.update(epoch.to_le_bytes());
    digest.update(definition.as_bytes());
    digest.update(label.as_bytes());
    // The digest is a local display identifier, independent of storage authority.
    let digest = format!("{:x}", digest.finalize());
    digest[..24].to_owned()
}

fn measurement(metric: Metric, count: u64, duration: u64, unit: u64) -> Measurement {
    let rate = u128::from(count) * u128::from(unit) / u128::from(duration);
    Measurement {
        metric,
        count,
        rate: u64::try_from(rate).unwrap_or(u64::MAX),
        band: None,
    }
}

#[cfg(test)]
mod tests;
