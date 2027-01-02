//! Embedded Watch. One sampler belongs to an explicitly enabled workstation.
//! Local rules always run, even when the learned selector chooses to wait.
use fleetworks_vigil_runtime::watch::host_memory::{self, FileHosts};
use fleetworks_vigil_runtime::watch::intelligence::{Detector, Tick};
pub(crate) use fleetworks_vigil_runtime::watch::net;
use fleetworks_vigil_runtime::watch::{enrich, evidence, model};

#[cfg(feature = "embedded")]
pub use model::verify_model_replay;
#[cfg(feature = "embedded")]
pub use model::ModelReplayReport;

use std::path::Path;

use anyhow::ensure;
use anyhow::Result;
use chrono::Utc;
use fleetworks_contracts::evidence::{
    EvidenceCoverage, EvidenceMetadata, EvidenceProducer, VerificationState,
};
use fleetworks_contracts::watch::check::CorrelationRecheck;
use fleetworks_contracts::watch::intelligence::{Coverage, IntelligenceFrame};
use fleetworks_contracts::watch::nonempty;
use fleetworks_contracts::watch::sources::{
    SourceAvailability, SourceCatalog, SourceKind, SourceSelection,
};
use fleetworks_contracts::watch::Access;
use fleetworks_contracts::watch::Action;
use fleetworks_contracts::watch::Command;
use fleetworks_contracts::watch::Kind;
use fleetworks_contracts::watch::Observation;
use fleetworks_contracts::watch::Snapshot;

use crate::storage::repo::Repository;
use crate::storage::watch as store;
pub use crate::storage::watch::CaptureFence;

const HISTORY: usize = 2048;
const VIEW: usize = 512;
const WARNINGS: usize = 128;

/// Bind the reusable sampler to the registered owner's private job feed.
pub struct Sampler(fleetworks_vigil_runtime::watch::Sampler);

impl Sampler {
    pub fn new(repo: &Repository, owner: &str) -> Self {
        Self::scoped(repo, owner, true, true)
    }

    pub fn scoped(repo: &Repository, owner: &str, files: bool, network: bool) -> Self {
        Self(fleetworks_vigil_runtime::watch::Sampler::scoped(
            repo.watch_requests(),
            owner,
            files,
            network,
        ))
    }

    pub fn sample(&mut self, root: &Path) -> Vec<Observation> {
        self.0.sample(root)
    }

    pub fn available_sources() -> SourceCatalog {
        fleetworks_vigil_runtime::watch::source_catalog(None)
    }

    pub fn with_sources(repo: &Repository, owner: &str, sources: SourceSelection) -> Option<Self> {
        fleetworks_vigil_runtime::watch::Sampler::with_sources(
            repo.watch_requests(),
            owner,
            sources,
        )
        .map(Self)
    }

    pub fn catalog(&self) -> SourceCatalog {
        self.0.catalog()
    }
}

struct SourceProfile {
    epoch: u64,
    catalog: SourceCatalog,
    detector: Detector,
    frame: Option<IntelligenceFrame>,
}

/// The only persisted items are evidence, assessment receipts and aggregates.
/// Enabling collection or granting network access never survives a restart.
pub struct Session {
    repo: Repository,
    owner: String,
    recent: Vec<Observation>,
    file_hosts: FileHosts,
    hosts_after_id: u64,
    baseline_after_id: u64,
    access: Access,
    intelligence: enrich::Enrichment,
    source_profile: Option<SourceProfile>,
}

impl Session {
    pub async fn load(repo: &Repository, owner: &str) -> Result<Self> {
        let recent = store::latest(repo, owner, HISTORY).await?;
        Ok(Self {
            repo: repo.clone(),
            owner: owner.to_owned(),
            hosts_after_id: recent.last().map_or(0, |row| row.id),
            baseline_after_id: recent.last().map_or(0, |row| row.id),
            recent,
            file_hosts: FileHosts::default(),
            access: Access::Offline,
            intelligence: enrich::Enrichment::default(),
            source_profile: None,
        })
    }

    /// Largest committed observation ID at the point a new sampler starts.
    pub fn latest_observation_id(&self) -> u64 {
        self.recent.last().map_or(0, |row| row.id)
    }

    /// Start a fresh interface baseline at the same boundary shown to the user.
    pub fn begin_sampling(&mut self) -> u64 {
        self.end_sampling();
        self.baseline_after_id = self.latest_observation_id();
        self.baseline_after_id
    }

