//! Transactional AMQP outbox and exact delivery leases for opted-in job pools.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::engine::any::Any;
use surrealdb::types::{Datetime, RecordId, SurrealValue};
use surrealdb::Surreal;

use super::actor_catalog;
use super::actor_catalog::SeedCheckpoint;
use super::jobs::{self, ClaimedTask, NewJob, NewTask};
use super::setup_jobs;
use super::tx::{run_tx, RetryPolicy, Tx, TxError};
use crate::jobs_view::progress_percentage;

/// Apply after the job schema and storage metadata.
pub const SCHEMA: &str = r#"
DEFINE TABLE IF NOT EXISTS job_dispatch_pool SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS enabled ON job_dispatch_pool TYPE bool;
DEFINE FIELD IF NOT EXISTS transport ON job_dispatch_pool TYPE option<string>;
DEFINE FIELD IF NOT EXISTS transport_revision ON job_dispatch_pool TYPE int DEFAULT 0;
DEFINE TABLE IF NOT EXISTS job_dispatch_outbox SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS generation ON job_dispatch_outbox TYPE string;
DEFINE FIELD IF NOT EXISTS task ON job_dispatch_outbox TYPE record<task>;
DEFINE FIELD IF NOT EXISTS job ON job_dispatch_outbox TYPE record<job>;
DEFINE FIELD IF NOT EXISTS pool ON job_dispatch_outbox TYPE string;
DEFINE FIELD IF NOT EXISTS revision ON job_dispatch_outbox TYPE int;
DEFINE FIELD IF NOT EXISTS created_at ON job_dispatch_outbox TYPE datetime;
DEFINE FIELD IF NOT EXISTS published_at ON job_dispatch_outbox TYPE option<datetime>;
DEFINE FIELD IF NOT EXISTS lease_owner ON job_dispatch_outbox TYPE string DEFAULT '';
DEFINE FIELD IF NOT EXISTS lease_epoch ON job_dispatch_outbox TYPE int DEFAULT 0;
DEFINE FIELD IF NOT EXISTS lease_until ON job_dispatch_outbox TYPE option<datetime>;
DEFINE INDEX IF NOT EXISTS job_dispatch_ready ON job_dispatch_outbox FIELDS pool, generation, published_at, created_at;
DEFINE INDEX IF NOT EXISTS job_dispatch_task ON job_dispatch_outbox FIELDS task;
DEFINE EVENT IF NOT EXISTS job_dispatch_cleanup ON task WHEN $event='DELETE' THEN {
    DELETE job_dispatch_outbox WHERE task=$before.id RETURN NONE;
};
DEFINE EVENT IF NOT EXISTS job_dispatch_queued ON task
WHEN $event IN ['CREATE','UPDATE'] AND $after.state = 'queued'
    AND ($event = 'CREATE' OR $before.state != 'queued' OR $before.lease_epoch != $after.lease_epoch)
    AND record::exists(type::record('job_dispatch_pool', $after.pool))
THEN {
    LET $generation = (SELECT VALUE instance_id FROM ONLY storage_meta:identity);
    CREATE type::record('job_dispatch_outbox', [$generation, record::id($after.id), $after.lease_epoch])
        SET generation=$generation, task=$after.id, job=$after.job, pool=$after.pool,
            revision=$after.lease_epoch, created_at=$after.updated_at RETURN NONE;
};
"#;

/// Broker pool for collecting Atlas cycles.
pub const ATLAS_POOL: &str = "atlas_cycle";
/// Prefix reserved for Atlas queue consumer presence in the process registry.
pub const ATLAS_WORKER_OWNER_PREFIX: &str = "atlas-worker-";
const VERSION: u16 = 1;
const MAX_MESSAGE_BYTES: usize = 16 * 1024;
const RELAY_LEASE_SECS: i64 = 30;

/// Durable dispatch identity. Article content and credentials remain in the store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub version: u16,
    pub workspace_generation: String,
    pub job_id: String,
    pub task_id: String,
    pub pool: String,
    pub revision: i64,
    pub correlation_id: String,
}

impl Envelope {
    /// Decode a bounded, versioned broker delivery.
    pub fn decode(bytes: &[u8]) -> Result<Self, TxError> {
        if bytes.is_empty() || bytes.len() > MAX_MESSAGE_BYTES {
            return Err(invalid("invalid_dispatch_size"));
        }
        let envelope: Self =
            serde_json::from_slice(bytes).map_err(|_| invalid("invalid_dispatch_json"))?;
        envelope.validate()?;
        Ok(envelope)
    }

    fn validate(&self) -> Result<(), TxError> {
        if self.version != VERSION
            || self.revision < 0
            || !valid_pool(&self.pool)
            || [
                &self.workspace_generation,
                &self.job_id,
                &self.task_id,
                &self.correlation_id,
            ]
            .iter()
            .any(|id| !valid_identity(id))
        {
            return Err(invalid("invalid_dispatch_identity"));
        }
        Ok(())
    }
}

fn valid_identity(value: &str) -> bool {
    (1..=256).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':'))
}

fn valid_pool(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn invalid(code: &str) -> TxError {
    TxError::Abort(code.to_owned())
}

/// Whether fresh Atlas work has both an enabled pool and a recently observed consumer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum AtlasWorkerAvailability {
    Disabled,
    AwaitingWorker,
    Ready,
}

/// Read Atlas dispatch and recent consumer presence without claiming work.
pub async fn atlas_worker_availability(
    db: &Surreal<Any>,
    now: DateTime<Utc>,
) -> Result<AtlasWorkerAvailability, TxError> {
    let cutoff = now - Duration::seconds(super::processes::PROCESS_STALE_SECS);
    let mut reply = db
        .query(
            "SELECT VALUE enabled FROM ONLY job_dispatch_pool:atlas_cycle;
             SELECT VALUE true FROM process WHERE heartbeat_at >= <datetime>$cutoff
                AND string::starts_with(record::id(id), $prefix) LIMIT 1;",
        )
        .bind(("cutoff", jobs::ts(cutoff)))
        .bind(("prefix", ATLAS_WORKER_OWNER_PREFIX))
        .await?
        .check()?;
    let enabled: Option<bool> = jobs::take(&mut reply, 0)?;
    let workers: Vec<bool> = jobs::take(&mut reply, 1)?;
    Ok(if enabled != Some(true) {
        AtlasWorkerAvailability::Disabled
    } else if workers.is_empty() {
        AtlasWorkerAvailability::AwaitingWorker
    } else {
        AtlasWorkerAvailability::Ready
    })
}

/// Opt a pool into transactional dispatch after bootstrap establishes the
/// database identity. Legacy pools retain their existing claim paths.
pub async fn enable_pool(db: &Surreal<Any>, pool: &str) -> Result<(), TxError> {
    configure_pool(db, pool, true).await
}

/// Records the embedded queue transport only after the previous transport has
/// drained. Published Rabbit deliveries are not visible to the new queue, so
/// switching while any task remains unfinished would strand work.
pub async fn ensure_queue_transport(db: &Surreal<Any>, pool: &str) -> Result<(), TxError> {
    if !valid_pool(pool) {
        return Err(invalid("invalid_dispatch_pool"));
    }
    run_tx(db, RetryPolicy::default(), |tx| async move {
        jobs::run(&tx, tx.query("UPSERT $p SET enabled=enabled ?? false, transport_revision=(transport_revision ?? 0)+1 RETURN NONE")
            .bind(("p", jobs::rid("job_dispatch_pool", pool)))).await?;
        let mut reply = jobs::run(&tx, tx.query(
            "RETURN (SELECT VALUE transport FROM ONLY $p);
             RETURN count(SELECT VALUE id FROM task WHERE pool=$pool
               AND (state NOT IN ['completed','failed','cancelled','superseded']
                    OR job.state NOT IN ['completed','succeeded','failed','partial','cancelled','paused','superseded']) LIMIT 1)>0;"
        ).bind(("p", jobs::rid("job_dispatch_pool", pool))).bind(("pool", pool.to_owned()))).await?;
        let transport: Option<String> = jobs::take(&mut reply, 0)?;
        match transport.as_deref() {
            Some("jobs_rocksdb_v1") => return Ok(()),
            Some(_) => return Err(invalid("unsupported_dispatch_transport")),
            None => {}
        }
        if jobs::take::<Option<bool>>(&mut reply, 1)? == Some(true) {
            return Err(invalid("drain_existing_atlas_jobs_before_queue_cutover"));
        }
        jobs::run(&tx, tx.query("UPDATE $p SET transport='jobs_rocksdb_v1' RETURN NONE")
            .bind(("p", jobs::rid("job_dispatch_pool", pool)))).await?;
        Ok(())
    }).await?;
    Ok(())
}

/// Allow or pause new submissions, retries and relay claims for this pool.
/// Existing outbox rows remain durable while dispatch is paused.
pub async fn configure_pool(db: &Surreal<Any>, pool: &str, enabled: bool) -> Result<(), TxError> {
    if !valid_pool(pool) {
        return Err(invalid("invalid_dispatch_pool"));
    }
    run_tx(db, RetryPolicy::default(), |tx| async move {
        let mut reply = jobs::run(
            &tx,
            tx.query("SELECT VALUE instance_id FROM ONLY storage_meta:identity"),
        )
        .await?;
        let generation: Option<String> = jobs::take(&mut reply, 0)?;
        if !generation.as_deref().is_some_and(valid_identity) {
            return Err(invalid("dispatch_generation_missing"));
        }
        jobs::run(
            &tx,
            // DEFAULT only initializes new records. Pools retained from the
            // previous schema need this field initialized on their first update.
            tx.query("UPSERT $pool SET enabled=$enabled, transport_revision=transport_revision ?? 0 RETURN NONE")
                .bind(("pool", jobs::rid("job_dispatch_pool", pool)))
                .bind(("enabled", enabled)),
        )
        .await?;
        Ok(())
    })
    .await?;
    Ok(())
}

