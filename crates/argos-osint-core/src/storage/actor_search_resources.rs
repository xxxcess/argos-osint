//! Deployment-wide source backpressure and bounded retired-event collection.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use chrono::DateTime;
use chrono::Duration;
use chrono::Utc;
use fleetworks_contracts::actor_index::ActorIndexLimits;
use fleetworks_contracts::actor_index::ActorIndexPressure;
use fleetworks_contracts::actor_index::ActorIndexStatus;
use surrealdb::types::SurrealValue;

use super::control_in;
use super::guard;
use super::instant;
use super::invalid;
use super::jobs;
use super::run_tx;
use super::Control;
use super::Lease;
use super::Repository;
use super::RetryPolicy;
use super::Tx;
use super::TxError;

/// `pressure_reason` while the index sits at its floor so an incomplete
/// upstream seed can use the resources. Delivery honors it, the seed never waits on it.
pub const UPSTREAM_PRIORITY: &str = "upstream_priority";
/// A pressure sample older than this no longer describes the process.
const PRESSURE_STALE_SECS: i64 = 30;
/// Minimum interval between steady active-work `pressure_observed_at` writes.
const PRESSURE_REWRITE_INTERVAL_SECS: i64 = 10;

/// The resource that is still above its resume line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TightResource {
    Memory,
    Disk,
}

/// Tight means RSS above the resume line or free disk below its resume line.
/// A missing reading is never tight; it stays a measurement-unavailable pause.
fn tight_resource(
    limits: &ActorIndexLimits,
    pressure: &ActorIndexPressure,
) -> Option<TightResource> {
    let (resident, disk_free) = (pressure.resident_bytes?, pressure.disk_free_bytes?);
    if resident > limits.memory_resume_bytes {
        Some(TightResource::Memory)
    } else if disk_free < limits.disk_resume_free_bytes {
        Some(TightResource::Disk)
    } else {
        None
    }
}

/// An open cause is a seed that has committed events the index cannot yet
/// finish without its remaining chunks.
async fn upstream_incomplete(repo: &Repository) -> Result<bool, TxError> {
    let mut response = repo
        .db()
        .query("RETURN array::len((SELECT VALUE id FROM actor_search_cause WHERE done = false AND closed = false LIMIT 1)) > 0")
        .await?
        .check()?;
    Ok(response.take::<Option<bool>>(0)? == Some(true))
}

/// How long initial catch-up yields to an upstream seed that is in admission.
pub const UPSTREAM_ADMISSION_GRACE: std::time::Duration = std::time::Duration::from_secs(120);

/// Whether the actor seed has an open checkpoint and an attempt that is queued
/// to run now or running, but has not yet taken the source lease. That is a
/// resumed seed after a restart: it needs admission before the index starts.
/// A seed waiting out a retry delay, or one that is paused, failed or done, is not.
pub async fn upstream_in_admission(repo: &Repository, now: DateTime<Utc>) -> Result<bool, TxError> {
    #[derive(SurrealValue)]
    struct SeedHead {
        status: String,
        lease_until: String,
    }
    let mut response = repo
        .db()
        .query(
            "SELECT status, lease_until FROM ONLY brain_actor_seed:catalog;
             SELECT VALUE job_id FROM ONLY setup_resource:actor_catalog;",
        )
        .await?
        .check()?;
    let seed = response.take::<Option<SeedHead>>(0)?;
    let job_id = response.take::<Option<String>>(1)?.unwrap_or_default();
    let open_checkpoint = match seed {
        Some(seed) => match seed.status.as_str() {
            "paused" | "failed" => true,
            // A crashed attempt leaves `running` behind until its lease lapses.
            "running" => !seed.lease_until.is_empty() && instant(&seed.lease_until)? <= now,
            _ => false,
        },
        None => false,
    };
    if !open_checkpoint || job_id.is_empty() {
        return Ok(false);
    }
    let mut response = repo
        .db()
        .query(
            "SELECT VALUE state FROM ONLY $job;
             RETURN array::len((SELECT VALUE id FROM task WHERE job = $job AND (state = 'running' OR (state = 'queued' AND next_eligible_at <= <datetime>$now)) LIMIT 1)) > 0;",
        )
        .bind(("job", jobs::rid("job", &job_id)))
        .bind(("now", now.to_rfc3339()))
        .await?
        .check()?;
    let state = response.take::<Option<String>>(0)?;
    let runnable = response.take::<Option<bool>>(1)? == Some(true);
    Ok(matches!(state.as_deref(), Some("queued" | "running")) && runnable)
}