    pub fn begin_source_profile(&mut self, epoch: u64, catalog: SourceCatalog) {
        self.file_hosts = FileHosts::default();
        self.hosts_after_id = self.latest_observation_id();
        self.source_profile = Some(SourceProfile {
            epoch,
            catalog,
            detector: Detector::for_owner(&self.owner),
            frame: None,
        });
    }

    pub fn end_sampling(&mut self) {
        self.source_profile = None;
        self.file_hosts = FileHosts::default();
        self.hosts_after_id = self.latest_observation_id();
    }

    pub async fn record(&mut self, rows: Vec<Observation>) -> Result<()> {
        self.commit(rows, None, None).await
    }

    pub async fn record_sample(
        &mut self,
        rows: Vec<Observation>,
        catalog: SourceCatalog,
        at_ms: u64,
        fence: CaptureFence<'_>,
    ) -> Result<()> {
        self.commit(rows, Some((catalog, at_ms)), Some(fence)).await
    }

    async fn commit(
        &mut self,
        rows: Vec<Observation>,
        coverage: Option<(SourceCatalog, u64)>,
        fence: Option<CaptureFence<'_>>,
    ) -> Result<()> {
        ensure!(
            rows.len() <= store::MAX_BATCH,
            "Watch observation limit exceeded"
        );
        // Resolve out-of-window matches before changing the live cache. The
        // index is only a hint. Owner-scoped rows remain the evidence.
        let mut older = std::collections::BTreeMap::new();
        let mut candidates = Vec::with_capacity(rows.len());
        let mut rows = rows;
        let mut id = self.latest_observation_id();
        for row in &mut rows {
            id += 1;
            row.id = id;
        }
        for (i, row) in rows.iter().enumerate() {
            let mut candidate = None;
            for target in self.file_hosts.candidates(row) {
                if target <= self.hosts_after_id {
                    break;
                }
                let file = if self.recent.first().is_some_and(|first| target >= first.id) {
                    self.recent
                        .binary_search_by_key(&target, |record| record.id)
                        .ok()
                        .map(|index| &self.recent[index])
                } else {
                    // The same-batch source takes precedence in observe_with_file.
                    // Do not make a storage round trip for the superseded hint.
                    if rows[..i]
                        .iter()
                        .rev()
                        .any(|file| host_memory::matches(file, row))
                    {
                        break;
                    }
                    match older.entry(target) {
                        std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
                        std::collections::btree_map::Entry::Vacant(slot) => {
                            slot.insert(store::observation(&self.repo, &self.owner, target).await?)
                        }
                    }
                    .as_ref()
                };
                if file.is_some_and(|file| host_memory::matches(file, row)) {
                    candidate = Some(target);
                    break;
                }
            }
            candidates.push(candidate);
        }
        let start = self.recent.len();
        for (mut row, candidate) in rows.into_iter().zip(candidates) {
            if let Some(ip) = nonempty(&row.ip).or_else(|| nonempty(&row.host)) {
                if self.intelligence.matches(ip) {
                    row.warning
                        .get_or_insert_with(|| "Destination matches a listed IP range".into());
                }
            }
            let visible = self.recent.len().saturating_sub(HISTORY);
            let mut history = &self.recent[visible..];
            let after = match row.kind {
                Kind::Interface => self.baseline_after_id,
                Kind::Request | Kind::File => self.hosts_after_id,
                _ => 0,
            };
            if after != 0 {
                let start = history.partition_point(|old| old.id <= after);
                history = &history[start..];
            }
            let file = candidate.and_then(|target| {
                self.recent
                    .binary_search_by_key(&target, |record| record.id)
                    .ok()
                    .map(|i| &self.recent[i])
                    .or_else(|| older.get(&target).and_then(Option::as_ref))
            });
            evidence::observe_with_file(history, &mut row, file, &self.recent[start..]);
            self.recent.push(row);
        }
        // Keep uncommitted events out of the cache across cancellation.
        let mut pending = self.recent.split_off(start);
        let assessed = coverage.and_then(|(catalog, at_ms)| {
            let profile = self.source_profile.as_ref()?;
            let mut detector = profile.detector.clone();
            let frame = detector.assess(Tick {
                epoch: profile.epoch,
                cutoff_id: id,
                at_ms,
                file_coverage: source_coverage(&catalog, SourceKind::FileMetadata, &pending),
                network_coverage: source_coverage(&catalog, SourceKind::Interfaces, &pending),
                observations: &pending,
            });
            if let Some(anchor) = pending.last_mut() {
                anchor.intelligence = frame.clone();
            }
            Some(SourceProfile {
                epoch: profile.epoch,
                catalog,
                detector,
                frame,
            })
        });
        match fence {
            Some(fence) => store::append_scoped(&self.repo, &self.owner, &pending, fence).await?,
            None => store::append(&self.repo, &self.owner, &pending).await?,
        }
        if let Some(profile) = assessed {
            self.source_profile = Some(profile);
        }
        // Failed or cancelled appends cannot poison future rankings.
        for row in &pending {
            self.file_hosts.observe(row);
        }
        self.recent.extend(pending);
        let evict = self.recent.len().saturating_sub(HISTORY);
        self.recent.drain(..evict);
        Ok(())
    }