/// Atomically create the job, task and outbox revision. Repeating the same
/// input returns false and keeps the first submission's state and timestamps.
pub async fn submit(
    db: &Surreal<Any>,
    job: &NewJob<'_>,
    task: &NewTask<'_>,
) -> Result<bool, TxError> {
    validate_submission(job, task)?;
    Ok(run_tx(db, RetryPolicy::default(), |tx| async move {
        submit_in(&tx, job, task).await
    })
    .await?
    .value)
}

/// Accept work and its interactive origin/request association in one commit.
pub async fn submit_interactive(
    db: &Surreal<Any>,
    job: &NewJob<'_>,
    task: &NewTask<'_>,
    admission: &super::job_context::InteractiveAdmission,
) -> Result<bool, TxError> {
    validate_submission(job, task)?;
    run_tx(db, RetryPolicy::default(), |tx| async move {
        let created = submit_in(&tx, job, task).await?;
        admission
            .record_in(&tx, job.id, job.operation, created)
            .await?;
        Ok(created)
    })
    .await
    .map(|committed| committed.value)
}

/// Join durable job/task/outbox acceptance to a caller-owned transaction.
///
/// The caller can persist validated origin, request associations and immutable
/// dataset pins before committing; no acceptance is returned before that commit.
pub async fn submit_in(tx: &Tx, job: &NewJob<'_>, task: &NewTask<'_>) -> Result<bool, TxError> {
    validate_submission(job, task)?;
    let job_key = jobs::rid("job", job.id);
    let mut reply = jobs::run(
        tx,
        tx.query(
            "LET $existing = (SELECT * FROM ONLY $job);
             LET $queued = (SELECT * FROM ONLY $task);
             RETURN (SELECT VALUE enabled FROM ONLY $pool)=true;
             RETURN $existing!=NONE OR $queued!=NONE;
             RETURN $existing.operation=$job_op AND $existing.kind=$kind
                AND $existing.parent=$parent AND $queued.job=$job
                AND $queued.pool=$pool_name AND $queued.operation=$task_op
                AND $queued.input_hash=$input AND $queued.priority=$priority AND $queued.deps=$deps;
             RETURN record::exists($retired);",
        )
        .bind(("job", job_key.clone()))
        .bind(("task", jobs::rid("task", task.id)))
        .bind(("pool", jobs::rid("job_dispatch_pool", task.pool)))
        .bind(("job_op", job.operation.to_owned()))
        .bind(("kind", job.kind.to_owned()))
        .bind(("parent", job.parent.map(|id| jobs::rid("job", id))))
        .bind(("pool_name", task.pool.to_owned()))
        .bind(("task_op", task.operation.to_owned()))
        .bind(("input", task.input_hash.to_owned()))
        .bind(("priority", task.priority))
        .bind((
            "deps",
            task.deps
                .iter()
                .map(|id| jobs::rid("task", id))
                .collect::<Vec<_>>(),
        ))
        .bind(("retired", jobs::rid("job_retirement", job.id))),
    )
    .await?;
    if jobs::take::<Option<bool>>(&mut reply, 2)? != Some(true) {
        return Err(invalid("dispatch_pool_disabled"));
    }
    if jobs::take::<Option<bool>>(&mut reply, 3)? == Some(true) {
        return if jobs::take::<Option<bool>>(&mut reply, 4)? == Some(true) {
            Ok(false)
        } else {
            Err(invalid("dispatch_submission_conflict"))
        };
    }
    if jobs::take::<Option<bool>>(&mut reply, 5)? == Some(true) {
        return Err(invalid("dispatch_submission_retired"));
    }
    jobs::create_job_in(tx, job).await?;
    jobs::create_task_in(tx, task).await?;
    jobs::run(
        tx,
        tx.query("UPDATE $job SET state='queued', phase='Queued', cancellable=true RETURN NONE")
            .bind(("job", job_key)),
    )
    .await?;
    // Reuse the original event key from create_job_in to publish the
    // queued state without retaining a premature started event.
    jobs::log_transition_in(
        tx,
        job.id,
        &format!("{}:started", job.id),
        "job.queued",
        &format!("Queued: {}", jobs::job_title(job.operation)),
        &jobs::ts(job.created_at),
    )
    .await?;
    Ok(true)
}

fn validate_submission(job: &NewJob<'_>, task: &NewTask<'_>) -> Result<(), TxError> {
    if task.job != job.id
        || !valid_identity(job.id)
        || !valid_identity(task.id)
        || !valid_pool(task.pool)
        || job.parent.is_some_and(|id| !valid_identity(id))
        || task.deps.iter().any(|id| !valid_identity(id))
    {
        return Err(invalid("invalid_dispatch_submission"));
    }
    Ok(())
}

#[derive(SurrealValue)]
struct OutboxRow {
    key: RecordId,
    generation: String,
    job_id: String,
    task_id: String,
    pool: String,
    revision: i64,
    correlation_id: String,
    lease_epoch: i64,
    #[surreal(rename = "created_at")]
    _created_at: Datetime,
}

/// Lease for one publish. The same envelope can be re-published after an
/// uncertain confirmation. Only the task claim grants execution authority.
#[derive(Debug)]
pub struct DispatchClaim {
    pub envelope: Envelope,
    key: RecordId,
    owner: String,
    lease_epoch: i64,
}

/// Lease the oldest eligible unpublished entry for this pool.
pub async fn claim_ready(
    db: &Surreal<Any>,
    pool: &str,
    owner: &str,
    now: DateTime<Utc>,
) -> Result<Option<DispatchClaim>, TxError> {
    if !valid_pool(pool) || !valid_identity(owner) {
        return Err(invalid("invalid_dispatch_relay"));
    }
    Ok(run_tx(db, RetryPolicy::default(), |tx| async move {
        let mut reply = jobs::run(
            &tx,
            tx.query(
                "LET $generation=(SELECT VALUE instance_id FROM ONLY storage_meta:identity);
                 LET $enabled=(SELECT VALUE enabled FROM ONLY $pool_key);
                 SELECT id AS key, generation, record::id(job) AS job_id,
                     record::id(task) AS task_id, pool, revision,
                     (IF job.correlation_id='' {record::id(job)} ELSE {job.correlation_id}) AS correlation_id,
                     lease_epoch, created_at
                 FROM job_dispatch_outbox
                 WHERE $enabled=true AND pool=$pool AND generation=$generation AND published_at=NONE
                     AND (lease_until=NONE OR lease_until <= <datetime>$now)
                     AND task.state='queued' AND task.lease_epoch=revision
                     AND task.next_eligible_at <= <datetime>$now
                     AND job.state IN ['queued','running','reconciling'] AND !job.stopped
                     AND (job.checkpoint_activity_at ?? job.created_at) >= <datetime>$fresh_after
                     AND !job.cancel_requested AND !array::any(job.ancestors.cancel_requested)
                     AND !record::exists(type::record('job_retirement', record::id(job.root)))
                     AND array::len(task.deps)=array::len(task.deps.state)
                     AND array::all(task.deps.state,'completed')
                 ORDER BY created_at LIMIT 1;",
            )
            .bind(("pool", pool.to_owned()))
            .bind(("pool_key", jobs::rid("job_dispatch_pool", pool)))
            .bind(("now", jobs::ts(now)))
            .bind(("fresh_after", jobs::ts(now - Duration::hours(jobs::EXECUTION_WINDOW_HOURS)))),
        )
        .await?;
        let rows: Vec<OutboxRow> = jobs::take(&mut reply, 2)?;
        let Some(row) = rows.into_iter().next() else {
            return Ok(None);
        };
        let lease_epoch = row
            .lease_epoch
            .checked_add(1)
            .ok_or_else(|| invalid("dispatch_relay_epoch_overflow"))?;
        let envelope = Envelope {
            version: VERSION,
            workspace_generation: row.generation,
            job_id: row.job_id,
            task_id: row.task_id,
            pool: row.pool,
            revision: row.revision,
            correlation_id: row.correlation_id,
        };
        envelope.validate()?;
        jobs::run(
            &tx,
            tx.query("UPDATE $key SET lease_owner=$owner, lease_epoch=$epoch, lease_until=<datetime>$until RETURN NONE")
                .bind(("key", row.key.clone()))
                .bind(("owner", owner.to_owned()))
                .bind(("epoch", lease_epoch))
                .bind(("until", jobs::ts(now + Duration::seconds(RELAY_LEASE_SECS)))),
        )
        .await?;
        Ok(Some(DispatchClaim {
            envelope,
            key: row.key,
            owner: owner.to_owned(),
            lease_epoch,
        }))
    })
    .await?
    .value)
}