/// The coordinator's bounded grace for initial catch-up. It opens when an
/// upstream attempt is first seen in admission and never renews while that
/// attempt stays there, so a seed that never gets admitted cannot hold the
/// index past the window.
pub struct UpstreamHold {
    grace: Duration,
    since: Option<DateTime<Utc>>,
}

impl UpstreamHold {
    pub fn new(grace: std::time::Duration) -> Self {
        Self {
            grace: Duration::from_std(grace).unwrap_or(Duration::zero()),
            since: None,
        }
    }

    /// True while catch-up must yield. The hold ends when the seed reaches the
    /// source lease or fails (not in admission), or when the window ends.
    pub async fn holds(&mut self, repo: &Repository, now: DateTime<Utc>) -> Result<bool, TxError> {
        if !upstream_in_admission(repo, now).await? {
            self.since = None;
            return Ok(false);
        }
        let since = *self.since.get_or_insert(now);
        Ok(now - since < self.grace)
    }
}

/// The elected coordinator publishes measured service evidence once per status
/// observation. A source producer cannot multiply an index budget by workspace.
pub async fn observe_resources(
    repo: &Repository,
    lease: &Lease,
    status: &ActorIndexStatus,
    now: DateTime<Utc>,
) -> Result<(), TxError> {
    observe_resources_holding(repo, lease, status, now, false).await
}