    async fn target(&self, id: u64) -> Result<Observation> {
        store::observation(&self.repo, &self.owner, id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Watch observation has expired"))
    }

    /// Verify availability and scope of the exact rows named by a retained frame.
    pub async fn recheck_correlation(&self, id: u64) -> Result<CorrelationRecheck> {
        let anchor = self.target(id).await?;
        let frame = anchor
            .intelligence
            .ok_or_else(|| anyhow::anyhow!("Correlation assessment unavailable"))?;
        let receipt = frame.correlation;
        let cutoff = receipt.metadata.cutoff;
        ensure!(cutoff.arrival_id == id, "Invalid correlation cutoff");
        ensure!(
            receipt.file_observation_ids.len() <= 8 && receipt.network_observation_ids.len() <= 8,
            "Correlation reference limit exceeded"
        );
        let mut files = Vec::new();
        let mut network = Vec::new();
        let mut expired = 0;
        let mut rejected = 0;
        for (source, ids, retained) in [
            (
                SourceKind::FileMetadata,
                receipt.file_observation_ids,
                &mut files,
            ),
            (
                SourceKind::Interfaces,
                receipt.network_observation_ids,
                &mut network,
            ),
        ] {
            for reference in ids {
                if reference == 0 || reference > cutoff.arrival_id || retained.contains(&reference)
                {
                    rejected += 1;
                    continue;
                }
                let Some(row) = store::observation(&self.repo, &self.owner, reference).await?
                else {
                    expired += 1;
                    continue;
                };
                let expected_kind = match source {
                    SourceKind::FileMetadata => matches!(row.kind, Kind::File | Kind::Removed),
                    SourceKind::Interfaces => row.kind == Kind::Interface,
                    _ => false,
                };
                if row.source == Some(source) && expected_kind && row.at_ms <= cutoff.event_time_ms
                {
                    retained.push(reference);
                } else {
                    rejected += 1;
                }
            }
        }
        let checked = (files.len() + network.len()) as u32;
        let (state, reason) = if rejected > 0 {
            (
                VerificationState::Rejected,
                "A reference falls outside the original source or cutoff",
            )
        } else if expired > 0 {
            (
                VerificationState::Unresolved,
                "Some original evidence has expired",
            )
        } else if checked == 0 {
            (
                VerificationState::Unresolved,
                "The interval has no retained observation references",
            )
        } else {
            (
                VerificationState::Verified,
                "The original observation references remain available",
            )
        };
        Ok(CorrelationRecheck {
            observation_id: id,
            checked_at_ms: Utc::now().timestamp_millis().max(0) as u64,
            file_observation_ids: files,
            network_observation_ids: network,
            metadata: EvidenceMetadata::new(
                "watch-correlation-reference-recheck-v1",
                EvidenceProducer::Deterministic,
                cutoff,
                EvidenceCoverage::new(checked, rejected, expired, 0),
            )
            .with_verification(state, reason),
        })
    }

    async fn recheck(&self, row: &Observation, action: Action) -> Result<String> {
        ensure!(
            row.eligible().contains(&action),
            "Check unavailable for this observation"
        );
        if action == Action::Wait {
            return Ok(evidence::check(&[], row, action).0);
        }
        let expected = row
            .decision
            .as_ref()
            .and_then(|decision| decision.inference.as_ref())
            .and_then(|receipt| receipt.history_rows)
            .map(usize::from);
        if expected.is_none() && action == Action::Baseline {
            return Ok("History unavailable · original baseline boundary unknown.".into());
        }
        let limit = expected.unwrap_or(HISTORY);
        let history = store::predecessors(&self.repo, &self.owner, row.id, limit).await?;
        if history.is_empty() && limit > 0 {
            return Ok("History unavailable · no earlier observations retained.".into());
        }
        let (result, links) = evidence::check(&history, row, action);
        if action == Action::LinkHost && links.is_empty() {
            if let Some(id) = row
                .decision
                .as_ref()
                .filter(|d| d.selected == action)
                .and_then(|d| d.related.first())
            {
                if let Some(source) = store::observation(&self.repo, &self.owner, *id).await? {
                    let (replayed, matched) = evidence::check(&[source], row, action);
                    if !matched.is_empty() {
                        return Ok(replayed);
                    }
                }
                return Ok("Original host-link evidence expired or unavailable.".into());
            }
        }
        Ok(match expected {
            None => format!("Partial history · original window unknown. {result}"),
            Some(total) if history.len() < total => format!(
                "Partial history · {} of {total} earlier observations retained. {result}",
                history.len()
            ),
            Some(_) => result,
        })
    }

    pub async fn command(&mut self, command: Command) -> Result<Option<String>> {
        let one_shot = matches!(
            command,
            Command::WindowRefresh | Command::WindowLookup { .. }
        );
        let result = match command {
            Command::Status
            | Command::Start
            | Command::Stop
            | Command::WindowStart { .. }
            | Command::WindowStartSources { .. }
            | Command::RecheckCorrelation { .. }
            | Command::WindowPulse { .. }
            | Command::WindowStop { .. } => return Ok(None),
            Command::Configure { access } => {
                self.access = access;
                return Ok(None);
            }
            Command::Review { id, reviewed } => {
                store::review(&self.repo, &self.owner, id, reviewed).await?;
                if let Some(row) = self.recent.iter_mut().find(|r| r.id == id) {
                    row.reviewed = reviewed;
                }
                return Ok(None);
            }
            Command::Run { id, action } => {
                let row = self.target(id).await?;
                self.recheck(&row, action).await?
            }
            Command::Refresh | Command::WindowRefresh => {
                ensure!(
                    one_shot || self.access != Access::Offline,
                    "Internet updates disabled"
                );
                match self.intelligence.refresh().await {
                    Ok(status) => status,
                    Err(error) => return Ok(Some(error.to_string())),
                }
            }
            Command::Lookup { id, sha256 } | Command::WindowLookup { id, sha256 } => {
                ensure!(
                    one_shot || self.access == Access::Review,
                    "Internet lookups disabled"
                );
                let row = self.target(id).await?;
                ensure!(
                    row.kind == Kind::File && row.sha256.as_deref() == Some(sha256.as_str()),
                    "Stale digest preview"
                );
                let detail = match self.intelligence.lookup(&row).await {
                    Ok(result) => result,
                    Err(error) => return Ok(Some(error.to_string())),
                };
                self.record(vec![Observation {
                    kind: Kind::Lookup,
                    at_ms: Utc::now().timestamp_millis().max(0) as u64,
                    subject: format!("Hash lookup for observation {id}"),
                    sha256: row.sha256,
                    detail: detail.clone(),
                    ..Observation::default()
                }])
                .await?;
                detail
            }
        };
        Ok(Some(result))
    }

    pub async fn snapshot(
        &self,
        enabled: bool,
        status: &str,
        result: Option<String>,
    ) -> Result<Snapshot> {
        let mut rows = store::warnings(&self.repo, &self.owner, WARNINGS).await?;
        let start = self.recent.len().saturating_sub(VIEW - rows.len());
        rows.extend_from_slice(&self.recent[start..]);
        rows.sort_by_key(|r| r.id);
        rows.dedup_by_key(|r| r.id);
        let hours = store::hours(&self.repo, &self.owner, 2048).await?;
        let profile = self.source_profile.as_ref().filter(|_| enabled);
        Ok(Snapshot {
            enabled,
            observations: rows,
            hours,
            status: status.to_owned(),
            access: self.access,
            feed: self.intelligence.status(),
            model: model::VERSION.into(),
            result,
            policy_inventory: Some(model::inventory()),
            session_after_id: None,
            source_catalog: Some(profile.map_or_else(Sampler::available_sources, |profile| {
                profile.catalog.clone()
            })),
            intelligence: profile.and_then(|profile| profile.frame.clone()),
            correlation_recheck: None,
        })
    }
}

fn source_coverage(catalog: &SourceCatalog, source: SourceKind, rows: &[Observation]) -> Coverage {
    match catalog.get(source).availability {
        SourceAvailability::Present if rows.iter().any(|row| row.source == Some(source)) => {
            Coverage::Present
        }
        SourceAvailability::Present => Coverage::MeasuredZero,
        SourceAvailability::Disabled => Coverage::Disabled,
        SourceAvailability::Unsupported => Coverage::Unsupported,
        SourceAvailability::Denied => Coverage::Denied,
        SourceAvailability::Partial => Coverage::Partial,
        SourceAvailability::Interrupted => Coverage::Interrupted,
        SourceAvailability::Starting => Coverage::NotSampled,
    }
}