/// Record a mandatory persistent publish only after its broker confirmation.
/// A stale relay cannot mark a successor's lease.
pub async fn mark_published(
    db: &Surreal<Any>,
    claim: &DispatchClaim,
    now: DateTime<Utc>,
) -> Result<bool, TxError> {
    let mut reply = db
        .query(
            "UPDATE $key SET published_at=<datetime>$now, lease_until=NONE
             WHERE lease_epoch=$epoch AND lease_owner=$owner AND published_at=NONE
                 AND lease_until > <datetime>$now RETURN VALUE lease_epoch",
        )
        .bind(("key", claim.key.clone()))
        .bind(("epoch", claim.lease_epoch))
        .bind(("owner", claim.owner.clone()))
        .bind(("now", jobs::ts(now)))
        .await?
        .check()?;
    Ok(!reply.take::<Vec<i64>>(0)?.is_empty())
}

async fn registered_in(tx: &Tx, envelope: &Envelope) -> Result<bool, TxError> {
    let mut reply = jobs::run(
        tx,
        tx.query(
            "LET $generation=(SELECT VALUE instance_id FROM ONLY storage_meta:identity);
             LET $dispatch=(SELECT job,pool FROM ONLY
                 type::record('job_dispatch_outbox', [$generation,$task,$revision]));
             RETURN $generation=$expected AND $dispatch!=NONE
                 AND $dispatch.job=$job AND $dispatch.pool=$pool;",
        )
        .bind(("job", jobs::rid("job", &envelope.job_id)))
        .bind(("task", envelope.task_id.clone()))
        .bind(("pool", envelope.pool.clone()))
        .bind(("revision", envelope.revision))
        .bind(("expected", envelope.workspace_generation.clone())),
    )
    .await?;
    Ok(jobs::take::<Option<bool>>(&mut reply, 2)? == Some(true))
}

/// A delivery lease and the original database generation that granted it.
#[derive(Debug)]
pub struct DeliveryLease {
    pub task: ClaimedTask,
    envelope: Envelope,
}

/// Delivery disposition before any service work runs.
#[derive(Debug)]
pub enum DeliveryClaim {
    Claimed(Box<DeliveryLease>),
    /// No work remains for this revision. The consumer may acknowledge it.
    Stale,
    /// The same revision is still queued but not eligible. Requeue delivery.
    Deferred,
}

#[derive(SurrealValue)]
struct TaskRevision {
    job_id: String,
    root_id: String,
    depth: i64,
    operation: String,
    input_hash: String,
    pool: String,
    revision: i64,
    state: String,
    lease_owner: String,
    live: bool,
    due: bool,
    dependencies_complete: bool,
    cancelled: bool,
}

/// Durable readiness for host resource admission before the execution attempt.
#[derive(Debug)]
pub enum AdmissionReadiness {
    Stale,
    Deferred { waiting_for_parent: bool },
    Ready(ReadyTask),
}

/// Server-derived task and family metadata for one queued delivery.
#[derive(Debug)]
pub struct ReadyTask {
    pub root_id: String,
    pub depth: u32,
    pub operation: String,
    pub input_hash: String,
}

pub async fn admission_readiness(
    db: &Surreal<Any>,
    envelope: &Envelope,
    now: DateTime<Utc>,
) -> Result<AdmissionReadiness, TxError> {
    envelope.validate()?;
    Ok(run_tx(db, RetryPolicy::default(), |tx| async move {
        let Some(row) = delivery_revision(&tx, envelope, now).await? else {
            return Ok(AdmissionReadiness::Stale);
        };
        if row.state != "queued" || row.revision != envelope.revision {
            return Ok(AdmissionReadiness::Stale);
        }
        if !row.due || !row.dependencies_complete {
            return Ok(AdmissionReadiness::Deferred {
                waiting_for_parent: !row.dependencies_complete,
            });
        }
        Ok(AdmissionReadiness::Ready(ReadyTask {
            root_id: row.root_id,
            depth: u32::try_from(row.depth).unwrap_or(u32::MAX),
            operation: row.operation,
            input_hash: row.input_hash,
        }))
    })
    .await?
    .value)
}

/// Record a non-executing wait while this exact delivery is still queued.
/// It never changes attempts, lease epochs, or checkpoint counts.
pub async fn record_admission_wait(
    db: &Surreal<Any>,
    envelope: &Envelope,
    reason: fleetworks_contracts::resource_admission::ResourceWait,
    now: DateTime<Utc>,
) -> Result<(), TxError> {
    envelope.validate()?;
    run_tx(db, RetryPolicy::default(), |tx| async move {
        if !registered_in(&tx, envelope).await? {
            return Ok(());
        }
        jobs::run(&tx, tx.query(
            "LET $queued = (SELECT VALUE state FROM ONLY $task WHERE lease_epoch=$revision AND job=$job AND pool=$pool);
             UPDATE $job SET phase=$phase, updated_at=<datetime>$now
                 WHERE $queued='queued' AND state='queued' AND !cancel_requested AND !stopped AND phase!=$phase RETURN NONE;",
        )
        .bind(("task", jobs::rid("task", &envelope.task_id)))
        .bind(("job", jobs::rid("job", &envelope.job_id)))
        .bind(("pool", envelope.pool.clone()))
        .bind(("revision", envelope.revision))
        .bind(("phase", reason.phase()))
        .bind(("now", jobs::ts(now))))
        .await?;
        Ok(())
    })
    .await?;
    Ok(())
}

async fn delivery_revision(
    tx: &Tx,
    envelope: &Envelope,
    now: DateTime<Utc>,
) -> Result<Option<TaskRevision>, TxError> {
    if !registered_in(tx, envelope).await? {
        return Ok(None);
    }
    let at = jobs::ts(now);
    let mut reply = jobs::run(
        tx,
        tx.query(
            "SELECT record::id(job) AS job_id, record::id(root) AS root_id,
             array::len(job.ancestors) AS depth, operation, input_hash,
             pool, lease_epoch AS revision, state, lease_owner,
             (lease_until!=NONE AND lease_until > <datetime>$now) AS live,
             (next_eligible_at <= <datetime>$now) AS due,
             (array::len(deps)=array::len(deps.state)
               AND array::all(deps.state,'completed')) AS dependencies_complete,
             (job.cancel_requested OR job.stopped OR array::any(job.ancestors.cancel_requested)
               OR job.state NOTINSIDE ['queued','running','reconciling']
               OR (job.checkpoint_activity_at ?? job.created_at) < <datetime>$fresh_after
               OR record::exists(type::record('job_retirement', record::id(root)))) AS cancelled
             FROM ONLY $task",
        )
        .bind(("task", jobs::rid("task", &envelope.task_id)))
        .bind(("now", at))
        .bind((
            "fresh_after",
            jobs::ts(now - Duration::hours(jobs::EXECUTION_WINDOW_HOURS)),
        )),
    )
    .await?;
    let row: Option<TaskRevision> = jobs::take(&mut reply, 0)?;
    Ok(row
        .filter(|row| row.job_id == envelope.job_id && row.pool == envelope.pool && !row.cancelled))
}

/// Claim exactly the advertised job, task, pool, generation and queued
/// revision. Reuse `op_key` only to resolve an uncertain result for this claim.
pub async fn claim_delivery(
    db: &Surreal<Any>,
    envelope: &Envelope,
    owner: &str,
    lease_secs: i64,
    now: DateTime<Utc>,
    op_key: &str,
) -> Result<DeliveryClaim, TxError> {
    envelope.validate()?;
    if !valid_identity(owner) || !valid_identity(op_key) || !(1..=300).contains(&lease_secs) {
        return Err(invalid("invalid_dispatch_claim"));
    }
    Ok(run_tx(db, RetryPolicy::default(), |tx| async move {
        let Some(row) = delivery_revision(&tx, envelope, now).await? else {
            return Ok(DeliveryClaim::Stale);
        };
        let at = jobs::ts(now);
        let queued = row.state == "queued" && row.revision == envelope.revision;
        let same_lease = row.state == "running"
            && row.live
            && row.lease_owner == owner
            && row.revision.checked_sub(1) == Some(envelope.revision);
        if !queued && !same_lease {
            return Ok(DeliveryClaim::Stale);
        }
        if queued && (!row.due || !row.dependencies_complete) {
            return Ok(DeliveryClaim::Deferred);
        }
        let claim = jobs::claim_in(
            &tx,
            &envelope.pool,
            Some(&envelope.task_id),
            owner,
            lease_secs,
            now,
            op_key,
            None,
        )
        .await?;
        match claim {
            Some(task)
                if task.id == envelope.task_id
                    && task.job_id == envelope.job_id
                    && task.pool == envelope.pool
                    && task.lease_owner == owner
                    && task.state == "running"
                    && task.lease_epoch.checked_sub(1) == Some(envelope.revision) =>
            {
                jobs::run(
                    &tx,
                    tx.query(
                        "UPDATE $job SET state='running', phase='Running', resume_queued=false, updated_at=<datetime>$now
                         WHERE state='queued' RETURN NONE",
                    )
                    .bind(("job", jobs::rid("job", &task.job_id)))
                    .bind(("now", at)),
                )
                .await?;
                Ok(DeliveryClaim::Claimed(Box::new(DeliveryLease {
                    task,
                    envelope: envelope.clone(),
                })))
            }
            _ if queued => Ok(DeliveryClaim::Deferred),
            _ => Ok(DeliveryClaim::Stale),
        }
    })
    .await?
    .value)
}