/// [`observe_resources`] with the upstream hold: `hold_upstream` puts the index
/// at the same floor as upstream pressure (`upstream_priority`) without tight
/// resources. Delivery uses that hold to defer prepared pages during seed admission.
pub async fn observe_resources_holding(
    repo: &Repository,
    lease: &Lease,
    status: &ActorIndexStatus,
    now: DateTime<Utc>,
    hold_upstream: bool,
) -> Result<(), TxError> {
    status
        .limits
        .validate()
        .map_err(|_| invalid("actor_index_limits_invalid"))?;
    let limits = serde_json::to_string(&status.limits)
        .map_err(|_| invalid("actor_index_limits_encoding"))?;
    let pressure = status.pressure.as_ref();
    // A missing OS reading is explicit missing evidence, never guessed free
    // capacity. The service still makes the final write admission decision.
    let reason = match pressure {
        Some(value) if value.resident_bytes.is_some() && value.disk_free_bytes.is_some() => {
            if value.paused {
                value
                    .reason_code
                    .clone()
                    .unwrap_or_else(|| "resource_pressure".into())
            } else {
                String::new()
            }
        }
        _ => "resource_measurement_unavailable".into(),
    };
    #[derive(SurrealValue)]
    struct ObservedControl {
        deployment_id: String,
        source_epoch: String,
        index_generation: String,
        lease_owner: String,
        lease_epoch: i64,
        lease_until: String,
        effective_limits_json: String,
        pressure_paused: bool,
        pressure_reason: String,
        pressure_observed_at: String,
        backlog_paused: bool,
        backfill_complete: bool,
        pending_json: String,
        next_sequence: i64,
        acknowledged_sequence: i64,
        blocked: bool,
    }
    #[derive(SurrealValue)]
    struct ObservedRebuild {
        phase: String,
        reason_code: String,
    }
    let mut current = repo
        .db()
        .query(
            "SELECT deployment_id, source_epoch, index_generation, lease_owner, lease_epoch,
                <string>lease_until AS lease_until, effective_limits_json, pressure_paused,
                pressure_reason, pressure_observed_at, backlog_paused, backfill_complete,
                pending_json, next_sequence, acknowledged_sequence, blocked
             FROM ONLY actor_search_control:catalog;
             SELECT phase, reason_code FROM ONLY actor_search_rebuild:catalog;
             SELECT VALUE status FROM ONLY brain_actor_seed:catalog;
             RETURN array::len((SELECT VALUE id FROM actor_search_event LIMIT 1)) > 0;
             RETURN array::len((SELECT VALUE id FROM actor_search_cause WHERE done = false LIMIT 1)) > 0;",
        )
        .await?
        .check()?;
    let observed = current.take::<Option<ObservedControl>>(0)?;
    let rebuild = current.take::<Option<ObservedRebuild>>(1)?;
    let seed_status = current.take::<Option<String>>(2)?;
    let has_outbox_events = current.take::<Option<bool>>(3)?.unwrap_or(true);
    let has_incomplete_causes = current.take::<Option<bool>>(4)?.unwrap_or(true);
    // The upstream seed goes first: while it is incomplete and the process is
    // tight, the index throttles to its floor whatever the service itself saw.
    // A seed blocked on a full backlog needs the index to drain, so it never yields then.
    let throttle = !status
        .active
        .as_ref()
        .is_some_and(|active| active.source_complete)
        && !observed
            .as_ref()
            .is_some_and(|observed| observed.backlog_paused)
        && (hold_upstream
            || (has_incomplete_causes
                && pressure.is_some_and(|value| tight_resource(&status.limits, value).is_some())
                && upstream_incomplete(repo).await?));
    let reason = if throttle {
        UPSTREAM_PRIORITY.to_owned()
    } else {
        reason
    };
    if let Some(observed) = observed {
        let lease_matches = observed.lease_owner == lease.owner
            && observed.lease_epoch == lease.epoch as i64
            && instant(&observed.lease_until)? > now;
        let identity_matches_or_unset = observed.deployment_id.is_empty()
            || (observed.deployment_id == status.deployment_id
                && observed.source_epoch == status.source_epoch);
        let generation_matches = status.active.as_ref().is_some_and(|active| {
            !observed.index_generation.is_empty() && observed.index_generation == active.generation
        });
        let policy_matches = observed.effective_limits_json == limits
            && observed.pressure_paused == !reason.is_empty()
            && observed.pressure_reason == reason
            && !observed.pressure_observed_at.is_empty();
        let active_rebuild = rebuild.as_ref().is_some_and(|rebuild| {
            !matches!(
                rebuild.phase.as_str(),
                "" | "idle" | "complete" | "completed" | "failed"
            ) && rebuild.reason_code != "reindex_job_not_active"
        });
        let active_seed = matches!(seed_status.as_deref(), Some("running" | "paused"));
        let outbox_idle = observed.backfill_complete
            && observed.pending_json.is_empty()
            && observed.acknowledged_sequence == observed.next_sequence
            && !observed.backlog_paused
            && !observed.blocked
            && !has_outbox_events
            && !has_incomplete_causes;
        if reason.is_empty()
            && lease_matches
            && !observed.deployment_id.is_empty()
            && observed.deployment_id == status.deployment_id
            && observed.source_epoch == status.source_epoch
            && generation_matches
            && policy_matches
            && instant(&observed.pressure_observed_at).is_ok()
            && outbox_idle
            && !active_rebuild
            && !active_seed
        {
            // Healthy idle steady-state: skip WAL writes until pressure, seed,
            // rebuild, outbox, or lease ownership state changes.
            return Ok(());
        }
        if lease_matches && identity_matches_or_unset && policy_matches {
            // Coalesce samples with the same admission decision. Changing
            // timestamps and numeric readings do not require another write
            // under the source's coordinator guard within this window.
            if let Ok(observed_at) = instant(&observed.pressure_observed_at) {
                let age = now - observed_at;
                if age >= Duration::zero()
                    && age < Duration::seconds(PRESSURE_REWRITE_INTERVAL_SECS)
                {
                    return Ok(());
                }
            }
        }
    }
    let pressure_json = serde_json::to_string(&status.pressure)
        .map_err(|_| invalid("actor_index_pressure_encoding"))?;
    run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let limits=limits.clone();let reason=reason.clone();let pressure_json=pressure_json.clone();
        async move {
            let throttled = reason == UPSTREAM_PRIORITY;
            guard(&tx).await?;let control=control_in(&tx).await?;
            if control.lease_owner!=lease.owner||control.lease_epoch!=lease.epoch as i64||instant(&control.lease_until)?<=now {return Err(invalid("actor_index_lease_lost"));}
            if !control.deployment_id.is_empty()&&(control.deployment_id!=status.deployment_id||control.source_epoch!=status.source_epoch) {return Err(invalid("actor_index_source_identity_mismatch"));}
            // The throttle's start survives repeated observations so the seed can
            // tell how long the index has already yielded.
            let since = match (throttled, control.upstream_priority_since.is_empty()) {
                (false, _) => String::new(),
                (true, true) => now.to_rfc3339(),
                (true, false) => control.upstream_priority_since.clone(),
            };
            jobs::run(&tx,tx.query("UPDATE actor_search_control:catalog SET effective_limits_json=$limits,pressure_json=$pressure,pressure_paused=$paused,pressure_reason=$reason,pressure_observed_at=$now,upstream_priority_since=$since RETURN NONE")
                .bind(("limits",limits)).bind(("pressure",pressure_json)).bind(("paused",!reason.is_empty())).bind(("reason",reason)).bind(("now",now.to_rfc3339())).bind(("since",since))).await?;
            Ok(())
        }
    }).await?;
    Ok(())
}

