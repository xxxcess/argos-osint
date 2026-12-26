//! Embedded Watch history for a registered workstation.
//!
//! Store a bounded observation stream and a smaller independent warning stream.
//! Both use the repository transaction guard for this owner. Slots are internal
//! storage addresses. All external references use the monotonic observation ID.

use anyhow::{ensure, Result};
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::watch::Observation;
use surrealdb::types::{RecordId, SurrealValue};

use super::connect_registry::{self, RegistryAuthority};
use super::jobs;
use super::repo::Repository;
use super::tx::{self, RetryPolicy, Tx, TxError};

mod hours;
pub use hours::hours;

/// Additive schema applied by the same bootstrap as the other collections.
pub const SCHEMA: &str = include_str!("schema/watch.surql");

const HISTORY: i64 = 8192;
const WARNINGS: i64 = 256;
const MAX_BYTES: usize = 16 * 1024;
const MAX_READ: usize = 2048;
/// Maximum number of observations committed in a single transaction.
pub const MAX_BATCH: usize = 256;
const _: () = assert!(MAX_BATCH <= WARNINGS as usize && WARNINGS <= HISTORY);

#[derive(SurrealValue)]
struct Head {
    last_id: i64,
    next_slot: i64,
    next_warning: i64,
    latest_hour: i64,
}

#[derive(SurrealValue)]
struct Entry {
    id: RecordId,
    owner: String,
    warning_ring: bool,
    observation_id: i64,
    is_warning: bool,
    reviewed: bool,
    payload: String,
}

#[derive(SurrealValue)]
struct Stored {
    observation_id: i64,
    reviewed: bool,
    payload: String,
}

fn validate_owner(owner: &str) -> Result<()> {
    ensure!(!owner.trim().is_empty(), "missing Watch owner");
    Ok(())
}

impl Head {
    fn slot(&mut self, owner: &str, warning_ring: bool) -> RecordId {
        let (name, next, capacity) = if warning_ring {
            ("warnings", &mut self.next_warning, WARNINGS)
        } else {
            ("events", &mut self.next_slot, HISTORY)
        };
        let id = jobs::rid("watch_entry", &format!("{owner}/{name}/{next}"));
        *next = (*next + 1) % capacity;
        id
    }
}

/// Server-resolved registration and live lease for a native source profile.
#[derive(Clone, Copy)]
pub struct CaptureFence<'a> {
    pub authority: &'a RegistryAuthority,
    pub registration: &'a RegisteredContext,
    pub lease_active: &'a (dyn Fn() -> bool + Sync),
}

impl CaptureFence<'_> {
    async fn confirm(self, tx: &Tx, owner: &str) -> Result<(), TxError> {
        let unavailable = || TxError::Abort("Watch capture authority changed".into());
        if !(self.lease_active)() {
            return Err(unavailable());
        }
        let expected = self.registration;
        let current = connect_registry::validate_registration_in(
            tx,
            self.authority,
            &expected.registration_id,
            expected.registration_revision,
        )
        .await?;
        if current.workstation_id != owner || !current.same_request_context(expected) {
            return Err(unavailable());
        }
        super::native_pairing::check_installation_in(
            tx,
            self.authority.scope_id(),
            self.authority.credential_id(),
            self.authority.access_epoch(),
            None,
        )
        .await?;
        Ok(())
    }
}

/// Commit a complete batch and its decision records. IDs must increase within
/// the registered owner, including across restarts. A stale writer loses the
/// whole batch rather than replacing any previously committed evidence.
pub async fn append(repo: &Repository, owner: &str, rows: &[Observation]) -> Result<()> {
    append_inner(repo, owner, rows, None).await
}

pub async fn append_scoped(
    repo: &Repository,
    owner: &str,
    rows: &[Observation],
    fence: CaptureFence<'_>,
) -> Result<()> {
    append_inner(repo, owner, rows, Some(fence)).await
}

async fn append_inner(
    repo: &Repository,
    owner: &str,
    rows: &[Observation],
    fence: Option<CaptureFence<'_>>,
) -> Result<()> {
    validate_owner(owner)?;
    ensure!(rows.len() <= MAX_BATCH, "Watch batch too large");
    if rows.is_empty() {
        return Ok(());
    }

    let mut pending = Vec::with_capacity(rows.len());
    let mut previous = -1;
    for row in rows {
        let id = i64::try_from(row.id)?;
        ensure!(id > previous && !row.reviewed, "invalid Watch observation");
        let payload = serde_json::to_string(row)?;
        ensure!(payload.len() <= MAX_BYTES, "Watch observation too large");
        pending.push((id, row.warning.is_some(), payload));
        previous = id;
    }

    let pending = pending.as_slice();
    tx::run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        if let Some(fence) = fence {
            fence.confirm(&tx, owner).await?;
        }
        let guard = jobs::rid("watch_head", owner);
        let mut result = jobs::run(
            &tx,
            tx.query("SELECT last_id, next_slot, next_warning, latest_hour FROM ONLY $guard")
                .bind(("guard", guard.clone())),
        )
        .await?;
        let mut head = jobs::take::<Option<Head>>(&mut result, 0)?.unwrap_or(Head {
            last_id: -1,
            next_slot: 0,
            next_warning: 0,
            latest_hour: 0,
        });
        if head.last_id >= pending[0].0 {
            return Err(TxError::Abort("stale Watch batch".into()));
        }
        if !(0..HISTORY).contains(&head.next_slot) || !(0..WARNINGS).contains(&head.next_warning) {
            return Err(TxError::Abort("invalid Watch checkpoint".into()));
        }

        let latest_hour = hours::update(&tx, owner, head.latest_hour, rows).await?;
        let mut entries = Vec::with_capacity(pending.len());
        for &(observation_id, is_warning, ref payload) in pending {
            for warning_ring in [false, true] {
                if warning_ring && !is_warning {
                    continue;
                }
                entries.push(Entry {
                    id: head.slot(owner, warning_ring),
                    owner: owner.to_owned(),
                    warning_ring,
                    observation_id,
                    is_warning,
                    reviewed: false,
                    payload: payload.clone(),
                });
            }
        }
        jobs::run(
            &tx,
            tx.query(
                "UPSERT $guard SET last_id=$last, next_slot=$next, next_warning=$warning,
                      latest_hour=$latest RETURN NONE;
                 INSERT INTO watch_entry $rows ON DUPLICATE KEY UPDATE
                     observation_id=$input.observation_id, is_warning=$input.is_warning,
                     reviewed=false, payload=$input.payload RETURN NONE;",
            )
            .bind(("guard", guard))
            .bind(("last", previous))
            .bind(("next", head.next_slot))
            .bind(("warning", head.next_warning))
            .bind(("latest", latest_hour))
            .bind(("rows", entries)),
        )
        .await?;
        if fence.is_some_and(|fence| !(fence.lease_active)()) {
            return Err(TxError::Abort("Watch capture lease expired".into()));
        }
        Ok(())
    })
    .await?;
    Ok(())
}