pub(super) async fn holds_delivery(
    tx: &Tx,
    lease: &DeliveryLease,
    now: &str,
) -> Result<bool, TxError> {
    let task = &lease.task;
    let envelope = &lease.envelope;
    if task.id != envelope.task_id
        || task.job_id != envelope.job_id
        || task.pool != envelope.pool
        || task.lease_epoch.checked_sub(1) != Some(envelope.revision)
        || !registered_in(tx, envelope).await?
    {
        return Ok(false);
    }
    let fence = jobs::fence(tx, task, now).await?;
    Ok(fence.is_some_and(|fence| !fence.cancelled && jobs::holds(&fence, task)))
}

/// Renew only a live, uncancelled lease in the original store generation.
pub async fn renew_delivery(
    db: &Surreal<Any>,
    lease: &DeliveryLease,
    lease_secs: i64,
    now: DateTime<Utc>,
) -> Result<bool, TxError> {
    if !(1..=300).contains(&lease_secs) {
        return Err(invalid("invalid_dispatch_lease"));
    }
    Ok(run_tx(db, RetryPolicy::default(), |tx| async move {
        if !holds_delivery(&tx, lease, &jobs::ts(now)).await? {
            return Ok(false);
        }
        jobs::renew_owned_in(&tx, &lease.task, lease_secs, now).await
    })
    .await?
    .value)
}

/// Pressure onset and retry count that outlive the worker which scheduled a retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PressureStreak {
    /// Unix time in milliseconds of the first pressure event in this streak.
    pub since_ms: i64,
    /// Retry decisions already made in the streak, including the one being saved.
    pub retries: i64,
}

/// The safe result of service work. Failure reasons are machine-readable codes.
/// `PressureRetry` follows worker-local resource pressure: like a relinquish it
/// never consumes a failure attempt, and the caller bounds continuous starvation.
#[derive(Debug, Clone, Copy)]
pub enum DeliveryOutcome<'a> {
    Complete {
        result_ref: &'a str,
    },
    Retry {
        reason: &'a str,
        delay_secs: i64,
    },
    PressureRetry {
        reason: &'a str,
        delay_secs: i64,
        streak: PressureStreak,
    },
    Relinquish {
        reason: &'a str,
    },
    Failed {
        reason: &'a str,
    },
}

/// State durably recorded before the consumer acknowledges the delivery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryFinish {
    Completed,
    Requeued,
    Relinquished,
    Failed,
    Stale,
}

/// Close the attempt and settle or requeue the job under the live fence.
/// Requeueing emits a new outbox revision in the same transaction.
pub async fn finish_delivery(
    db: &Surreal<Any>,
    lease: &DeliveryLease,
    outcome: DeliveryOutcome<'_>,
    now: DateTime<Utc>,
) -> Result<DeliveryFinish, TxError> {
    match outcome {
        DeliveryOutcome::Complete { result_ref } if !valid_identity(result_ref) => {
            return Err(invalid("invalid_dispatch_result"));
        }
        DeliveryOutcome::Retry { reason, delay_secs }
        | DeliveryOutcome::PressureRetry {
            reason, delay_secs, ..
        } if !valid_pool(reason) || !(0..=3600).contains(&delay_secs) => {
            return Err(invalid("invalid_dispatch_retry"));
        }
        DeliveryOutcome::Relinquish { reason } if !valid_identity(reason) => {
            return Err(invalid("invalid_dispatch_relinquish"));
        }
        DeliveryOutcome::Failed { reason } if !valid_pool(reason) => {
            return Err(invalid("invalid_dispatch_failure"));
        }
        _ => {}
    }
    Ok(run_tx(db, RetryPolicy::default(), |tx| async move {
        let task = &lease.task;
        let at = jobs::ts(now);
        if !holds_delivery(&tx, lease, &at).await? {
            return Ok(DeliveryFinish::Stale);
        }
        match outcome {
            DeliveryOutcome::Complete { result_ref } => {
                complete_delivery_in(&tx, task, result_ref, &at).await?;
                Ok(DeliveryFinish::Completed)
            }
            DeliveryOutcome::Retry { reason, delay_secs } => {
                finish_error(&tx, task, reason, now, Some(delay_secs), None).await
            }
            DeliveryOutcome::PressureRetry {
                reason,
                delay_secs,
                streak,
            } => finish_error(&tx, task, reason, now, Some(delay_secs), Some(streak)).await,
            DeliveryOutcome::Relinquish { reason } => {
                finish_relinquish(&tx, task, reason, &at).await
            }
            DeliveryOutcome::Failed { reason } => {
                finish_error(&tx, task, reason, now, None, None).await
            }
        }
    })
    .await?
    .value)
}

/// Close the delivery in the caller's transaction after it verifies the held
/// lease and records any service-owned output that must commit atomically.
pub(super) async fn complete_delivery_in(
    tx: &Tx,
    task: &ClaimedTask,
    result_ref: &str,
    now: &str,
) -> Result<(), TxError> {
    if !valid_identity(result_ref) {
        return Err(invalid("invalid_dispatch_result"));
    }
    jobs::complete_in(tx, task, result_ref, now).await?;
    jobs::settle_finished_job_in(tx, &task.job_id).await?;
    super::setup_jobs::record_completed_input_in(tx, task).await?;
    jobs::run(
        tx,
        tx.query(
            "UPDATE $job SET result_ref=$result, phase='Completed', error_category='',
             error_summary='' WHERE state='completed' RETURN NONE",
        )
        .bind(("job", jobs::rid("job", &task.job_id)))
        .bind(("result", result_ref.to_owned())),
    )
    .await?;
    Ok(())
}

async fn finish_relinquish(
    tx: &Tx,
    task: &ClaimedTask,
    reason: &str,
    at: &str,
) -> Result<DeliveryFinish, TxError> {
    let task_key = jobs::rid("task", &task.id);
    let job_key = jobs::rid("job", &task.job_id);
    let mut active = jobs::run(
        tx,
        tx.query(
            "SELECT VALUE (!cancel_requested AND !stopped AND state INSIDE ['queued','running','reconciling'])
             FROM ONLY $job",
        )
        .bind(("job", job_key.clone())),
    )
    .await?;
    if jobs::take::<Option<bool>>(&mut active, 0)? != Some(true) {
        return Ok(DeliveryFinish::Stale);
    }
    // Extend `max_attempts` by one instead of decrementing `attempts` so the
    // closed `attempt` row keeps its unique `(task, number)` index entry while
    // clean shutdowns never consume failure retries.
    jobs::run(
        tx,
        tx.query(
            "UPDATE $task SET state='queued',
                 lease_epoch+=1, lease_owner='', process_owner='', lease_until=NONE,
                 finished_at=NONE, next_eligible_at=<datetime>$now, updated_at=<datetime>$now,
                 max_attempts+=1, error_category='', error_message='' RETURN NONE;
             LET $open=SELECT VALUE id FROM attempt
                 WHERE task=$task AND epoch=$epoch AND finished_at=NONE;
             UPDATE $open SET finished_at=<datetime>$now,
                 duration_ms=duration::millis(<datetime>$now-started_at),
                 outcome='relinquished', error_category='', error_message='' RETURN NONE;
             UPDATE $job SET
                 state=IF count(SELECT VALUE id FROM task WHERE job=$job AND state='running' AND id!=$task LIMIT 1)>0 {'running'} ELSE {'queued'},
                 phase='Queued', worker_owner='', error_category='', error_summary='',
                 finished_at=NONE, updated_at=<datetime>$now
                 WHERE state IN ['queued','running','reconciling'] AND !cancel_requested AND !stopped RETURN NONE;",
        )
        .bind(("task", task_key))
        .bind(("job", job_key))
        .bind(("epoch", task.lease_epoch))
        .bind(("now", at.to_owned())),
    )
    .await?;
    jobs::log_transition_in(
        tx,
        &task.job_id,
        &format!("{}:{}:task.relinquished", task.id, task.lease_epoch),
        "task.relinquished",
        reason,
        at,
    )
    .await?;
    Ok(DeliveryFinish::Relinquished)
}

