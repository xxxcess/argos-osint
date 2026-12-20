//! Bounded, versioned, expiring, scope-cleared past-only summary keyed by
//! scoped job and host.
//!
//! This summary preserves causal past evidence within a fixed memory budget so
//! unrelated bursts cannot crowd out same-host file/request links or per-job
//! retry history. It is strictly advisory: it never authorizes collection,
//! overrides deterministic local checks, or triggers external lookups.

use std::collections::BTreeMap;
use std::collections::VecDeque;

use fleetworks_contracts::watch::nonempty;
use fleetworks_contracts::watch::Kind;
use fleetworks_contracts::watch::Observation;

/// Versioned schema identifier for the bounded past-only summary.
pub(crate) const SUMMARY_SCHEMA: &str = "watch-past-summary-v1";
/// Monotonic summary format version. Incompatible versions are cleared.
pub(crate) const SUMMARY_VERSION: u16 = 1;

/// Full retention horizon for bounded summary keys (1 hour).
pub(crate) const RETENTION_WINDOW_MS: u64 = 3_600_000;
/// Cross-kind file/request link horizon (10 minutes).
pub(crate) const LINK_WINDOW_MS: u64 = 600_000;
/// Short retry window (60 seconds).
pub(crate) const SHORT_WINDOW_MS: u64 = 60_000;
/// Burst retry window (15 seconds).
pub(crate) const BURST_WINDOW_MS: u64 = 15_000;

/// Fixed key capacity for file-to-host summaries.
pub(crate) const MAX_FILE_HOSTS: usize = 16;
/// Fixed key capacity for `(tool, job_id, host)` request summaries.
pub(crate) const MAX_JOB_HOSTS: usize = 32;
/// Fixed timestamp ring capacity per key.
pub(crate) const MAX_RECORDS_PER_KEY: usize = 16;
/// Fixed causal gap ring capacity.
pub(crate) const MAX_GAP_RECORDS: usize = 16;

/// Ordered feature names matching `tools/watch-trainer/summary.py`.
pub(crate) const SUMMARY_FEATURES: [&str; 8] = [
    "same_tool_host_requests_15s",
    "same_tool_host_requests_60s",
    "closest_same_tool_host_age",
    "mean_same_tool_host_interval",
    "matching_file_request_pairs_10m",
    "closest_matching_file_request_age",
    "same_tool_other_host_requests_10m",
    "retained_gaps",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct RecordPoint {
    id: u64,
    at_ms: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct KeyBucket {
    points: VecDeque<RecordPoint>,
    last_seen_at_ms: u64,
    last_seen_id: u64,
}

impl KeyBucket {
    fn push(&mut self, point: RecordPoint) {
        if self.points.len() >= MAX_RECORDS_PER_KEY {
            self.points.pop_front();
        }
        self.points.push_back(point);
        if point.at_ms > self.last_seen_at_ms
            || (point.at_ms == self.last_seen_at_ms && point.id > self.last_seen_id)
        {
            self.last_seen_at_ms = point.at_ms;
            self.last_seen_id = point.id;
        }
    }

    fn expire(&mut self, now_ms: u64) -> bool {
        self.points.retain(|point| {
            now_ms
                .checked_sub(point.at_ms)
                .is_none_or(|age| age <= RETENTION_WINDOW_MS)
        });
        if self.points.is_empty() {
            return false;
        }
        if let Some(latest) = self.points.iter().max_by_key(|p| (p.at_ms, p.id)) {
            self.last_seen_at_ms = latest.at_ms;
            self.last_seen_id = latest.id;
        }
        true
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct JobHostKey {
    subject: String,
    job_id: Option<String>,
    host: String,
}

/// Scope binding for a bounded summary instance. Changing owner/scope or
/// session epoch immediately clears all retained state.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct SummaryScope {
    pub scope_id: String,
    pub epoch: u64,
}

/// Eight relational past-only features computed from `BoundedPastSummary`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SummaryFeatures {
    pub same_tool_host_requests_15s: f32,
    pub same_tool_host_requests_60s: f32,
    pub closest_same_tool_host_age: f32,
    pub mean_same_tool_host_interval: f32,
    pub matching_file_request_pairs_10m: f32,
    pub closest_matching_file_request_age: f32,
    pub same_tool_other_host_requests_10m: f32,
    pub retained_gaps: f32,
}

impl SummaryFeatures {
    /// Return the fixed 8-element feature vector in `SUMMARY_FEATURES` order.
    #[must_use]
    pub(crate) fn as_array(&self) -> [f32; SUMMARY_FEATURES.len()] {
        [
            self.same_tool_host_requests_15s,
            self.same_tool_host_requests_60s,
            self.closest_same_tool_host_age,
            self.mean_same_tool_host_interval,
            self.matching_file_request_pairs_10m,
            self.closest_matching_file_request_age,
            self.same_tool_other_host_requests_10m,
            self.retained_gaps,
        ]
    }
}

/// Non-sensitive diagnostics describing bounded summary coverage at a cutoff.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SummaryMetadata {
    pub schema: &'static str,
    pub version: u16,
    pub cutoff_id: u64,
    pub cutoff_at_ms: u64,
    pub active_file_hosts: usize,
    pub active_job_hosts: usize,
    pub observed_gaps: u16,
    pub evicted_keys: u64,
    pub has_matching_host_link: bool,
    pub has_same_job_retry: bool,
}

/// Versioned, expiring, scope-cleared bounded past-only summary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BoundedPastSummary {
    version: u16,
    scope: SummaryScope,
    file_hosts: BTreeMap<String, KeyBucket>,
    job_hosts: BTreeMap<JobHostKey, KeyBucket>,
    gaps: VecDeque<RecordPoint>,
    evicted_keys: u64,
}