pub(super) fn limits(control: &super::Control) -> Result<ActorIndexLimits, TxError> {
    let limits = if control.effective_limits_json.is_empty() {
        ActorIndexLimits::default()
    } else {
        serde_json::from_str(&control.effective_limits_json)
            .map_err(|_| invalid("actor_index_limits_invalid"))?
    };
    limits
        .validate()
        .map_err(|_| invalid("actor_index_limits_invalid"))?;
    Ok(limits)
}

fn bulk_pause_reason(control: &Control, now: DateTime<Utc>) -> Result<(&str, bool), TxError> {
    let limits = limits(control)?;
    let backlog = (control.next_sequence - control.acknowledged_sequence) as u64;
    let backlog_paused = if control.backlog_paused {
        backlog > limits.backlog_resume_events
    } else {
        backlog >= limits.backlog_pause_events
    };
    let stale = !control.pressure_observed_at.is_empty()
        && (now - instant(&control.pressure_observed_at)?).num_seconds() > PRESSURE_STALE_SECS;
    let reason = if backlog_paused {
        "actor_index_backlog"
    } else if stale {
        "actor_index_pressure_stale"
    } else if control.pressure_paused && control.pressure_reason != UPSTREAM_PRIORITY {
        // The index yields to the seed; its floor never pauses the seed.
        &control.pressure_reason
    } else {
        ""
    };
    Ok((reason, backlog_paused))
}

/// Whether a fresh upstream priority sample applies to delivery.
/// A full backlog lifts the floor so the index can drain.
pub(super) fn upstream_throttled(control: &Control, now: DateTime<Utc>) -> Result<bool, TxError> {
    if !control.pressure_paused
        || control.backlog_paused
        || control.pressure_reason != UPSTREAM_PRIORITY
        || control.pressure_observed_at.is_empty()
    {
        return Ok(false);
    }
    Ok((now - instant(&control.pressure_observed_at)?).num_seconds() <= PRESSURE_STALE_SECS)
}

/// The resource still tight once the index has yielded for a whole cooldown.
/// `None` means the seed keeps going: the index is not throttled, has not had
/// its cooldown yet, or its evidence is stale. This bounds the seed's wait on
/// the index so neither side waits on the other forever.
pub async fn persisted_upstream_pressure(
    repo: &Repository,
    now: DateTime<Utc>,
) -> Result<Option<TightResource>, TxError> {
    #[derive(SurrealValue)]
    struct Observed {
        pressure_reason: String,
        pressure_observed_at: String,
        pressure_json: String,
        effective_limits_json: String,
        upstream_priority_since: String,
    }
    let mut response = repo
        .db()
        .query("SELECT pressure_reason, pressure_observed_at, pressure_json, effective_limits_json, upstream_priority_since FROM ONLY actor_search_control:catalog")
        .await?
        .check()?;
    let Some(observed) = response.take::<Option<Observed>>(0)? else {
        return Ok(None);
    };
    if observed.pressure_reason != UPSTREAM_PRIORITY
        || observed.upstream_priority_since.is_empty()
        || observed.pressure_observed_at.is_empty()
    {
        return Ok(None);
    }
    let limits: ActorIndexLimits = serde_json::from_str(&observed.effective_limits_json)
        .map_err(|_| invalid("actor_index_limits_invalid"))?;
    if (now - instant(&observed.pressure_observed_at)?).num_seconds() > PRESSURE_STALE_SECS
        || now - instant(&observed.upstream_priority_since)?
            < Duration::milliseconds(i64::from(limits.cooldown_ms))
    {
        return Ok(None);
    }
    let pressure: Option<ActorIndexPressure> = serde_json::from_str(&observed.pressure_json)
        .map_err(|_| invalid("actor_index_pressure_encoding"))?;
    Ok(pressure.and_then(|pressure| tight_resource(&limits, &pressure)))
}