async fn finish_error(
    tx: &Tx,
    task: &ClaimedTask,
    reason: &str,
    now: DateTime<Utc>,
    retry_delay: Option<i64>,
    pressure: Option<PressureStreak>,
) -> Result<DeliveryFinish, TxError> {
    let task_key = jobs::rid("task", &task.id);
    let job_key = jobs::rid("job", &task.job_id);
    let extend_attempts = pressure.is_some();
    let retry = if let Some(delay) = retry_delay.filter(|_| extend_attempts) {
        Some(delay)
    } else if let Some(delay) = retry_delay {
        let mut reply = jobs::run(
            tx,
            tx.query("SELECT VALUE attempts < max_attempts FROM ONLY $task")
                .bind(("task", task_key.clone())),
        )
        .await?;
        (jobs::take::<Option<bool>>(&mut reply, 0)? == Some(true)).then_some(delay)
    } else {
        None
    };
    let requeued = retry.is_some();
    let at = jobs::ts(now);
    jobs::run(
        tx,
        tx.query(
            "UPDATE $task SET state=IF $retry {'queued'} ELSE {'failed'},
                 lease_epoch+=1, lease_owner='', process_owner='', lease_until=NONE,
                 finished_at=IF $retry {NONE} ELSE {<datetime>$now},
                 next_eligible_at=<datetime>$next, updated_at=<datetime>$now,
                 max_attempts=IF $extend {max_attempts+1} ELSE {max_attempts},
                 error_category='dispatch', error_message=$reason RETURN NONE;
             LET $open=SELECT VALUE id FROM attempt
                 WHERE task=$task AND epoch=$epoch AND finished_at=NONE;
             UPDATE $open SET finished_at=<datetime>$now,
                 duration_ms=duration::millis(<datetime>$now-started_at),
                 outcome=IF $retry {'retry_scheduled'} ELSE {'failed'},
                 pressure_since_ms=$pressure_since_ms, pressure_retry_count=$pressure_retry_count,
                 error_category='dispatch', error_message=$reason RETURN NONE;",
        )
        .bind(("task", task_key))
        .bind(("epoch", task.lease_epoch))
        .bind(("reason", reason.to_owned()))
        .bind(("retry", requeued))
        .bind(("extend", extend_attempts))
        .bind(("pressure_since_ms", pressure.map(|streak| streak.since_ms)))
        .bind((
            "pressure_retry_count",
            pressure.map(|streak| streak.retries),
        ))
        .bind((
            "next",
            jobs::ts(now + Duration::seconds(retry.unwrap_or_default())),
        ))
        .bind(("now", at.clone())),
    )
    .await?;
    let (event, disposition) = if requeued {
        ("task.retry_scheduled", DeliveryFinish::Requeued)
    } else {
        jobs::settle_finished_job_in(tx, &task.job_id).await?;
        if task.pool == setup_jobs::SEED_POOL {
            actor_catalog::fail_paused_job_seed_checkpoint_in(tx, &task.job_id, now).await?;
        }
        ("task.failed", DeliveryFinish::Failed)
    };
    // Keep the bounded reason after the generic terminal rollup.
    jobs::run(
        tx,
        tx.query(
            "UPDATE $job SET state=IF $retry {'queued'} ELSE {state},
             phase=IF $retry {'Retry scheduled'} ELSE {'Failed'},
             error_category='dispatch', error_summary=$reason, updated_at=<datetime>$now RETURN NONE",
        )
        .bind(("job", job_key))
        .bind(("retry", requeued))
        .bind(("reason", reason.to_owned()))
        .bind(("now", at.clone())),
    )
    .await?;
    jobs::log_transition_in(
        tx,
        &task.job_id,
        &format!("{}:{}:{event}", task.id, task.lease_epoch),
        event,
        reason,
        &at,
    )
    .await?;
    Ok(disposition)
}

/// One attempt of a task, newest first, with its age at the caller's `now`.
#[derive(Clone, Debug, SurrealValue)]
pub struct AttemptSummary {
    pub number: i64,
    pub outcome: String,
    pub error_message: String,
    pub age_ms: i64,
    /// Run time of a finished attempt; 0 while it is open.
    pub duration_ms: i64,
    /// Time since the attempt finished, absent while it is open.
    pub finished_age_ms: Option<i64>,
    /// Durable pressure onset, absent on attempts recorded before v16.
    pub pressure_since_ms: Option<i64>,
    /// Number of retries since pressure onset, including this attempt's retry.
    pub pressure_retry_count: Option<i64>,
}

/// The leased task's newest attempts, starting with the one this lease holds.
pub async fn recent_attempts(
    db: &Surreal<Any>,
    lease: &DeliveryLease,
    limit: i64,
    now: DateTime<Utc>,
) -> Result<Vec<AttemptSummary>, TxError> {
    Ok(run_tx(db, RetryPolicy::default(), |tx| async move {
        let mut reply = jobs::run(
            &tx,
            tx.query(
                "SELECT number, outcome, error_message,
                     duration::millis(<datetime>$now-started_at) AS age_ms,
                     IF finished_at = NONE {NONE}
                        ELSE {duration::millis(<datetime>$now-finished_at)} AS finished_age_ms,
                     duration_ms ?? 0 AS duration_ms, pressure_since_ms, pressure_retry_count
                 FROM attempt WHERE task=$task ORDER BY number DESC LIMIT $limit",
            )
            .bind(("task", jobs::rid("task", &lease.task.id)))
            .bind(("limit", limit))
            .bind(("now", jobs::ts(now))),
        )
        .await?;
        jobs::take::<Vec<AttemptSummary>>(&mut reply, 0)
    })
    .await?
    .value)
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SeedTaskState {
    Running,
    Paused,
    ResumedQueued,
}

impl SeedTaskState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Paused => "paused",
            Self::ResumedQueued => "queued",
        }
    }
}

#[derive(SurrealValue)]
struct SeedActionHead {
    lease_epoch: i64,
    progress_done: Option<usize>,
    progress_total: Option<usize>,
    payload_json: String,
    dispatch_enabled: bool,
}

async fn seed_action_head_in(
    tx: &Tx,
    job_id: &str,
    task_id: &str,
    state: SeedTaskState,
) -> Result<Option<SeedActionHead>, TxError> {
    let mut response = jobs::run(
        tx,
        tx.query(
            "LET $setup=(SELECT operation,payload_hash,payload_json,scope_id FROM ONLY $operation);
             LET $slot=(SELECT job_id,payload_hash,scope_id FROM ONLY setup_resource:actor_catalog);
             SELECT lease_epoch,job.progress_done AS progress_done,job.progress_total AS progress_total,
                 $setup.payload_json AS payload_json,
                 (((SELECT VALUE enabled FROM ONLY job_dispatch_pool:actor_seed) ?? false)
                 AND ((SELECT VALUE enabled FROM ONLY setup_dispatch:actor_seed) ?? false))
                    AS dispatch_enabled
             FROM ONLY $task
             WHERE job=$job AND root=$job AND pool=$seed AND operation=$seed AND state=$state
               AND lease_epoch>0 AND job.root=$job AND job.parent=NONE AND job.kind='maintenance'
               AND job.state=$state AND job.operation=$seed AND !job.stopped AND !job.cancel_requested
               AND ($state='running' OR (lease_owner='' AND process_owner='' AND lease_until=NONE
                    AND job.checkpoint_activity_at!=NONE))
               AND ($state!='queued' OR ((job.resume_queued ?? false)=true AND attempts>0))
               AND $setup.operation=$seed AND $setup.payload_hash=input_hash
               AND $slot.job_id=$job_id AND $slot.payload_hash=input_hash AND $slot.scope_id=$setup.scope_id
               AND !record::exists($retired)",
        )
        .bind(("job", jobs::rid("job", job_id)))
        .bind(("job_id", job_id.to_owned()))
        .bind(("task", jobs::rid("task", task_id)))
        .bind(("state", state.as_str()))
        .bind(("seed", setup_jobs::SEED_POOL))
        .bind(("operation", jobs::rid("setup_operation", job_id)))
        .bind(("retired", jobs::rid("job_retirement", job_id))),
    )
    .await?;
    jobs::take(&mut response, 2)
}

enum SeedCursor {
    Start,
    Saved(SeedCheckpoint),
}

impl SeedCursor {
    fn counts(&self) -> (Option<usize>, Option<usize>) {
        match self {
            Self::Start => (None, None),
            Self::Saved(checkpoint) => {
                let (done, total) = checkpoint.counts();
                (Some(done), Some(total))
            }
        }
    }
}

async fn seed_cursor_in(
    tx: &Tx,
    job_id: &str,
    head: &SeedActionHead,
    state: SeedTaskState,
) -> Result<Option<SeedCursor>, TxError> {
    if state == SeedTaskState::Paused && !head.dispatch_enabled {
        return Ok(None);
    }
    let Some(dataset) = setup_jobs::seed_resume_dataset_in(tx, job_id, &head.payload_json).await?
    else {
        return Ok(None);
    };
    let cursor = match actor_catalog::job_seed_checkpoint_in(tx, job_id).await? {
        None => SeedCursor::Start,
        Some(checkpoint)
            if checkpoint.matches_job(job_id, &dataset.sha256, head.lease_epoch)
                && (state == SeedTaskState::Running || checkpoint.retained_for_resume()) =>
        {
            SeedCursor::Saved(checkpoint)
        }
        Some(_) => return Ok(None),
    };
    if state == SeedTaskState::Paused
        && cursor.counts() != (head.progress_done, head.progress_total)
    {
        return Ok(None);
    }
    Ok(Some(cursor))
}

/// Readiness check target for checkpointable Actor Seed jobs in one availability batch.
#[derive(Clone, Copy)]
pub(super) struct SeedAvailabilityCheck<'a> {
    pub(super) job_id: &'a str,
    pub(super) task_id: &'a str,
    pub(super) check_pause: bool,
    pub(super) check_resume: bool,
}

/// Batched readiness result for checkpointable Actor Seed pause/resume eligibility.
#[derive(Default)]
pub(super) struct SeedAvailabilityReady {
    pub(super) pause_ready: std::collections::HashSet<String>,
    pub(super) resume_ready: std::collections::HashSet<String>,
}