impl BoundedPastSummary {
    /// Create an empty summary bound to `scope_id` and `epoch`.
    #[must_use]
    pub(crate) fn new(scope_id: &str, epoch: u64) -> Self {
        Self {
            version: SUMMARY_VERSION,
            scope: SummaryScope {
                scope_id: scope_id.to_owned(),
                epoch,
            },
            file_hosts: BTreeMap::new(),
            job_hosts: BTreeMap::new(),
            gaps: VecDeque::new(),
            evicted_keys: 0,
        }
    }

    /// Build a causal past-only summary from `previous` strictly before `focus`.
    #[must_use]
    pub(crate) fn from_history(
        scope_id: &str,
        epoch: u64,
        previous: &[Observation],
        focus: &Observation,
    ) -> Self {
        let mut summary = Self::new(scope_id, epoch);
        for event in previous {
            if !is_causal_past(event, focus) {
                continue;
            }
            summary.observe(event);
        }
        summary.expire(focus.at_ms);
        summary
    }

    /// Schema version of this summary instance.
    #[must_use]
    pub(crate) fn version(&self) -> u16 {
        self.version
    }

    /// Active scope binding.
    #[must_use]
    pub(crate) fn scope(&self) -> &SummaryScope {
        &self.scope
    }

    /// Number of active keys across both bounded tables.
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.file_hosts.len() + self.job_hosts.len()
    }

    /// Returns `true` when no keys or gap records are retained.
    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.file_hosts.is_empty() && self.job_hosts.is_empty() && self.gaps.is_empty()
    }

    /// Number of keys evicted due to fixed capacity limits.
    #[must_use]
    pub(crate) fn evicted_keys(&self) -> u64 {
        self.evicted_keys
    }

    /// Validate that `version` matches `SUMMARY_VERSION`; clears state on mismatch.
    pub(crate) fn reconcile_version(&mut self, expected_version: u16) -> bool {
        if self.version != expected_version || expected_version != SUMMARY_VERSION {
            self.clear();
            self.version = SUMMARY_VERSION;
            return false;
        }
        true
    }

    /// Switch scope or session epoch. Any change immediately clears retained state.
    pub(crate) fn set_scope(&mut self, scope_id: &str, epoch: u64) -> bool {
        if self.scope.scope_id == scope_id && self.scope.epoch == epoch {
            return false;
        }
        self.clear();
        self.scope.scope_id = scope_id.to_owned();
        self.scope.epoch = epoch;
        true
    }

    /// Clear all retained keys, gaps, and eviction counters.
    pub(crate) fn clear(&mut self) {
        self.file_hosts.clear();
        self.job_hosts.clear();
        self.gaps.clear();
        self.evicted_keys = 0;
    }

    /// Expire records and keys older than `RETENTION_WINDOW_MS` relative to `now_ms`.
    pub(crate) fn expire(&mut self, now_ms: u64) {
        self.file_hosts.retain(|_, bucket| bucket.expire(now_ms));
        self.job_hosts.retain(|_, bucket| bucket.expire(now_ms));
        self.gaps.retain(|point| {
            now_ms
                .checked_sub(point.at_ms)
                .is_none_or(|age| age <= RETENTION_WINDOW_MS)
        });
    }

    /// Ingest a single committed observation into the bounded tables.
    pub(crate) fn observe(&mut self, event: &Observation) {
        self.expire(event.at_ms);
        let point = RecordPoint {
            id: event.id,
            at_ms: event.at_ms,
        };
        match event.kind {
            Kind::Gap => {
                if self.gaps.len() >= MAX_GAP_RECORDS {
                    self.gaps.pop_front();
                }
                self.gaps.push_back(point);
            }
            Kind::File => {
                if let Some(host) = normalized_host(&event.host) {
                    if !self.file_hosts.contains_key(&host)
                        && self.file_hosts.len() >= MAX_FILE_HOSTS
                    {
                        evict_oldest_key(&mut self.file_hosts, &mut self.evicted_keys);
                    }
                    self.file_hosts.entry(host).or_default().push(point);
                }
            }
            Kind::Request => {
                if let Some(host) = normalized_host(&event.host) {
                    let key = JobHostKey {
                        subject: event.subject.clone(),
                        job_id: nonempty(&event.job_id).map(str::to_owned),
                        host,
                    };
                    if !self.job_hosts.contains_key(&key) && self.job_hosts.len() >= MAX_JOB_HOSTS {
                        evict_oldest_key(&mut self.job_hosts, &mut self.evicted_keys);
                    }
                    self.job_hosts.entry(key).or_default().push(point);
                }
            }
            Kind::Removed | Kind::Interface | Kind::Socket | Kind::Lookup => {}
        }
    }

    /// Compute strictly past-only summary features and metadata at `focus`.
    #[must_use]
    pub(crate) fn features_for(&self, focus: &Observation) -> (SummaryFeatures, SummaryMetadata) {
        let focus_host = normalized_host(&focus.host);
        let focus_job = nonempty(&focus.job_id).map(str::to_owned);

        let mut same_ages = Vec::new();
        let mut cross_kind_ages = Vec::new();
        let mut competing_other_host = 0_usize;

        if let Some(host) = focus_host.as_deref() {
            match focus.kind {
                Kind::Request => {
                    let key = JobHostKey {
                        subject: focus.subject.clone(),
                        job_id: focus_job.clone(),
                        host: host.to_owned(),
                    };
                    if let Some(bucket) = self.job_hosts.get(&key) {
                        for point in &bucket.points {
                            if let Some(age) = causal_age(point, focus, RETENTION_WINDOW_MS) {
                                same_ages.push(age);
                            }
                        }
                    }
                    if let Some(bucket) = self.file_hosts.get(host) {
                        for point in &bucket.points {
                            if let Some(age) = causal_age(point, focus, LINK_WINDOW_MS) {
                                cross_kind_ages.push(age);
                            }
                        }
                    }
                    for (entry_key, bucket) in &self.job_hosts {
                        if entry_key.subject == focus.subject
                            && entry_key.job_id == focus_job
                            && entry_key.host != host
                        {
                            for point in &bucket.points {
                                if causal_age(point, focus, LINK_WINDOW_MS).is_some() {
                                    competing_other_host += 1;
                                }
                            }
                        }
                    }
                }
                Kind::File => {
                    for (entry_key, bucket) in &self.job_hosts {
                        if entry_key.host == host {
                            for point in &bucket.points {
                                if let Some(age) = causal_age(point, focus, LINK_WINDOW_MS) {
                                    cross_kind_ages.push(age);
                                }
                            }
                        }
                    }
                }
                Kind::Removed | Kind::Interface | Kind::Socket | Kind::Gap | Kind::Lookup => {}
            }
        }

        let gap_count = self
            .gaps
            .iter()
            .filter(|point| causal_age(point, focus, RETENTION_WINDOW_MS).is_some())
            .count();

        let count_15s = same_ages
            .iter()
            .filter(|&&age| age <= BURST_WINDOW_MS)
            .count();
        let count_60s = same_ages
            .iter()
            .filter(|&&age| age <= SHORT_WINDOW_MS)
            .count();

        let features = SummaryFeatures {
            same_tool_host_requests_15s: scaled_count(count_15s),
            same_tool_host_requests_60s: scaled_count(count_60s),
            closest_same_tool_host_age: scaled_min_age(&same_ages),
            mean_same_tool_host_interval: scaled_spacing(&same_ages),
            matching_file_request_pairs_10m: scaled_count(cross_kind_ages.len()),
            closest_matching_file_request_age: scaled_min_age(&cross_kind_ages),
            same_tool_other_host_requests_10m: scaled_count(competing_other_host),
            retained_gaps: scaled_count(gap_count),
        };
        let metadata = SummaryMetadata {
            schema: SUMMARY_SCHEMA,
            version: self.version,
            cutoff_id: focus.id,
            cutoff_at_ms: focus.at_ms,
            active_file_hosts: self.file_hosts.len(),
            active_job_hosts: self.job_hosts.len(),
            observed_gaps: u16::try_from(gap_count).unwrap_or(u16::MAX),
            evicted_keys: self.evicted_keys(),
            has_matching_host_link: !cross_kind_ages.is_empty(),
            has_same_job_retry: !same_ages.is_empty(),
        };
        (features, metadata)
    }
}