/// Read up to 2,048 recent observations, ordered from oldest to newest.
pub async fn latest(repo: &Repository, owner: &str, limit: usize) -> Result<Vec<Observation>> {
    read(repo, owner, limit.min(MAX_READ), false, i64::MAX).await
}

/// Read up to 256 recent warning cases, ordered from oldest to newest.
pub async fn warnings(repo: &Repository, owner: &str, limit: usize) -> Result<Vec<Observation>> {
    read(repo, owner, limit.min(WARNINGS as usize), true, i64::MAX).await
}

/// Restore the bounded arrival window before a recheck, excluding later samples.
pub(crate) async fn predecessors(
    repo: &Repository,
    owner: &str,
    id: u64,
    limit: usize,
) -> Result<Vec<Observation>> {
    let through = i64::try_from(id)? - 1;
    read(repo, owner, limit.min(MAX_READ), false, through).await
}

async fn read(
    repo: &Repository,
    owner: &str,
    limit: usize,
    warning_ring: bool,
    through: i64,
) -> Result<Vec<Observation>> {
    validate_owner(owner)?;
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut response = repo
        .db()
        .query(
            "SELECT observation_id, reviewed, payload FROM watch_entry
             WHERE owner=$owner AND warning_ring=$warnings AND observation_id <= $through
             ORDER BY observation_id DESC LIMIT $limit",
        )
        .bind(("owner", owner.to_owned()))
        .bind(("warnings", warning_ring))
        .bind(("through", through))
        .bind(("limit", i64::try_from(limit)?))
        .await?
        .check()?;
    let rows: Vec<Stored> = response.take(0)?;
    rows.into_iter()
        .rev()
        .map(|row| {
            let mut event: Observation = serde_json::from_str(&row.payload)?;
            ensure!(
                i64::try_from(event.id)? == row.observation_id
                    && (!warning_ring || event.warning.is_some()),
                "invalid Watch entry"
            );
            event.reviewed = row.reviewed;
            Ok(event)
        })
        .collect()
}

/// Resolve a retained observation by registered owner and monotonic arrival ID.
pub async fn observation(repo: &Repository, owner: &str, id: u64) -> Result<Option<Observation>> {
    validate_owner(owner)?;
    let target = i64::try_from(id)?;
    let result = tx::run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        observation_in(&tx, owner, target).await
    })
    .await?;
    Ok(result.value)
}

pub(super) async fn observation_in(
    tx: &Tx,
    owner: &str,
    id: i64,
) -> Result<Option<Observation>, TxError> {
    #[derive(SurrealValue)]
    struct Exact {
        observation_id: i64,
        reviewed: bool,
        payload: String,
        warning_ring: bool,
    }
    let mut response = jobs::run(
        tx,
        tx.query(
            "SELECT observation_id, reviewed, payload, warning_ring FROM watch_entry
             WHERE owner=$owner AND observation_id=$target
             ORDER BY warning_ring DESC LIMIT 1",
        )
        .bind(("owner", owner.to_owned()))
        .bind(("target", id)),
    )
    .await?;
    jobs::take::<Vec<Exact>>(&mut response, 0)?
        .into_iter()
        .next()
        .map(|row| {
            let broken = || TxError::Abort("invalid Watch entry".into());
            let mut observation: Observation =
                serde_json::from_str(&row.payload).map_err(|_| broken())?;
            if i64::try_from(observation.id).ok() != Some(row.observation_id)
                || row.warning_ring && observation.warning.is_none()
            {
                return Err(broken());
            }
            observation.reviewed = row.reviewed;
            Ok(observation)
        })
        .transpose()
}

/// Review or reopen an existing warning atomically across both retained streams.
/// Missing, expired, non-warning and foreign events all return the same error.
pub async fn review(repo: &Repository, owner: &str, id: u64, reviewed: bool) -> Result<()> {
    validate_owner(owner)?;
    let target = i64::try_from(id)?;
    tx::run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        let mut result = jobs::run(
            &tx,
            tx.query(
                "UPDATE watch_entry SET reviewed=$reviewed
                 WHERE owner=$owner AND observation_id=$target AND is_warning=true RETURN VALUE id",
            )
            .bind(("owner", owner.to_owned()))
            .bind(("target", target))
            .bind(("reviewed", reviewed)),
        )
        .await?;
        if jobs::take::<Vec<RecordId>>(&mut result, 0)?.is_empty() {
            return Err(TxError::Abort("Watch warning unavailable".into()));
        }
        Ok(())
    })
    .await?;
    Ok(())
}