/// Evaluate pause/resume checkpoint readiness for all candidate Actor Seed rows in one transaction.
pub(super) async fn refine_seed_availability_db(
    db: &Surreal<Any>,
    candidates: &[SeedAvailabilityCheck<'_>],
) -> Result<SeedAvailabilityReady, TxError> {
    if candidates.is_empty() {
        return Ok(SeedAvailabilityReady::default());
    }
    Ok(run_tx(db, RetryPolicy::default(), |tx| async move {
        let mut ready = SeedAvailabilityReady::default();
        for candidate in candidates {
            if candidate.check_pause {
                if let Some(head) = seed_action_head_in(
                    &tx,
                    candidate.job_id,
                    candidate.task_id,
                    SeedTaskState::Running,
                )
                .await?
                {
                    if seed_cursor_in(&tx, candidate.job_id, &head, SeedTaskState::Running)
                        .await?
                        .is_some()
                    {
                        ready.pause_ready.insert(candidate.job_id.to_owned());
                    }
                }
            }
            if candidate.check_resume {
                if let Some(head) = seed_action_head_in(
                    &tx,
                    candidate.job_id,
                    candidate.task_id,
                    SeedTaskState::Paused,
                )
                .await?
                {
                    if seed_cursor_in(&tx, candidate.job_id, &head, SeedTaskState::Paused)
                        .await?
                        .is_some()
                    {
                        ready.resume_ready.insert(candidate.job_id.to_owned());
                    }
                }
            }
        }
        Ok(ready)
    })
    .await?
    .value)
}

/// Join Stop to the caller's authorized job-guard transaction. The guard also
/// protects each source batch, so the cursor includes the last committed batch.
/// Returns the pause log message if the transition was applied.
pub(super) async fn pause_actor_seed_in(
    tx: &Tx,
    job_id: &str,
    task_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<String>, TxError> {
    let Some(head) = seed_action_head_in(tx, job_id, task_id, SeedTaskState::Running).await? else {
        return Ok(None);
    };
    let Some(cursor) = seed_cursor_in(tx, job_id, &head, SeedTaskState::Running).await? else {
        return Ok(None);
    };
    if let SeedCursor::Saved(checkpoint) = &cursor {
        checkpoint.pause_in(tx, job_id, now).await?;
    }
    let (done, total) = cursor.counts();
    jobs::run(
        tx,
        tx.query(
            "UPDATE setup_resource:actor_catalog SET revision=(revision ?? 0)+1 RETURN NONE;
             LET $open=SELECT VALUE id FROM attempt
               WHERE task=$task AND epoch=$epoch AND finished_at=NONE;
             UPDATE $open SET finished_at=<datetime>$now,
               duration_ms=duration::millis(<datetime>$now-started_at),outcome='paused' RETURN NONE;
             UPDATE $task SET state='paused',lease_epoch+=1,lease_owner='',process_owner='',
               lease_until=NONE,heartbeat_at=NONE,finished_at=NONE,updated_at=<datetime>$now,
               active_ms=math::sum((SELECT VALUE duration_ms ?? 0 FROM attempt WHERE task=$task))
               RETURN NONE;
             UPDATE $job SET state='paused',phase='Paused by user',resume_queued=false,worker_owner='',
               active_since=NONE,heartbeat_at=NONE,finished_at=NONE,updated_at=<datetime>$now,
               checkpoint_activity_at=<datetime>$now,progress_done=$done,progress_total=$total RETURN NONE;",
        )
        .bind(("job", jobs::rid("job", job_id)))
        .bind(("task", jobs::rid("task", task_id)))
        .bind(("epoch", head.lease_epoch))
        .bind(("now", jobs::ts(now)))
        .bind(("done", done))
        .bind(("total", total)),
    )
    .await?;
    jobs::rollup_in(tx, job_id).await?;
    let message = done
        .zip(total)
        .and_then(|(done, total)| {
            let percent = progress_percentage(done as u64, total as u64)?;
            Some(format!(
                "Paused by user after processing {done} of {total} actor rows ({percent}%)."
            ))
        })
        .unwrap_or_else(|| "Paused by user".to_owned());
    Ok(Some(message))
}

/// Resume the same pinned source and task by emitting a new outbox revision.
pub(super) async fn resume_paused_actor_seed_in(
    tx: &Tx,
    job_id: &str,
    task_id: &str,
    now: DateTime<Utc>,
) -> Result<bool, TxError> {
    let Some(head) = seed_action_head_in(tx, job_id, task_id, SeedTaskState::Paused).await? else {
        return Ok(false);
    };
    if seed_cursor_in(tx, job_id, &head, SeedTaskState::Paused)
        .await?
        .is_none()
    {
        return Ok(false);
    }
    jobs::run(
        tx,
        tx.query(
            "UPDATE setup_resource:actor_catalog SET revision=(revision ?? 0)+1 RETURN NONE;
             UPDATE $task SET state='queued',lease_epoch+=1,max_attempts+=1,finished_at=NONE,
               next_eligible_at=<datetime>$now,updated_at=<datetime>$now,
               error_category='',error_message='' RETURN NONE;
             UPDATE $job SET state='queued',phase='Queued to resume',resume_queued=true,finished_at=NONE,
               checkpoint_activity_at=<datetime>$now,updated_at=<datetime>$now,
               error_category='',error_summary='' RETURN NONE;",
        )
        .bind(("job", jobs::rid("job", job_id)))
        .bind(("task", jobs::rid("task", task_id)))
        .bind(("now", jobs::ts(now))),
    )
    .await?;
    Ok(true)
}

/// The exact state from which a checkpointable Actor Seed can be cancelled.
pub(super) enum SeedCancelSource {
    Paused,
    ResumedQueued,
}

/// Terminally cancel checkpointed work and release its Actor Seed slot.
/// Committed actors and their index work are preserved.
pub(super) async fn cancel_checkpointed_actor_seed_in(
    tx: &Tx,
    job_id: &str,
    task_id: &str,
    source: SeedCancelSource,
    now: DateTime<Utc>,
) -> Result<bool, TxError> {
    let (state, phase) = match source {
        SeedCancelSource::Paused => (SeedTaskState::Paused, "Cancelled while paused"),
        SeedCancelSource::ResumedQueued => {
            (SeedTaskState::ResumedQueued, "Cancelled before resuming")
        }
    };
    if seed_action_head_in(tx, job_id, task_id, state)
        .await?
        .is_none()
    {
        return Ok(false);
    }
    actor_catalog::cancel_job_seed_checkpoint_in(tx, job_id, now).await?;
    jobs::run(
        tx,
        tx.query(
            "UPDATE setup_resource:actor_catalog SET revision=(revision ?? 0)+1,
               job_id='',payload_hash='',scope_id='' RETURN NONE;
             UPDATE $task SET state='cancelled',lease_epoch+=1,
               finished_at=<datetime>$now,updated_at=<datetime>$now RETURN NONE;
             UPDATE $job SET state='cancelled',phase=$phase,resume_queued=false,cancel_requested=true,
               stopped=true,finished_at=<datetime>$now,checkpoint_activity_at=<datetime>$now,
               updated_at=<datetime>$now RETURN NONE;",
        )
        .bind(("job", jobs::rid("job", job_id)))
        .bind(("task", jobs::rid("task", task_id)))
        .bind(("phase", phase))
        .bind(("now", jobs::ts(now))),
    )
    .await?;
    Ok(true)
}

/// Requeue one failed Atlas collection task without reusing an attempt number.
///
/// An explicit retry extends the cap only if all prior attempts used it.
/// The new queued epoch and outbox record commit with the reopened job.
pub async fn retry_failed_atlas(
    db: &Surreal<Any>,
    job_id: &str,
    task_id: &str,
    now: DateTime<Utc>,
) -> Result<bool, TxError> {
    if !valid_identity(job_id) || !valid_identity(task_id) {
        return Err(invalid("invalid_dispatch_retry"));
    }
    Ok(run_tx(db, RetryPolicy::default(), |tx| async move {
        retry_failed_atlas_in(&tx, job_id, task_id, now).await
    })
    .await?
    .value)
}

/// Join a dispatched job retry to an authorized caller-owned transaction.
/// Origin/session and action audit are committed by that caller in this TX.
pub(crate) async fn retry_failed_task_in(
    tx: &Tx,
    job_id: &str,
    task_id: &str,
    pool_name: &str,
    operation_name: &str,
    now: DateTime<Utc>,
) -> Result<bool, TxError> {
    if !valid_identity(job_id)
        || !valid_identity(task_id)
        || !valid_identity(pool_name)
        || !valid_identity(operation_name)
    {
        return Err(invalid("invalid_dispatch_retry"));
    }
    let job = jobs::rid("job", job_id);
    let at = jobs::ts(now);
    let mut reply = jobs::run(
        tx,
        tx.query(
            "LET $eligible=(SELECT VALUE id FROM ONLY $job
                    WHERE state='failed' AND operation=$operation_name AND parent=NONE
                    AND !cancel_requested AND !stopped
                    AND (checkpoint_activity_at ?? created_at)>=<datetime>$fresh_after
                    AND !record::exists($retired));
                 LET $enabled=(SELECT VALUE enabled FROM ONLY $pool);
                 UPDATE $task SET state='queued', lease_epoch+=1, recoveries=0,
                    max_attempts=math::max([max_attempts, attempts+1]),
                    finished_at=NONE, updated_at=<datetime>$now, next_eligible_at=<datetime>$now,
                    lease_owner='', process_owner='', lease_until=NONE,
                    error_category='', error_message=''
                 WHERE job=$job AND pool=$pool_name AND operation=$operation_name AND state='failed'
                    AND $eligible=$job AND $enabled=true RETURN VALUE lease_epoch;",
        )
        .bind(("job", job.clone()))
        .bind(("task", jobs::rid("task", task_id)))
        .bind(("pool", jobs::rid("job_dispatch_pool", pool_name)))
        .bind(("pool_name", pool_name.to_owned()))
        .bind(("operation_name", operation_name.to_owned()))
        .bind((
            "fresh_after",
            jobs::ts(now - Duration::hours(jobs::EXECUTION_WINDOW_HOURS)),
        ))
        .bind(("retired", jobs::rid("job_retirement", job_id)))
        .bind(("now", at.clone())),
    )
    .await?;
    let revisions: Vec<i64> = jobs::take(&mut reply, 2)?;
    let Some(revision) = revisions.into_iter().next() else {
        return Ok(false);
    };
    jobs::bump(tx, "job_guard", job_id).await?;
    jobs::run(
        tx,
        tx.query(
            "UPDATE $job SET state='queued', phase='Queued for retry', finished_at=NONE,
                 error_category='', error_summary='', updated_at=<datetime>$now RETURN NONE",
        )
        .bind(("job", job))
        .bind(("now", at.clone())),
    )
    .await?;
    jobs::log_transition_in(
        tx,
        job_id,
        &format!("{task_id}:{revision}:retry"),
        "job.retry",
        "Queued for retry",
        &at,
    )
    .await?;
    Ok(true)
}

/// Join the existing Atlas retry to an authorized caller-owned transaction.
/// Origin/session and action audit are committed by that caller in this TX.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn retry_failed_atlas_in(
    tx: &Tx,
    job_id: &str,
    task_id: &str,
    now: DateTime<Utc>,
) -> Result<bool, TxError> {
    retry_failed_task_in(tx, job_id, task_id, ATLAS_POOL, ATLAS_POOL, now).await
}