/// Check source capacity under the guard held through the chunk's outbox write.
/// The successful chunk renews the source lease with its committed checkpoint.
pub(crate) async fn check_bulk_capacity_in(
    tx: &Tx,
    owner: &str,
    now: DateTime<Utc>,
) -> Result<bool, TxError> {
    guard(tx).await?;
    let control = control_in(tx).await?;
    let (reason, backlog_paused) = bulk_pause_reason(&control, now)?;
    if !reason.is_empty() || backlog_paused != control.backlog_paused {
        jobs::run(
            tx,
            tx.query(
                "IF $reason != '' {
                    IF (SELECT VALUE owner FROM ONLY brain_actor_seed:catalog) != $owner OR (SELECT VALUE status FROM ONLY brain_actor_seed:catalog) != 'running' { THROW 'actor seed lease changed'; };
                    UPDATE brain_actor_seed:catalog SET index_pause_reason=$reason,lease_until=$until,updated_at=$now RETURN NONE;
                };
                IF $changed { UPDATE actor_search_control:catalog SET backlog_paused=$backlog RETURN NONE; };",
            )
            .bind(("owner", owner.to_owned()))
            .bind(("reason", reason.to_owned()))
            .bind(("until", (now + Duration::minutes(5)).to_rfc3339()))
            .bind(("now", now.to_rfc3339()))
            .bind(("changed", backlog_paused != control.backlog_paused))
            .bind(("backlog", backlog_paused)),
        )
        .await?;
    }
    Ok(reason.is_empty())
}

/// Wait only at a committed seed chunk boundary. Keep the existing source
/// ownership lease alive while pressure pauses work; cancellation remains real.
pub async fn await_bulk_capacity(
    repo: &Repository,
    owner: &str,
    cancel: &AtomicBool,
) -> Result<(), TxError> {
    await_bulk_capacity_in(repo, owner, cancel, None).await
}

pub(crate) async fn await_bulk_capacity_claimed(
    repo: &Repository,
    owner: &str,
    cancel: &AtomicBool,
    execution: &crate::storage::actor_catalog::SeedExecution,
) -> Result<(), TxError> {
    await_bulk_capacity_in(repo, owner, cancel, Some(execution)).await
}

