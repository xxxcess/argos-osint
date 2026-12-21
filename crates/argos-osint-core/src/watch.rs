//! Embedded Watch. One sampler belongs to an explicitly enabled workstation.
//! Local rules always run, even when the learned selector chooses to wait.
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
use fleetworks_contracts::watch::nonempty;
use fleetworks_contracts::watch::Access;
use fleetworks_contracts::watch::Action;
use fleetworks_contracts::watch::Command;
use fleetworks_contracts::watch::Kind;
use fleetworks_contracts::watch::Observation;
use fleetworks_contracts::watch::Snapshot;

use crate::storage::repo::Repository;
use crate::storage::watch as store;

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
}

/// The only persisted items are evidence, decision records and aggregates.
/// Enabling collection or granting network access never survives a restart.
pub struct Session {
    repo: Repository,
    owner: String,
    recent: Vec<Observation>,
    baseline_after_id: u64,
    access: Access,
    intelligence: enrich::Enrichment,
}

impl Session {
    pub async fn load(repo: &Repository, owner: &str) -> Result<Self> {
        let recent = store::latest(repo, owner, HISTORY).await?;
        Ok(Self {
            repo: repo.clone(),
            owner: owner.to_owned(),
            baseline_after_id: recent.last().map_or(0, |row| row.id),
            recent,
            access: Access::Offline,
            intelligence: enrich::Enrichment::default(),
        })
    }

    /// Largest committed observation ID at the point a new sampler starts.
    pub fn latest_observation_id(&self) -> u64 {
        self.recent.last().map_or(0, |row| row.id)
    }

    /// Start a fresh interface baseline at the same boundary shown to the user.
    pub fn begin_sampling(&mut self) -> u64 {
        self.baseline_after_id = self.latest_observation_id();
        self.baseline_after_id
    }

    pub async fn record(&mut self, mut rows: Vec<Observation>) -> Result<()> {
        ensure!(
            rows.len() <= store::MAX_BATCH,
            "Watch observation limit exceeded"
        );
        let start = self.recent.len();
        let mut id = self.latest_observation_id();
        for mut row in rows.drain(..) {
            id += 1;
            row.id = id;
            if let Some(ip) = nonempty(&row.ip).or_else(|| nonempty(&row.host)) {
                if self.intelligence.matches(ip) {
                    row.warning
                        .get_or_insert_with(|| "Destination matches a listed IP range".into());
                }
            }
            let visible = self.recent.len().saturating_sub(HISTORY);
            let mut history = &self.recent[visible..];
            if row.kind == Kind::Interface {
                let start = history.partition_point(|old| old.id <= self.baseline_after_id);
                history = &history[start..];
            }
            evidence::observe(history, &mut row);
            self.recent.push(row);
        }
        // Keep uncommitted events out of the cache across cancellation.
        let pending = self.recent.split_off(start);
        store::append(&self.repo, &self.owner, &pending).await?;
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
        let result = evidence::check(&history, row, action).0;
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
        })
    }
}