/// Recover one bounded page of expired task leases for a pool. The task
/// event makes each requeue's next revision visible to the relay.
pub async fn recover_expired(
    db: &Surreal<Any>,
    pool: &str,
    now: DateTime<Utc>,
) -> Result<usize, TxError> {
    if !valid_pool(pool) {
        return Err(invalid("invalid_dispatch_pool"));
    }
    Ok(run_tx(db, RetryPolicy::default(), |tx| async move {
        let recovered = jobs::interrupt_expired_pool_in(&tx, pool, now).await?;
        let mut reply = jobs::run(
            &tx,
            tx.query(
                "SELECT VALUE record::id(job) FROM task WHERE pool=$pool
                 AND state='failed' AND job.state IN ['queued','running','active'] LIMIT $limit",
            )
            .bind(("pool", pool.to_owned()))
            .bind(("limit", jobs::SWEEP_BATCH)),
        )
        .await?;
        for job_id in jobs::take::<Vec<String>>(&mut reply, 0)? {
            jobs::settle_finished_job_in(&tx, &job_id).await?;
            if pool == setup_jobs::SEED_POOL {
                actor_catalog::fail_paused_job_seed_checkpoint_in(&tx, &job_id, now).await?;
            }
        }
        if pool == setup_jobs::SEED_POOL {
            actor_catalog::repair_failed_job_paused_seed_in(&tx, now).await?;
        }
        Ok(recovered)
    })
    .await?
    .value)
}

#[cfg(test)]
mod tests;

#[cfg(all(test, feature = "embedded"))]
mod relinquish_tests {
    use chrono::{Duration, Utc};

    use super::{
        atlas_worker_availability, claim_delivery, claim_ready, enable_pool, finish_delivery,
        recent_attempts, recover_expired, submit, AtlasWorkerAvailability, DeliveryClaim,
        DeliveryFinish, DeliveryOutcome, PressureStreak, ATLAS_POOL,
    };
    use crate::storage::bootstrap;
    use crate::storage::jobs::{self, NewJob, NewTask};
    use crate::storage::jobs_view;
    use crate::storage::open::Target;
    use crate::storage::processes;
    use crate::storage::repo::Repository;
    use crate::storage::tx::TxError;