async fn await_bulk_capacity_in(
    repo: &Repository,
    owner: &str,
    cancel: &AtomicBool,
    execution: Option<&crate::storage::actor_catalog::SeedExecution>,
) -> Result<(), TxError> {
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(invalid("actor_seed_cancelled"));
        }
        let now = Utc::now();
        let waiting=run_tx(repo.db(),RetryPolicy::default(),|tx|async move {
            if let Some(execution)=execution {execution.check_in(&tx,cancel).await?;}
            guard(&tx).await?;let control=control_in(&tx).await?;
            let (reason, backlog_paused)=bulk_pause_reason(&control,now)?;
            jobs::run(&tx,tx.query("IF (SELECT VALUE owner FROM ONLY brain_actor_seed:catalog)!=$owner OR (SELECT VALUE status FROM ONLY brain_actor_seed:catalog)!='running' {THROW 'actor seed lease changed';};
                UPDATE brain_actor_seed:catalog SET index_pause_reason=$reason,lease_until=$until,updated_at=$now RETURN NONE;
                UPDATE actor_search_control:catalog SET backlog_paused=$backlog RETURN NONE")
                .bind(("owner",owner.to_owned())).bind(("reason",reason.to_owned())).bind(("until",(now+Duration::minutes(5)).to_rfc3339())).bind(("now",now.to_rfc3339())).bind(("backlog",backlog_paused))).await?;
            if let Some(execution)=execution {execution.check_in(&tx,cancel).await?;}
            Ok(!reason.is_empty())
        }).await?.value;
        if !waiting {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

/// A shadow promotion may acknowledge millions of rows at once. Delete at most
/// one bounded keyset page per coordinator turn, never an unbounded range.
pub(super) async fn prune_in(tx: &Tx, through: i64) -> Result<(), TxError> {
    prune_in_bounded(tx, through, 500).await
}

pub(super) async fn prune_in_bounded(tx: &Tx, through: i64, limit: i64) -> Result<(), TxError> {
    jobs::run(tx,tx.query("LET $expired=(SELECT VALUE id FROM actor_search_event WITH INDEX actor_search_event_sequence WHERE sequence<=$through ORDER BY sequence LIMIT $limit); DELETE $expired RETURN NONE;")
        .bind(("through",through)).bind(("limit",limit))).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "embedded")]
    use super::*;

    #[cfg(feature = "embedded")]
    async fn embedded_repo_and_status() -> (tempfile::TempDir, Repository, ActorIndexStatus) {
        use fleetworks_contracts::actor_index::ActorIndexGeneration;
        use fleetworks_contracts::actor_index::ACTOR_INDEX_ANALYZER;
        use fleetworks_contracts::actor_index::ACTOR_INDEX_PROTOCOL;
        use fleetworks_contracts::actor_index::ACTOR_INDEX_SCHEMA;

        use crate::storage::bootstrap;
        use crate::storage::open::Target;

        let dir = tempfile::tempdir().expect("tempdir");
        let repo = Repository::connect(
            &Target::Embedded {
                path: dir.path().join("db"),
            },
            "fixture",
            "fixture",
        )
        .await
        .expect("embedded repository");
        bootstrap::ensure_network_identity(repo.db())
            .await
            .expect("network identity");
        let mut resp = repo
            .db()
            .query("SELECT VALUE instance_id FROM ONLY storage_meta:identity")
            .await
            .expect("identity query")
            .check()
            .expect("identity check");
        let deployment_id: String = resp
            .take::<Option<String>>(0)
            .expect("decode identity")
            .expect("deployment_id");
        let status = ActorIndexStatus {
            protocol: ACTOR_INDEX_PROTOCOL,
            deployment_id,
            source_epoch: "fixture-source".into(),
            schema_version: ACTOR_INDEX_SCHEMA,
            analyzer_version: ACTOR_INDEX_ANALYZER,
            tantivy_version: "0.27.0".into(),
            index_format_version: 7,
            active: Some(ActorIndexGeneration {
                generation: "g1".into(),
                committed_checkpoint: 0,
                visible_checkpoint: 0,
                source_complete: true,
                writer_epoch: 0,
            }),
            visible_documents: None,
            rebuilding: None,
            retained_generations: 0,
            retained_generation_ids: Vec::new(),
            manifest_checksum: None,
            recovery_available: false,
            limits: ActorIndexLimits::default(),
            pressure: Some(ActorIndexPressure {
                resident_bytes: Some(64 * 1024 * 1024),
                disk_free_bytes: Some(1024 * 1024 * 1024),
                query_ewma_ms: 1,
                commit_ewma_ms: 1,
                paused: false,
                reason_code: None,
                observed_at_unix_ms: 0,
            }),
            state: "ready".into(),
            reason_code: None,
        };
        (dir, repo, status)
    }

    #[cfg(feature = "embedded")]
    async fn control_revision(repo: &Repository) -> i64 {
        let mut resp = repo
            .db()
            .query("SELECT VALUE revision FROM ONLY actor_search_control:catalog")
            .await
            .expect("revision query")
            .check()
            .expect("revision check");
        resp.take::<Option<i64>>(0)
            .expect("decode revision")
            .expect("control revision")
    }

    #[cfg(feature = "embedded")]
    async fn pressure_snapshot(repo: &Repository) -> (bool, String, String) {
        #[derive(SurrealValue)]
        struct Snapshot {
            pressure_paused: bool,
            pressure_reason: String,
            pressure_observed_at: String,
        }
        let mut resp = repo
            .db()
            .query("SELECT pressure_paused, pressure_reason, pressure_observed_at FROM ONLY actor_search_control:catalog")
            .await
            .expect("pressure query")
            .check()
            .expect("pressure check");
        let s: Snapshot = resp
            .take::<Option<Snapshot>>(0)
            .expect("decode pressure")
            .expect("control row");
        (s.pressure_paused, s.pressure_reason, s.pressure_observed_at)
    }

    #[cfg(feature = "embedded")]
    #[tokio::test]
    async fn idle_observe_resources_skips_writes_and_resumes_on_seed_rebuild_outbox_and_pressure() {
        let (_dir, repo, mut status) = embedded_repo_and_status().await;
        let t0: DateTime<Utc> = "2026-12-01T00:00:00Z".parse().expect("fixture time");
        let lease_ttl = std::time::Duration::from_secs(3600);
        let lease = super::super::claim_with_lease_ttl(&repo, "embedded-owner", t0, lease_ttl)
            .await
            .expect("claim")
            .expect("lease");
        super::super::prepare_with_lease_ttl(
            &repo,
            "embedded-owner",
            &status,
            t0,
            true,
            false,
            lease_ttl,
        )
        .await
        .expect("initial prepare establishes idle control state");

        observe_resources_holding(&repo, &lease, &status, t0, false)
            .await
            .expect("initial healthy observation");
        let rev_idle = control_revision(&repo).await;
        assert_eq!(
            pressure_snapshot(&repo).await,
            (false, String::new(), t0.to_rfc3339())
        );

        // Repeated healthy idle calls past 10s and 30s must perform zero SurrealDB writes.
        for offset in [11, 35, 120, 600] {
            let at = t0 + Duration::seconds(offset);
            observe_resources_holding(&repo, &lease, &status, at, false)
                .await
                .expect("idle observe");
            assert_eq!(
                control_revision(&repo).await,
                rev_idle,
                "healthy idle observation at +{offset}s must not increment revision"
            );
            assert_eq!(pressure_snapshot(&repo).await.2, t0.to_rfc3339());
        }

        // Seed starts after >30s idle: bulk capacity sees stale sample until observe_resources_holding runs.
        let t_seed = t0 + Duration::seconds(600);
        repo.db()
            .query(
                "UPSERT brain_actor_seed:catalog SET status='running',fingerprint='fp',processed=0,total=10,aliases=0,owner='seed-owner',lease_until=$until,updated_at=$now RETURN NONE",
            )
            .bind(("until", (t_seed + Duration::minutes(5)).to_rfc3339()))
            .bind(("now", t_seed.to_rfc3339()))
            .await
            .expect("start seed")
            .check()
            .expect("start seed check");
        let stale_before_refresh = run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
            check_bulk_capacity_in(&tx, "seed-owner", t_seed).await
        })
        .await
        .expect("capacity check while stale")
        .value;
        assert!(!stale_before_refresh);

        // Next worker observation detects active seed and immediately refreshes pressure_observed_at.
        observe_resources_holding(&repo, &lease, &status, t_seed, false)
            .await
            .expect("refresh on active seed");
        assert_eq!(pressure_snapshot(&repo).await.2, t_seed.to_rfc3339());
        let fresh_after_refresh = run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
            check_bulk_capacity_in(&tx, "seed-owner", t_seed).await
        })
        .await
        .expect("capacity check after refresh")
        .value;
        assert!(fresh_after_refresh);

        // 10s throttle holds during active seed (`running` and `paused`).
        let rev_seed = control_revision(&repo).await;
        observe_resources_holding(&repo, &lease, &status, t_seed + Duration::seconds(5), false)
            .await
            .expect("throttled inside 10s");
        assert_eq!(control_revision(&repo).await, rev_seed);
        observe_resources_holding(
            &repo,
            &lease,
            &status,
            t_seed + Duration::seconds(11),
            false,
        )
        .await
        .expect("refreshed past 10s while running");
        assert!(control_revision(&repo).await > rev_seed);

        repo.db()
            .query("UPDATE brain_actor_seed:catalog SET status='paused' RETURN NONE")
            .await
            .expect("pause seed")
            .check()
            .expect("pause seed check");
        let t_paused_seed = t_seed + Duration::seconds(22);
        observe_resources_holding(&repo, &lease, &status, t_paused_seed, false)
            .await
            .expect("refreshed past 10s while seed paused");
        assert_eq!(pressure_snapshot(&repo).await.2, t_paused_seed.to_rfc3339());

        // Seed completes -> returns to zero-revision idle.
        repo.db()
            .query("UPDATE brain_actor_seed:catalog SET status='complete' RETURN NONE")
            .await
            .expect("complete seed")
            .check()
            .expect("complete seed check");
        let rev_after_seed = control_revision(&repo).await;
        observe_resources_holding(
            &repo,
            &lease,
            &status,
            t_paused_seed + Duration::seconds(30),
            false,
        )
        .await
        .expect("idle after seed complete");
        assert_eq!(control_revision(&repo).await, rev_after_seed);

        // Active rebuild resumes 10s writes; inactive/cancelled (`reindex_job_not_active`)
        // and completed rebuilds restore idle zero-revision behavior.
        repo.db()
            .query("UPSERT actor_search_rebuild:catalog SET job_id='j1',original_job_id='j1',request_id='r1',phase='scanning',reason_code='' RETURN NONE")
            .await
            .expect("start rebuild")
            .check()
            .expect("start rebuild check");
        let t_rebuild = t_paused_seed + Duration::seconds(35);
        observe_resources_holding(&repo, &lease, &status, t_rebuild, false)
            .await
            .expect("refresh during active rebuild");
        assert_eq!(pressure_snapshot(&repo).await.2, t_rebuild.to_rfc3339());
        repo.db()
            .query("UPDATE actor_search_rebuild:catalog SET reason_code='reindex_job_not_active' RETURN NONE")
            .await
            .expect("mark rebuild inactive")
            .check()
            .expect("mark rebuild inactive check");
        let rev_inactive_rebuild = control_revision(&repo).await;
        observe_resources_holding(
            &repo,
            &lease,
            &status,
            t_rebuild + Duration::seconds(15),
            false,
        )
        .await
        .expect("idle when rebuild job is inactive");
        assert_eq!(control_revision(&repo).await, rev_inactive_rebuild);
        repo.db()
            .query("UPDATE actor_search_rebuild:catalog SET phase='completed',reason_code='' RETURN NONE")
            .await
            .expect("complete rebuild")
            .check()
            .expect("complete rebuild check");
        let rev_after_rebuild = control_revision(&repo).await;
        observe_resources_holding(
            &repo,
            &lease,
            &status,
            t_rebuild + Duration::seconds(20),
            false,
        )
        .await
        .expect("idle after rebuild completed");
        assert_eq!(control_revision(&repo).await, rev_after_rebuild);

        // Pending outbox event resumes 10s writes; deleting restores idle zero-revision.
        repo.db()
            .query("CREATE actor_search_event:1 SET sequence=1,actor_id='a1',revision=1,cause_job=NONE,created_at=<datetime>$now RETURN NONE")
            .bind(("now", t_rebuild.to_rfc3339()))
            .await
            .expect("insert outbox event")
            .check()
            .expect("insert outbox event check");
        let t_outbox = t_rebuild + Duration::seconds(25);
        observe_resources_holding(&repo, &lease, &status, t_outbox, false)
            .await
            .expect("refresh while outbox non-empty");
        assert_eq!(pressure_snapshot(&repo).await.2, t_outbox.to_rfc3339());
        repo.db()
            .query("DELETE actor_search_event:1 RETURN NONE")
            .await
            .expect("clear outbox event")
            .check()
            .expect("clear outbox event check");
        let rev_after_outbox = control_revision(&repo).await;
        observe_resources_holding(
            &repo,
            &lease,
            &status,
            t_outbox + Duration::seconds(20),
            false,
        )
        .await
        .expect("idle after outbox cleared");
        assert_eq!(control_revision(&repo).await, rev_after_outbox);

        // Pressure transition (paused == true) succeeds under long embedded lease without actor_index_lease_lost.
        let t_pressure = t_outbox + Duration::seconds(60);
        let pressure = status.pressure.as_mut().expect("pressure");
        pressure.paused = true;
        pressure.reason_code = Some("memory_high_water".into());
        observe_resources_holding(&repo, &lease, &status, t_pressure, false)
            .await
            .expect("pressure transition succeeds under valid long lease");
        assert_eq!(
            pressure_snapshot(&repo).await,
            (true, "memory_high_water".into(), t_pressure.to_rfc3339())
        );

        // Stale epoch is still strictly rejected with actor_index_lease_lost.
        let mut stale_lease = lease.clone();
        stale_lease.epoch += 1;
        assert!(matches!(
            observe_resources_holding(&repo, &stale_lease, &status, t_pressure, false).await,
            Err(TxError::Abort(reason)) if reason == "actor_index_lease_lost"
        ));
    }
}