fn normalized_host(host: &Option<String>) -> Option<String> {
    nonempty(host).map(|value| value.trim_end_matches('.').to_ascii_lowercase())
}

fn is_causal_past(event: &Observation, focus: &Observation) -> bool {
    if focus.id != 0 && event.id >= focus.id {
        return false;
    }
    focus
        .at_ms
        .checked_sub(event.at_ms)
        .is_some_and(|age| age <= RETENTION_WINDOW_MS)
}

fn causal_age(point: &RecordPoint, focus: &Observation, max_age_ms: u64) -> Option<u64> {
    if focus.id != 0 && point.id >= focus.id {
        return None;
    }
    focus
        .at_ms
        .checked_sub(point.at_ms)
        .filter(|&age| age <= max_age_ms)
}

fn evict_oldest_key<K: Ord + Clone>(map: &mut BTreeMap<K, KeyBucket>, evicted: &mut u64) {
    let oldest = map
        .iter()
        .min_by(|(k_a, b_a), (k_b, b_b)| {
            (b_a.last_seen_at_ms, b_a.last_seen_id, *k_a).cmp(&(
                b_b.last_seen_at_ms,
                b_b.last_seen_id,
                *k_b,
            ))
        })
        .map(|(key, _)| key.clone());
    if let Some(key) = oldest {
        map.remove(&key);
        *evicted = evicted.saturating_add(1);
    }
}

fn scaled_count(count: usize) -> f32 {
    (1.0 + count as f32).log2() / 33.0_f32.log2()
}

fn scaled_age_ms(age_ms: f32) -> f32 {
    (1.0 + age_ms / 1000.0).log2() / 12.0
}

fn scaled_min_age(ages: &[u64]) -> f32 {
    ages.iter()
        .copied()
        .min()
        .map_or(0.0, |min_age| scaled_age_ms(min_age as f32))
}

fn scaled_spacing(ages: &[u64]) -> f32 {
    if ages.len() < 2 {
        return 0.0;
    }
    let min_age = ages.iter().copied().min().unwrap_or(0);
    let max_age = ages.iter().copied().max().unwrap_or(0);
    let span = max_age.saturating_sub(min_age) as f32;
    scaled_age_ms(span / (ages.len() - 1) as f32)
}