    #[tokio::test]
    async fn atlas_availability_requires_enabled_dispatch_and_a_recent_consumer() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::connect(
            &Target::Embedded {
                path: dir.path().join("db"),
            },
            "fixture",
            "atlas_worker_readiness",
        )
        .await
        .unwrap();
        let db = repo.db();
        bootstrap::ensure_network_identity(db).await.unwrap();
        let now = Utc::now();
        processes::beat(db, "process-unrelated-fixture", 1, now)
            .await
            .unwrap();
        assert_eq!(
            atlas_worker_availability(db, now).await.unwrap(),
            AtlasWorkerAvailability::Disabled
        );
        enable_pool(db, ATLAS_POOL).await.unwrap();
        assert_eq!(
            atlas_worker_availability(db, now).await.unwrap(),
            AtlasWorkerAvailability::AwaitingWorker
        );
        processes::beat(db, "atlas-worker-fixture", 1, now)
            .await
            .unwrap();
        assert_eq!(
            atlas_worker_availability(db, now).await.unwrap(),
            AtlasWorkerAvailability::Ready
        );
        let stale = now + Duration::seconds(processes::PROCESS_STALE_SECS + 1);
        assert_eq!(
            atlas_worker_availability(db, stale).await.unwrap(),
            AtlasWorkerAvailability::AwaitingWorker
        );
    }

    #[tokio::test]
    async fn pressure_retries_keep_failure_attempts_and_report_the_starvation_streak() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::connect(
            &Target::Embedded {
                path: dir.path().join("db"),
            },
            "fixture",
            "fixture",
        )
        .await
        .unwrap();
        let db = repo.db();
        bootstrap::ensure_network_identity(db).await.unwrap();
        enable_pool(db, "actor_seed").await.unwrap();
        let now = Utc::now();
        let job = NewJob {
            id: "seed-job-pressure",
            kind: "task",
            operation: "actor_seed",
            parent: None,
            created_at: now,
        };
        let task = NewTask {
            id: "seed-task-pressure",
            job: job.id,
            pool: "actor_seed",
            operation: job.operation,
            priority: 100,
            deps: vec![],
            input_hash: "seed-fingerprint",
            created_at: now,
        };
        assert!(submit(db, &job, &task).await.unwrap());
        db.query("UPDATE type::record('task', $id) SET max_attempts = 2 RETURN NONE")
            .bind(("id", task.id))
            .await
            .unwrap()
            .check()
            .unwrap();

        let mut cursor = now;
        let since_ms = (now + Duration::seconds(60)).timestamp_millis();
        for round in 0..=4 {
            let claimed = claim_ready(db, "actor_seed", &format!("relay-{round}"), cursor)
                .await
                .unwrap()
                .expect("a pressure retry stays queued past max_attempts");
            let DeliveryClaim::Claimed(lease) = claim_delivery(
                db,
                &claimed.envelope,
                &format!("worker-{round}"),
                // Outlive the 60 s step so the lease is live when it finishes.
                120,
                cursor,
                &format!("claim-{round}"),
            )
            .await
            .unwrap() else {
                panic!("expected claimed delivery in round {round}");
            };
            cursor += Duration::seconds(60);
            if round == 4 {
                let attempts = recent_attempts(db, &lease, 16, cursor).await.unwrap();
                assert_eq!(attempts.len(), 5);
                assert_eq!(attempts[0].number, 5);
                assert!(attempts[0].outcome.is_empty(), "the held attempt is open");
                assert_eq!(attempts[0].age_ms, 60_000);
                assert!(attempts[1..].iter().all(|attempt| {
                    attempt.outcome == "retry_scheduled"
                        && attempt.error_message == "setup_worker_memory_pressure"
                }));
                assert_eq!(attempts[4].age_ms, 300_000);
                assert_eq!(attempts[0].duration_ms, 0);
                assert!(attempts[1..]
                    .iter()
                    .all(|attempt| attempt.duration_ms == 60_000));
                assert_eq!(attempts[0].finished_age_ms, None);
                assert_eq!(attempts[1].finished_age_ms, Some(60_000));
                assert_eq!(attempts[1].pressure_since_ms, Some(since_ms));
                assert_eq!(attempts[1].pressure_retry_count, Some(4));
                assert_eq!(attempts[4].pressure_since_ms, Some(since_ms));
                assert_eq!(attempts[4].pressure_retry_count, Some(1));
                break;
            }
            assert_eq!(
                finish_delivery(
                    db,
                    &lease,
                    DeliveryOutcome::PressureRetry {
                        reason: "setup_worker_memory_pressure",
                        delay_secs: 0,
                        streak: PressureStreak {
                            since_ms,
                            retries: round + 1,
                        },
                    },
                    cursor,
                )
                .await
                .unwrap(),
                DeliveryFinish::Requeued
            );
            let detail = jobs_view::job_detail(db, job.id, 10)
                .await
                .unwrap()
                .expect("job detail after a pressure retry");
            assert_eq!(detail.tasks[0].state, "queued");
            assert!(detail.tasks[0].attempts < detail.tasks[0].max_attempts);
        }
    }

    #[tokio::test]
    async fn relinquish_resumes_across_restarts_without_exhausting_max_attempts_or_duplicating_jobs(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::connect(
            &Target::Embedded {
                path: dir.path().join("db"),
            },
            "fixture",
            "fixture",
        )
        .await
        .unwrap();
        let db = repo.db();
        bootstrap::ensure_network_identity(db).await.unwrap();
        enable_pool(db, "actor_seed").await.unwrap();

        let now = Utc::now();
        let job = NewJob {
            id: "seed-job-1",
            kind: "task",
            operation: "actor_seed",
            parent: None,
            created_at: now,
        };
        let task = NewTask {
            id: "seed-task-1",
            job: job.id,
            pool: "actor_seed",
            operation: job.operation,
            priority: 100,
            deps: vec![],
            input_hash: "seed-fingerprint",
            created_at: now,
        };
        assert!(submit(db, &job, &task).await.unwrap());
        db.query("UPDATE type::record('task', $id) SET max_attempts = 2 RETURN NONE")
            .bind(("id", task.id))
            .await
            .unwrap()
            .check()
            .unwrap();

        let mut cursor = now;
        for restart in 0..4 {
            let claimed = claim_ready(db, "actor_seed", &format!("relay-{restart}"), cursor)
                .await
                .unwrap()
                .expect("queued outbox entry before shutdown");
            assert_eq!(claimed.envelope.job_id, job.id);
            let DeliveryClaim::Claimed(lease) = claim_delivery(
                db,
                &claimed.envelope,
                &format!("worker-{restart}"),
                30,
                cursor,
                &format!("claim-{restart}"),
            )
            .await
            .unwrap() else {
                panic!("expected claimed delivery on restart {restart}");
            };
            assert_eq!(lease.task.job_id, job.id);

            cursor += Duration::seconds(5);
            if restart == 0 {
                assert!(matches!(
                    finish_delivery(
                        db,
                        &lease,
                        DeliveryOutcome::Relinquish { reason: "" },
                        cursor,
                    )
                    .await,
                    Err(TxError::Abort(ref code)) if code == "invalid_dispatch_relinquish"
                ));
            }
            assert_eq!(
                finish_delivery(
                    db,
                    &lease,
                    DeliveryOutcome::Relinquish {
                        reason: "local_shutdown",
                    },
                    cursor,
                )
                .await
                .unwrap(),
                DeliveryFinish::Relinquished
            );

            let detail = jobs_view::job_detail(db, job.id, 10)
                .await
                .unwrap()
                .expect("job detail after relinquish");
            assert_eq!(detail.job.id, job.id);
            assert_eq!(detail.job.state, "queued");
            assert!(detail.job.finished_at.is_empty());
            assert!(detail.job.error_category.is_empty());
            assert!(detail.job.error_summary.is_empty());
            assert_eq!(detail.tasks.len(), 1);
            assert_eq!(detail.tasks[0].state, "queued");
            assert!(detail.tasks[0].attempts < detail.tasks[0].max_attempts);
            assert_eq!(detail.attempts.len(), restart + 1);
            let closed = &detail.attempts[0];
            assert_eq!(closed.outcome, "relinquished");
            assert!(!closed.finished_at.is_empty());
            assert_eq!(closed.duration_ms, Some(5000));
            assert!(closed.error_category.is_empty());
            assert!(closed.error_message.is_empty());

            let mut count_res = db
                .query("RETURN count(SELECT VALUE id FROM job)")
                .await
                .unwrap()
                .check()
                .unwrap();
            assert_eq!(count_res.take::<Option<i64>>(0).unwrap(), Some(1));
        }

        let final_claim = claim_ready(db, "actor_seed", "relay-final", cursor)
            .await
            .unwrap()
            .expect("resumable outbox entry after 4 restarts");
        assert_eq!(final_claim.envelope.job_id, job.id);
        let DeliveryClaim::Claimed(final_lease) = claim_delivery(
            db,
            &final_claim.envelope,
            "worker-final",
            30,
            cursor,
            "claim-final",
        )
        .await
        .unwrap() else {
            panic!("expected final reclaim after restarts");
        };
        assert_eq!(final_lease.task.job_id, job.id);
        assert_eq!(
            finish_delivery(
                db,
                &final_lease,
                DeliveryOutcome::Complete {
                    result_ref: "seed-done",
                },
                cursor + Duration::seconds(2),
            )
            .await
            .unwrap(),
            DeliveryFinish::Completed
        );

        let finished = jobs_view::get_job(db, job.id)
            .await
            .unwrap()
            .expect("completed job");
        assert_eq!(finished.id, job.id);
        assert_eq!(finished.state, "completed");
        assert_eq!(finished.result_ref, "seed-done");
        let mut count_res = db
            .query("RETURN count(SELECT VALUE id FROM job)")
            .await
            .unwrap()
            .check()
            .unwrap();
        assert_eq!(count_res.take::<Option<i64>>(0).unwrap(), Some(1));
    }

    #[tokio::test]
    async fn relinquish_returns_stale_when_lease_lost_or_job_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let repo = Repository::connect(
            &Target::Embedded {
                path: dir.path().join("db"),
            },
            "fixture",
            "fixture",
        )
        .await
        .unwrap();
        let db = repo.db();
        bootstrap::ensure_network_identity(db).await.unwrap();
        enable_pool(db, ATLAS_POOL).await.unwrap();

        let now = Utc::now();
        let stale_job = NewJob {
            id: "stale-job-1",
            kind: "task",
            operation: ATLAS_POOL,
            parent: None,
            created_at: now,
        };
        let stale_task = NewTask {
            id: "stale-task-1",
            job: stale_job.id,
            pool: ATLAS_POOL,
            operation: ATLAS_POOL,
            priority: 100,
            deps: vec![],
            input_hash: "stale-input",
            created_at: now,
        };
        assert!(submit(db, &stale_job, &stale_task).await.unwrap());
        let stale_relay = claim_ready(db, ATLAS_POOL, "relay-1", now)
            .await
            .unwrap()
            .unwrap();
        let DeliveryClaim::Claimed(expired_lease) = claim_delivery(
            db,
            &stale_relay.envelope,
            "worker-1",
            5,
            now,
            "claim-expired",
        )
        .await
        .unwrap() else {
            panic!("expected initial claim");
        };
        let expired = now + Duration::seconds(6);
        assert_eq!(
            finish_delivery(
                db,
                &expired_lease,
                DeliveryOutcome::Relinquish {
                    reason: "local_shutdown",
                },
                expired,
            )
            .await
            .unwrap(),
            DeliveryFinish::Stale
        );
        assert_eq!(recover_expired(db, ATLAS_POOL, expired).await.unwrap(), 1);
        let recovered_relay = claim_ready(db, ATLAS_POOL, "relay-2", expired)
            .await
            .unwrap()
            .unwrap();
        let DeliveryClaim::Claimed(active_lease) = claim_delivery(
            db,
            &recovered_relay.envelope,
            "worker-2",
            30,
            expired,
            "claim-recovered",
        )
        .await
        .unwrap() else {
            panic!("expected recovered claim");
        };
        assert_eq!(
            finish_delivery(
                db,
                &expired_lease,
                DeliveryOutcome::Relinquish {
                    reason: "local_shutdown",
                },
                expired,
            )
            .await
            .unwrap(),
            DeliveryFinish::Stale
        );
        assert_eq!(active_lease.task.lease_owner, "worker-2");
        assert_eq!(
            finish_delivery(
                db,
                &active_lease,
                DeliveryOutcome::Complete {
                    result_ref: "recovered-ok",
                },
                expired + Duration::seconds(1),
            )
            .await
            .unwrap(),
            DeliveryFinish::Completed
        );

        let cancelled_job = NewJob {
            id: "cancelled-job-1",
            kind: "task",
            operation: ATLAS_POOL,
            parent: None,
            created_at: expired,
        };
        let cancelled_task = NewTask {
            id: "cancelled-task-1",
            job: cancelled_job.id,
            pool: ATLAS_POOL,
            operation: ATLAS_POOL,
            priority: 100,
            deps: vec![],
            input_hash: "cancel-input",
            created_at: expired,
        };
        assert!(submit(db, &cancelled_job, &cancelled_task).await.unwrap());
        let cancel_relay = claim_ready(db, ATLAS_POOL, "relay-3", expired)
            .await
            .unwrap()
            .unwrap();
        let DeliveryClaim::Claimed(cancel_lease) = claim_delivery(
            db,
            &cancel_relay.envelope,
            "worker-3",
            30,
            expired,
            "claim-cancel",
        )
        .await
        .unwrap() else {
            panic!("expected claim before cancellation");
        };
        jobs::stop_job(
            db,
            cancelled_job.id,
            expired + Duration::seconds(1),
            50,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            finish_delivery(
                db,
                &cancel_lease,
                DeliveryOutcome::Relinquish {
                    reason: "local_shutdown",
                },
                expired + Duration::seconds(2),
            )
            .await
            .unwrap(),
            DeliveryFinish::Stale
        );
        let cancelled_row = jobs_view::get_job(db, cancelled_job.id)
            .await
            .unwrap()
            .expect("cancelled job row");
        assert_eq!(cancelled_row.state, "cancelled");
        assert!(!cancelled_row.finished_at.is_empty());
        let mut task_state = db
            .query("SELECT VALUE state FROM ONLY type::record('task', $id)")
            .bind(("id", cancelled_task.id))
            .await
            .unwrap()
            .check()
            .unwrap();
        assert_eq!(
            task_state.take::<Option<String>>(0).unwrap().as_deref(),
            Some("cancelled")
        );
    }
}
