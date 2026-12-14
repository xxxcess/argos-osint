//! Embedded Watch. One sampler belongs to an explicitly enabled workstation.
//! Local rules always run, even when the learned selector chooses to wait.
#[cfg(unix)]
mod disk;
mod enrich;
mod evidence;
mod model;
pub(crate) mod net;

use std::path::Path;

use anyhow::ensure;
use anyhow::Result;
use chrono::Utc;
use fleetworks_contracts::watch::nonempty;
use fleetworks_contracts::watch::Access;
use fleetworks_contracts::watch::Command;
use fleetworks_contracts::watch::Kind;
use fleetworks_contracts::watch::Observation;
use fleetworks_contracts::watch::Snapshot;

use crate::storage::repo::Repository;
use crate::storage::watch as store;

const HISTORY: usize = 2048;
const VIEW: usize = 512;
const WARNINGS: usize = 128;

fn now_ms() -> u64 {
    Utc::now().timestamp_millis().max(0) as u64
}

/// Lives exclusively on the blocking pool between ticks. The caller must
/// revalidate the original registration before sampling and before committing.
pub struct Sampler {
    #[cfg(unix)]
    files: disk::Collector,
    network: net::Collector,
}

impl Sampler {
    pub fn new(repo: &Repository, owner: &str) -> Self {
        Self {
            #[cfg(unix)]
            files: disk::Collector::default(),
            network: net::Collector::subscribe(repo, owner),
        }
    }

    pub fn sample(&mut self, root: &Path) -> Vec<Observation> {
        let now = now_ms();
        let mut rows = self.network.sample(now);
        #[cfg(unix)]
        rows.extend(self.files.sample(root, now));
        rows
    }
}

/// The only persisted items are evidence, decision records and aggregates.
/// Enabling collection or granting network access never survives a restart.
pub struct Session {
    repo: Repository,
    owner: String,
    recent: Vec<Observation>,
    access: Access,
    intelligence: enrich::Enrichment,
}

impl Session {
    pub async fn load(repo: &Repository, owner: &str) -> Result<Self> {
        let recent = store::latest(repo, owner, HISTORY).await?;
        Ok(Self {
            repo: repo.clone(),
            owner: owner.to_owned(),
            recent,
            access: Access::Offline,
            intelligence: enrich::Enrichment::default(),
        })
    }

    /// Largest committed observation ID at the point a new sampler starts.
    pub fn latest_observation_id(&self) -> u64 {
        self.recent.last().map_or(0, |row| row.id)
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
            evidence::observe(&self.recent[visible..], &mut row);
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

    /// Resolve retained warnings as well as recent observations by ID.
    async fn target(&self, id: u64) -> Result<Observation> {
        if let Some(row) = self.recent.iter().find(|r| r.id == id) {
            return Ok(row.clone());
        }
        store::warnings(&self.repo, &self.owner, WARNINGS)
            .await?
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| anyhow::anyhow!("Watch observation has expired"))
    }

    pub async fn command(&mut self, command: Command) -> Result<Option<String>> {
        let result = match command {
            Command::Status | Command::Start | Command::Stop => return Ok(None),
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
                ensure!(
                    row.eligible().contains(&action),
                    "Check unavailable for this observation"
                );
                let before = self.recent.partition_point(|r| r.id < id);
                evidence::check(&self.recent[..before], &row, action).0
            }
            Command::Refresh => {
                ensure!(self.access != Access::Offline, "Internet updates disabled");
                match self.intelligence.refresh().await {
                    Ok(status) => status,
                    Err(error) => return Ok(Some(error.to_string())),
                }
            }
            Command::Lookup { id, sha256 } => {
                ensure!(self.access == Access::Review, "Internet lookups disabled");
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
                    at_ms: now_ms(),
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
            session_after_id: None,
        })
    }
}
