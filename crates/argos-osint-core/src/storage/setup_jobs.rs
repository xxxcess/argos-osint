//! Immutable staged dataset references and durable backend maintenance admission.
//!
//! Bytes are validated/staged by the server before registration here. Admission
//! pins those bytes, submits the existing Jobs/outbox and records origin in one
//! SurrealDB transaction. No app lifetime, shell process or in-memory queue is
//! an acceptance guarantee. Operation enablement is explicit and defaults off.

use std::collections::BTreeSet;
use std::time::Duration;

use chrono::DateTime;
use chrono::Utc;
use fleetworks_contracts::actor_index::ActorIndexStatus;
use fleetworks_contracts::actor_index::ACTOR_INDEX_ANALYZER;
use fleetworks_contracts::actor_index::ACTOR_INDEX_PROTOCOL;
use fleetworks_contracts::actor_index::ACTOR_INDEX_SCHEMA;
use fleetworks_contracts::context::JobOrigin;
use fleetworks_contracts::context::OriginSource;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::readiness::DatasetKind;
use fleetworks_contracts::readiness::DatasetRef;
use fleetworks_contracts::readiness::MaintenanceOperation;
use fleetworks_contracts::readiness::MaintenanceReceipt;
use fleetworks_contracts::readiness::MaintenanceRequest;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;
use surrealdb::engine::any::Any;
use surrealdb::types::Duration as DbDuration;
use surrealdb::types::SurrealValue;
use surrealdb::IndexedResults;
use surrealdb::Surreal;

use super::connect_registry::RegistryAuthority;
use super::job_context;
use super::job_dispatch;
use super::jobs;
use super::jobs::NewJob;
use super::jobs::NewTask;
use super::repo::Repository;
use super::tx::run_tx;
use super::tx::RetryPolicy;
use super::tx::Tx;
use super::tx::TxError;

pub const SCHEMA: &str = include_str!("schema/setup_jobs.surql");
pub const ACTOR_DATASET_LIMIT: u64 = 256 * 1024 * 1024;
pub const TRAINING_DATASET_LIMIT: u64 = crate::classifier::dataset::MAX_CSV_BYTES;
pub const DATASET_TTL: Duration = Duration::from_secs(24 * 60 * 60);
pub const SEED_POOL: &str = "actor_seed";
pub const TRAIN_POOL: &str = "classifier_train";
pub const REINDEX_POOL: &str = "actor_reindex";

/// Small durable receipt observation; no catalog scan or mutation.
#[derive(Clone, Debug, SurrealValue)]
pub struct SeedObservation {
    pub status: String,
    pub processed: i64,
    pub total: i64,
}

pub async fn actor_seed_observation(repo: &Repository) -> Result<Option<SeedObservation>, TxError> {
    let mut response = repo
        .db()
        .query("SELECT status,processed,total FROM ONLY brain_actor_seed:catalog")
        .await?
        .check()?;
    Ok(response.take(0)?)
}

/// Read the backend-wide Actor Seed slot without disclosing its job or owner.
pub async fn active_actor_seed_state(repo: &Repository) -> Result<Option<String>, TxError> {
    let mut response = repo
        .db()
        .query(format!("{} {LIVE_SEED_SOURCE_QUERY}", resource_row_query()))
        .bind(("resource", jobs::rid("setup_resource", "actor_catalog")))
        .bind(("now", jobs::ts(Utc::now())))
        .await?
        .check()?;
    let row: Option<ResourceRow> = response.take(0)?;
    Ok(match row.as_ref().map(|row| row.active_state.as_str()) {
        Some("queued" | "waiting") => Some("queued".to_owned()),
        Some("running" | "reconciling") => Some("running".to_owned()),
        Some("paused") => Some("paused".to_owned()),
        _ => response
            .take::<Option<LiveSeedSource>>(1)?
            .map(|source| source.status),
    })
}

/// Read the committed seed checkpoint associated with this exact setup job and dataset.
pub async fn actor_seed_checkpoint(
    repo: &Repository,
    job_id: &str,
    fingerprint: &str,
) -> Result<Option<SeedObservation>, TxError> {
    let mut response = repo
        .db()
        .query(
            "SELECT status,processed,total FROM ONLY brain_actor_seed:catalog
             WHERE string::starts_with(owner, $owner_prefix) AND fingerprint=$fingerprint",
        )
        .bind((
            "owner_prefix",
            super::actor_catalog::job_owner_prefix(job_id),
        ))
        .bind(("fingerprint", fingerprint.to_owned()))
        .await?
        .check()?;
    Ok(response.take(0)?)
}

pub fn dataset_limit(kind: DatasetKind) -> u64 {
    match kind {
        DatasetKind::ActorCatalog => ACTOR_DATASET_LIMIT,
        DatasetKind::ClassifierTraining => TRAINING_DATASET_LIMIT,
        _ => 0,
    }
}

pub fn operation_name(operation: MaintenanceOperation) -> &'static str {
    match operation {
        MaintenanceOperation::SeedActors => "actor_seed",
        MaintenanceOperation::TrainClassifier => "classifier_train",
        MaintenanceOperation::ReindexActors => "actor_reindex",
        _ => "unsupported",
    }
}

fn resource_name(operation: MaintenanceOperation) -> &'static str {
    match operation {
        MaintenanceOperation::SeedActors => "actor_catalog",
        MaintenanceOperation::TrainClassifier => "natural_classifier",
        MaintenanceOperation::ReindexActors => "actor_index",
        _ => "unsupported",
    }
}

pub(crate) fn is_setup_operation(operation: &str) -> bool {
    resource_name_for_pool(operation).is_some()
}

fn resource_name_for_pool(pool: &str) -> Option<&'static str> {
    match pool {
        "actor_seed" => Some("actor_catalog"),
        "classifier_train" => Some("natural_classifier"),
        "actor_reindex" => Some("actor_index"),
        _ => None,
    }
}

fn dataset_kind(kind: DatasetKind) -> &'static str {
    match kind {
        DatasetKind::ActorCatalog => "actor_catalog",
        DatasetKind::ClassifierTraining => "classifier_training",
        _ => "unsupported",
    }
}

fn invalid(code: &str) -> TxError {
    TxError::Abort(format!("setup:{code}"))
}

/// Journal ownership/expiry before receiving bytes so cancellation is recoverable.
pub async fn begin_upload(
    repo: &Repository,
    authority: &RegistryAuthority,
    id: &str,
    kind: DatasetKind,
) -> Result<(), TxError> {
    if DatasetRef::new(id.into(), kind, "0".repeat(64), 1).is_err() || dataset_limit(kind) == 0 {
        return Err(invalid("dataset_invalid"));
    }
    repo.db().query("CREATE $row SET dataset_id=$id,scope_id=$scope,kind=$kind,state='partial',expires_at=time::now()+$ttl RETURN NONE")
        .bind(("row",jobs::rid("setup_upload",id))).bind(("id",id.to_owned())).bind(("scope",authority.scope_id().to_owned()))
        .bind(("kind",dataset_kind(kind))).bind(("ttl",DbDuration::from(DATASET_TTL))).await?.check()?;
    Ok(())
}

fn digest(parts: &[&str]) -> String {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

#[derive(SurrealValue)]
struct DatasetRow {
    dataset_id: String,
    scope_id: String,
    kind: String,
    sha256: String,
    size_bytes: i64,
    validated: bool,
    live: bool,
}

fn reference(row: &DatasetRow) -> Result<DatasetRef, TxError> {
    let kind = match row.kind.as_str() {
        "actor_catalog" => DatasetKind::ActorCatalog,
        "classifier_training" => DatasetKind::ClassifierTraining,
        _ => return Err(invalid("dataset_kind")),
    };
    if !row.validated || row.size_bytes <= 0 || row.size_bytes as u64 > dataset_limit(kind) {
        return Err(invalid("dataset_invalid"));
    }
    DatasetRef::new(
        row.dataset_id.clone(),
        kind,
        row.sha256.clone(),
        row.size_bytes as u64,
    )
    .map_err(|_| invalid("dataset_invalid"))
}

async fn dataset_in(tx: &Tx, id: &str) -> Result<DatasetRow, TxError> {
    let mut result = jobs::run(tx, tx.query("SELECT dataset_id, scope_id, kind, sha256, size_bytes, validated, (expires_at > time::now()) AS live FROM ONLY $row")
        .bind(("row", jobs::rid("setup_dataset", id)))).await?;
    jobs::take::<Option<DatasetRow>>(&mut result, 0)?.ok_or_else(|| invalid("dataset_unavailable"))
}

/// Persist only server-validated immutable bytes; request payloads cannot call this.
pub async fn register_dataset(
    repo: &Repository,
    authority: &RegistryAuthority,
    dataset: &DatasetRef,
    ttl: Duration,
) -> Result<(), TxError> {
    dataset.validate().map_err(|_| invalid("dataset_invalid"))?;
    if dataset.size_bytes > dataset_limit(dataset.kind) || ttl.is_zero() || ttl > DATASET_TTL {
        return Err(invalid("dataset_limits"));
    }
    run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        let record = jobs::rid("setup_dataset", &dataset.id);
        let mut existing = jobs::run(&tx, tx.query("SELECT dataset_id, scope_id, kind, sha256, size_bytes, validated, (expires_at > time::now()) AS live FROM ONLY $row").bind(("row", record.clone()))).await?;
        if let Some(row) = jobs::take::<Option<DatasetRow>>(&mut existing, 0)? {
            if row.scope_id == authority.scope_id() && reference(&row)? == *dataset { return Ok(()); }
            return Err(invalid("dataset_identity_conflict"));
        }
        jobs::run(&tx, tx.query("CREATE $row SET dataset_id=$id, scope_id=$scope, kind=$kind, sha256=$hash, size_bytes=$size, validated=true, created_at=time::now(), expires_at=time::now()+$ttl RETURN NONE")
            .bind(("row", record)).bind(("id", dataset.id.clone())).bind(("scope", authority.scope_id().to_owned())).bind(("kind", dataset_kind(dataset.kind)))
            .bind(("hash", dataset.sha256.to_ascii_lowercase())).bind(("size", dataset.size_bytes as i64)).bind(("ttl", DbDuration::from(ttl)))).await?;
        jobs::run(&tx,tx.query("UPDATE $upload SET state='validated',expires_at=time::now()+$ttl WHERE scope_id=$scope RETURN NONE")
            .bind(("upload",jobs::rid("setup_upload",&dataset.id))).bind(("scope",authority.scope_id().to_owned())).bind(("ttl",DbDuration::from(ttl)))).await?;
        Ok(())
    }).await?;
    Ok(())
}

/// Resolve a permitted unexpired opaque reference before interactive admission.
pub async fn dataset(
    repo: &Repository,
    authority: &RegistryAuthority,
    id: &str,
) -> Result<DatasetRef, TxError> {
    let result = run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        let row = dataset_in(&tx, id).await?;
        if row.scope_id != authority.scope_id() || !row.live {
            return Err(invalid("dataset_unavailable"));
        }
        reference(&row)
    })
    .await?;
    Ok(result.value)
}

/// List only permitted unexpired metadata; never scan user/server directories.
pub async fn list_datasets(
    repo: &Repository,
    authority: &RegistryAuthority,
) -> Result<(Vec<DatasetRef>, bool), TxError> {
    let mut result=repo.db().query("SELECT dataset_id,scope_id,kind,sha256,size_bytes,validated,true AS live FROM setup_dataset WHERE scope_id=$scope AND validated=true AND expires_at>time::now() ORDER BY dataset_id LIMIT 101")
        .bind(("scope",authority.scope_id().to_owned())).await?.check()?;
    let mut rows: Vec<DatasetRow> = result.take(0)?;
    let truncated = rows.len() > 100;
    rows.truncate(100);
    Ok((
        rows.iter().map(reference).collect::<Result<Vec<_>, _>>()?,
        truncated,
    ))
}

/// Exact server-owned expired staging object, not an arbitrary cleanup path.
#[derive(Clone, Debug, SurrealValue)]
pub struct ExpiredUpload {
    pub dataset_id: String,
    /// A durable dataset record identifies the final file as a published artifact.
    pub registered: bool,
}

/// Claim a bounded expired/unpinned set. Dataset-row writes fence simultaneous
/// admission pinning; accepted inputs are retained independently of upload TTL.
pub async fn claim_expired_uploads(repo: &Repository) -> Result<Vec<ExpiredUpload>, TxError> {
    // Prune a bounded batch of pins whose owning job is missing or in a
    // terminal non-retryable state first, preserving completed inputs before
    // resetting pinned uploads back to validated.
    let mut stale_response = repo
        .db()
        .query(
            "SELECT VALUE job_id FROM setup_dataset_pin
             WHERE (IF job_id = '' { '' } ELSE { type::record('job', job_id).state ?? '' })
                   IN ['', 'completed', 'cancelled', 'superseded', 'stopped', 'skipped']
             LIMIT 32",
        )
        .await?
        .check()?;
    let stale_jobs: Vec<String> = stale_response.take(0)?;
    if !stale_jobs.is_empty() {
        let unique_jobs: BTreeSet<String> = stale_jobs.into_iter().collect();
        run_tx(repo.db(), RetryPolicy::default(), |tx| {
            let unique_jobs = unique_jobs.clone();
            async move {
                for job_id in unique_jobs {
                    release_dataset_pin_in(&tx, &job_id).await?;
                }
                Ok(())
            }
        })
        .await?;
    }

    // Read-only candidate scan and pin pre-check avoid pin_revision+=1 writes
    // while active or retryable jobs still hold a pin on the dataset.
    let mut candidate_response = repo
        .db()
        .query(
            "SELECT dataset_id, record::exists(type::record('setup_dataset',dataset_id)) AS registered
             FROM setup_upload
             WHERE expires_at<=time::now() AND state IN ['partial','validated','cleanup_pending']
             ORDER BY dataset_id LIMIT 32",
        )
        .await?
        .check()?;
    let candidates: Vec<ExpiredUpload> = candidate_response.take(0)?;
    let mut unpinned_candidates = Vec::new();
    for candidate in candidates {
        let mut pin_check = repo
            .db()
            .query("SELECT VALUE job_id FROM setup_dataset_pin WHERE dataset_id=$id LIMIT 1")
            .bind(("id", candidate.dataset_id.clone()))
            .await?
            .check()?;
        if pin_check.take::<Vec<String>>(0)?.is_empty() {
            unpinned_candidates.push(candidate);
        }
    }
    if unpinned_candidates.is_empty() {
        return Ok(Vec::new());
    }

    let result = run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let unpinned_candidates = unpinned_candidates.clone();
        async move {
            let mut selected = Vec::new();
            for candidate in unpinned_candidates {
                let dataset = jobs::rid("setup_dataset", &candidate.dataset_id);
                let upload = jobs::rid("setup_upload", &candidate.dataset_id);
                jobs::run(
                    &tx,
                    tx.query("UPDATE $row SET pin_revision+=1 RETURN NONE")
                        .bind(("row", dataset.clone())),
                )
                .await?;
                let mut check = jobs::run(
                    &tx,
                    tx.query(
                        "SELECT VALUE job_id FROM setup_dataset_pin WHERE dataset_id=$id LIMIT 1;
                         SELECT VALUE (expires_at <= time::now() AND state IN ['partial','validated','cleanup_pending']) FROM ONLY $upload;",
                    )
                    .bind(("id", candidate.dataset_id.clone()))
                    .bind(("upload", upload.clone())),
                )
                .await?;
                let pinned = !jobs::take::<Vec<String>>(&mut check, 0)?.is_empty();
                let still_eligible = jobs::take::<Option<bool>>(&mut check, 1)? == Some(true);
                if pinned || !still_eligible {
                    continue;
                }
                jobs::run(
                    &tx,
                    tx.query(
                        "UPDATE $dataset SET validated=false RETURN NONE;
                         UPDATE $upload SET state='cleanup_pending' RETURN NONE",
                    )
                    .bind(("dataset", dataset))
                    .bind(("upload", upload)),
                )
                .await?;
                selected.push(candidate);
            }
            Ok(selected)
        }
    })
    .await?;
    Ok(result.value)
}

pub async fn finish_upload_cleanup(repo: &Repository, id: &str) -> Result<(), TxError> {
    repo.db()
        .query("UPDATE $row SET state='cleaned' WHERE state='cleanup_pending' RETURN NONE")
        .bind(("row", jobs::rid("setup_upload", id)))
        .await?
        .check()?;
    Ok(())
}

/// A job's durable pin retains immutable bytes beyond upload expiry.
pub async fn dataset_for_job(
    repo: &Repository,
    job_id: &str,
    expected: &DatasetRef,
) -> Result<DatasetRef, TxError> {
    expected
        .validate()
        .map_err(|_| invalid("dataset_invalid"))?;
    let result = run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        pinned_dataset_in(&tx, job_id, expected).await
    })
    .await?;
    Ok(result.value)
}

async fn pinned_dataset_in(
    tx: &Tx,
    job_id: &str,
    expected: &DatasetRef,
) -> Result<DatasetRef, TxError> {
    let mut pin = jobs::run(
        tx,
        tx.query("SELECT VALUE job_id FROM ONLY $pin").bind((
            "pin",
            jobs::rid("setup_dataset_pin", &digest(&[&expected.id, job_id])),
        )),
    )
    .await?;
    if jobs::take::<Option<String>>(&mut pin, 0)?.as_deref() != Some(job_id) {
        return Err(invalid("dataset_not_pinned"));
    }
    let row = dataset_in(tx, &expected.id).await?;
    let actual = reference(&row)?;
    if actual != *expected {
        return Err(invalid("dataset_identity_conflict"));
    }
    Ok(actual)
}

/// Validate the recorded Actor Seed payload and its retained staging pin.
pub(super) async fn seed_resume_dataset_in(
    tx: &Tx,
    job_id: &str,
    payload_json: &str,
) -> Result<Option<DatasetRef>, TxError> {
    let Ok(payload) = serde_json::from_str::<SetupPayload>(payload_json) else {
        return Ok(None);
    };
    let Some(dataset) = payload.dataset.filter(|dataset| {
        payload.operation == MaintenanceOperation::SeedActors
            && dataset.kind == DatasetKind::ActorCatalog
            && dataset.validate().is_ok()
    }) else {
        return Ok(None);
    };
    match pinned_dataset_in(tx, job_id, &dataset).await {
        Ok(dataset) => Ok(Some(dataset)),
        Err(TxError::Abort(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Explicit operator hook, enabled only after its real durable consumer exists.
pub async fn enable_operation(
    db: &Surreal<Any>,
    operation: MaintenanceOperation,
    enabled: bool,
) -> Result<(), TxError> {
    if operation_name(operation) == "unsupported" {
        return Err(invalid("unsupported_operation"));
    }
    db.query("UPSERT $row SET enabled=$enabled RETURN NONE")
        .bind((
            "row",
            jobs::rid("setup_dispatch", operation_name(operation)),
        ))
        .bind(("enabled", enabled))
        .await?
        .check()?;
    Ok(())
}

#[derive(SurrealValue)]
struct RetryOperationRow {
    operation: String,
    payload_hash: String,
    scope_id: String,
}

const RESOURCE_ACTIVE_STATE_EXPR: &str = "IF job_id != '' {
    IF type::record('job',job_id).state IN ['queued','running','waiting','reconciling','paused'] {
        type::record('job',job_id).state
    } ELSE {
        IF array::len((SELECT VALUE id FROM task WHERE job=type::record('job',$parent.job_id)
            AND state NOT IN ['completed','failed','cancelled','superseded','stopped','skipped'] LIMIT 1))>0
        { 'running' } ELSE { '' }
    }
  } ELSE { '' } AS active_state";

#[must_use]
fn resource_row_query() -> String {
    format!(
        "SELECT job_id, payload_hash, scope_id, {RESOURCE_ACTIVE_STATE_EXPR} FROM ONLY $resource;"
    )
}

const LIVE_SEED_SOURCE_QUERY: &str = "SELECT status,owner FROM ONLY brain_actor_seed:catalog
    WHERE status='paused' OR (status='running' AND lease_until>$now);";

#[derive(SurrealValue)]
struct LiveSeedSource {
    status: String,
    owner: String,
}

fn retry_resource_query(operation: &str) -> String {
    let resource_row = resource_row_query();
    let source = if operation == SEED_POOL {
        LIVE_SEED_SOURCE_QUERY
    } else {
        ""
    };
    format!(
        "SELECT VALUE enabled FROM ONLY $dispatch;
         {resource_row}
         SELECT operation, payload_hash, scope_id FROM ONLY $op;
         {source}"
    )
}

fn seed_source_busy_for(source: Option<&LiveSeedSource>, operation: &str, job_id: &str) -> bool {
    if operation != SEED_POOL {
        return false;
    }
    source.is_some_and(|source| {
        // A new delivery for this exact job may take over its old running
        // source lease. A direct import or a different job owns its own slot.
        source.status == "paused"
            || !source
                .owner
                .starts_with(&super::actor_catalog::job_owner_prefix(job_id))
    })
}

/// Distinguish a real actor source lock from host capacity before starting
/// a delivery. The source transaction still revalidates ownership on acquire.
pub async fn seed_source_owned_elsewhere(
    repo: &Repository,
    job_id: &str,
    now: DateTime<Utc>,
) -> Result<bool, TxError> {
    let mut reply = repo
        .db()
        .query(LIVE_SEED_SOURCE_QUERY)
        .bind(("now", jobs::ts(now)))
        .await?
        .check()?;
    let source: Option<LiveSeedSource> = jobs::take(&mut reply, 0)?;
    Ok(source.is_some_and(|source| {
        !source
            .owner
            .starts_with(&super::actor_catalog::job_owner_prefix(job_id))
    }))
}

fn retry_seed_source_busy(
    response: &mut IndexedResults,
    operation: &str,
    job_id: &str,
) -> Result<bool, TxError> {
    if operation != SEED_POOL {
        return Ok(false);
    }
    let source: Option<LiveSeedSource> = jobs::take(response, 3)?;
    Ok(seed_source_busy_for(source.as_ref(), operation, job_id))
}

#[derive(SurrealValue)]
struct BatchDispatchRow {
    id: String,
    enabled: bool,
}

#[derive(SurrealValue)]
struct BatchResourceRow {
    id: String,
    job_id: String,
    active_state: String,
}

impl BatchResourceRow {
    fn active(&self) -> bool {
        !self.job_id.is_empty() && !self.active_state.is_empty()
    }
}

#[derive(SurrealValue)]
struct BatchOperationRow {
    id: String,
    operation: String,
}

/// Batch-check which failed setup jobs can safely be retried on their resources
/// in one database round trip.
pub(crate) async fn batch_retry_ready_db(
    db: &Surreal<Any>,
    candidates: &[(&str, &str)],
) -> Result<std::collections::HashSet<String>, TxError> {
    use std::collections::HashMap;
    use std::collections::HashSet;

    if candidates.is_empty() {
        return Ok(HashSet::new());
    }
    let mut dispatches = Vec::new();
    let mut resources = Vec::new();
    let mut ops = Vec::new();
    let mut seen_ops = HashSet::new();
    let mut seen_res = HashSet::new();
    for &(job_id, operation) in candidates {
        let Some(resource) = resource_name_for_pool(operation) else {
            continue;
        };
        if seen_ops.insert(operation) {
            dispatches.push(jobs::rid("setup_dispatch", operation));
        }
        if seen_res.insert(resource) {
            resources.push(jobs::rid("setup_resource", resource));
        }
        ops.push(jobs::rid("setup_operation", job_id));
    }
    if ops.is_empty() {
        return Ok(HashSet::new());
    }
    let query = format!(
        "SELECT record::id(id) AS id, (enabled ?? false) AS enabled FROM setup_dispatch WHERE id IN $dispatches;
         SELECT record::id(id) AS id, job_id, {RESOURCE_ACTIVE_STATE_EXPR} FROM setup_resource WHERE id IN $resources;
         SELECT record::id(id) AS id, operation FROM setup_operation WHERE id IN $ops;
         {LIVE_SEED_SOURCE_QUERY}"
    );
    let mut response = db
        .query(query)
        .bind(("dispatches", dispatches))
        .bind(("resources", resources))
        .bind(("ops", ops))
        .bind(("now", jobs::ts(Utc::now())))
        .await?
        .check()?;
    let dispatch_rows: Vec<BatchDispatchRow> = response.take(0)?;
    let resource_rows: Vec<BatchResourceRow> = response.take(1)?;
    let op_rows: Vec<BatchOperationRow> = response.take(2)?;
    let seed_source: Option<LiveSeedSource> = response.take(3)?;

    let dispatch_enabled: HashMap<String, bool> = dispatch_rows
        .into_iter()
        .map(|row| (row.id, row.enabled))
        .collect();
    let resource_by_id: HashMap<String, BatchResourceRow> = resource_rows
        .into_iter()
        .map(|row| (row.id.clone(), row))
        .collect();
    let stored_op: HashMap<String, String> = op_rows
        .into_iter()
        .map(|row| (row.id, row.operation))
        .collect();

    let mut ready = HashSet::new();
    for &(job_id, operation) in candidates {
        let Some(resource) = resource_name_for_pool(operation) else {
            continue;
        };
        let enabled = dispatch_enabled.get(operation).copied() == Some(true);
        let resource_busy = resource_by_id
            .get(resource)
            .is_some_and(|row| row.active() && row.job_id != job_id);
        let op_matches = stored_op.get(job_id).map(String::as_str) == Some(operation);
        if enabled
            && !resource_busy
            && op_matches
            && !seed_source_busy_for(seed_source.as_ref(), operation, job_id)
        {
            ready.insert(job_id.to_owned());
        }
    }
    Ok(ready)
}

/// Serialize and re-bind a retried setup job onto its resource slot inside the caller TX.
pub(crate) async fn claim_retry_resource_in(
    tx: &Tx,
    job_id: &str,
    operation: &str,
) -> Result<bool, TxError> {
    let Some(resource_key) = resource_name_for_pool(operation) else {
        return Ok(false);
    };
    let resource = jobs::rid("setup_resource", resource_key);
    jobs::run(
        tx,
        tx.query("UPSERT $resource SET revision=(revision ?? 0)+1 RETURN NONE")
            .bind(("resource", resource.clone())),
    )
    .await?;
    if operation == "classifier_train" {
        super::classifier_activation::require_unambiguous_resource_in(tx).await?;
    }
    let mut response = jobs::run(
        tx,
        tx.query(retry_resource_query(operation))
            .bind(("dispatch", jobs::rid("setup_dispatch", operation)))
            .bind(("resource", resource.clone()))
            .bind(("op", jobs::rid("setup_operation", job_id)))
            .bind(("now", jobs::ts(Utc::now()))),
    )
    .await?;
    let enabled: Option<bool> = jobs::take(&mut response, 0)?;
    let existing: Option<ResourceRow> = jobs::take(&mut response, 1)?;
    let stored: Option<RetryOperationRow> = jobs::take(&mut response, 2)?;
    if enabled != Some(true)
        || existing.is_some_and(|row| row.active() && row.job_id != job_id)
        || retry_seed_source_busy(&mut response, operation, job_id)?
    {
        return Ok(false);
    }
    let Some(stored) = stored.filter(|row| row.operation == operation) else {
        return Ok(false);
    };
    jobs::run(
        tx,
        tx.query(
            "UPDATE $resource SET job_id=$job, payload_hash=$hash, scope_id=$scope RETURN NONE",
        )
        .bind(("resource", resource))
        .bind(("job", job_id.to_owned()))
        .bind(("hash", stored.payload_hash))
        .bind(("scope", stored.scope_id)),
    )
    .await?;
    Ok(true)
}

/// Whether the operator enabled a real consumer; missing schema/config is not success.
pub async fn operation_enabled(
    repo: &Repository,
    operation: MaintenanceOperation,
) -> Result<bool, TxError> {
    let mut result = repo
        .db()
        .query("SELECT VALUE enabled FROM ONLY $row")
        .bind((
            "row",
            jobs::rid("setup_dispatch", operation_name(operation)),
        ))
        .await?
        .check()?;
    Ok(result.take::<Option<bool>>(0)? == Some(true))
}

/// Worker payload contains immutable references, never raw keys or user paths.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SetupPayload {
    pub operation: MaintenanceOperation,
    pub dataset: Option<DatasetRef>,
}

#[derive(SurrealValue)]
struct ResourceRow {
    job_id: String,
    payload_hash: String,
    scope_id: String,
    active_state: String,
}

impl ResourceRow {
    fn active(&self) -> bool {
        !self.active_state.is_empty()
    }
}

#[derive(SurrealValue)]
struct RequestRow {
    payload_hash: String,
    receipt_json: String,
}

async fn save_receipt_in(
    tx: &Tx,
    request_key: &str,
    payload_hash: &str,
    receipt: &MaintenanceReceipt,
) -> Result<(), TxError> {
    let encoded = serde_json::to_string(receipt).map_err(|_| invalid("receipt_invalid"))?;
    jobs::run(
        tx,
        tx.query("CREATE $row SET payload_hash=$hash, receipt_json=$receipt RETURN NONE")
            .bind(("row", jobs::rid("setup_request", request_key)))
            .bind(("hash", payload_hash.to_owned()))
            .bind(("receipt", encoded)),
    )
    .await?;
    Ok(())
}

#[derive(SurrealValue)]
struct StoredResult {
    payload_json: String,
    result_json: String,
}

fn completed_input_key(operation: &str, sha256: &str) -> surrealdb::types::RecordId {
    jobs::rid(
        "setup_completed_input",
        &digest(&[operation, &sha256.to_ascii_lowercase()]),
    )
}

fn successful_dataset(operation: &str, stored: &StoredResult) -> Option<DatasetRef> {
    let payload: SetupPayload = serde_json::from_str(&stored.payload_json).ok()?;
    if operation_name(payload.operation) != operation {
        return None;
    }
    let dataset = payload.dataset?;
    dataset.validate().ok()?;
    let result: serde_json::Value = serde_json::from_str(&stored.result_json).ok()?;
    if result["operation"].as_str() != Some(operation)
        || result["dataset_sha256"].as_str() != Some(dataset.sha256.as_str())
    {
        return None;
    }
    let complete = match operation {
        SEED_POOL => {
            let total = result["total"].as_u64();
            result["database_seeded"].as_bool() == Some(true)
                && total.is_some_and(|total| total > 0)
                && result["processed"].as_u64() == total
        }
        TRAIN_POOL => {
            result["engine"].as_str() == Some("natural")
                && result["candidate_model_id"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty())
                && result["activation_requested"].as_bool() == Some(false)
        }
        _ => false,
    };
    complete.then_some(dataset)
}

async fn remember_completed_input(
    tx: &Tx,
    operation: &str,
    dataset: &DatasetRef,
) -> Result<(), TxError> {
    jobs::run(
        tx,
        tx.query("UPSERT $record SET completed=true, operation=$operation RETURN NONE")
            .bind(("record", completed_input_key(operation, &dataset.sha256)))
            .bind(("operation", operation.to_owned())),
    )
    .await?;
    Ok(())
}

/// Record completed setup input as part of the terminal job transaction. The
/// worker result must describe the exact admitted dataset and successful domain work.
pub(super) async fn record_completed_input_in(
    tx: &Tx,
    task: &jobs::ClaimedTask,
) -> Result<(), TxError> {
    if !matches!(task.pool.as_str(), SEED_POOL | TRAIN_POOL) {
        return Ok(());
    }
    let mut response = jobs::run(
        tx,
        tx.query(
            "SELECT payload_json, result_json FROM ONLY $operation
             WHERE content_reuse=true AND payload_hash=$hash
                AND (SELECT VALUE state FROM ONLY $job)='completed'",
        )
        .bind(("operation", jobs::rid("setup_operation", &task.job_id)))
        .bind(("hash", task.input_hash.clone()))
        .bind(("job", jobs::rid("job", &task.job_id))),
    )
    .await?;
    if let Some(stored) = jobs::take::<Option<StoredResult>>(&mut response, 0)? {
        if let Some(dataset) = successful_dataset(&task.pool, &stored) {
            remember_completed_input(tx, &task.pool, &dataset).await?;
        }
    }
    Ok(())
}

async fn persist_completed_input_for_job_in(tx: &Tx, job_id: &str) -> Result<(), TxError> {
    #[derive(SurrealValue)]
    struct CompletedOperation {
        operation: String,
        payload_json: String,
        result_json: String,
    }
    let mut response = jobs::run(
        tx,
        tx.query(
            "SELECT operation, payload_json, result_json FROM ONLY $op
             WHERE operation IN $setup_pools AND result_json != ''",
        )
        .bind(("op", jobs::rid("setup_operation", job_id)))
        .bind(("setup_pools", vec![SEED_POOL, TRAIN_POOL])),
    )
    .await?;
    let Some(stored) = jobs::take::<Option<CompletedOperation>>(&mut response, 0)? else {
        return Ok(());
    };
    let Some(dataset) = successful_dataset(
        &stored.operation,
        &StoredResult {
            payload_json: stored.payload_json,
            result_json: stored.result_json,
        },
    ) else {
        return Ok(());
    };
    let key = completed_input_key(&stored.operation, &dataset.sha256);
    let mut exists = jobs::run(
        tx,
        tx.query("RETURN record::exists($record)")
            .bind(("record", key)),
    )
    .await?;
    if jobs::take::<Option<bool>>(&mut exists, 0)? != Some(true) {
        remember_completed_input(tx, &stored.operation, &dataset).await?;
    }
    Ok(())
}

/// Release dataset pins owned by `job_id` once its owning job is missing or in
/// a terminal non-retryable state, persisting completed-input history first when
/// needed and resetting unpinned uploads from `'pinned'` back to `'validated'`.
pub(super) async fn release_dataset_pin_in(tx: &Tx, job_id: &str) -> Result<(), TxError> {
    let mut pin_response = jobs::run(
        tx,
        tx.query("SELECT VALUE dataset_id FROM setup_dataset_pin WHERE job_id = $job")
            .bind(("job", job_id.to_owned())),
    )
    .await?;
    let dataset_ids: Vec<String> = jobs::take(&mut pin_response, 0)?;
    if dataset_ids.is_empty() {
        return Ok(());
    }
    let job_state = if job_id.is_empty() {
        None
    } else {
        let mut state_response = jobs::run(
            tx,
            tx.query("SELECT VALUE state FROM ONLY $job_record")
                .bind(("job_record", jobs::rid("job", job_id))),
        )
        .await?;
        jobs::take::<Option<String>>(&mut state_response, 0)?
    };
    let terminal_non_retryable = matches!(
        job_state.as_deref(),
        None | Some("completed" | "cancelled" | "superseded" | "stopped" | "skipped")
    );
    if !terminal_non_retryable {
        return Ok(());
    }
    if job_state.as_deref() == Some("completed") && !job_id.is_empty() {
        persist_completed_input_for_job_in(tx, job_id).await?;
    }
    jobs::run(
        tx,
        tx.query("DELETE setup_dataset_pin WHERE job_id = $job RETURN NONE")
            .bind(("job", job_id.to_owned())),
    )
    .await?;
    let unique_datasets: BTreeSet<String> = dataset_ids.into_iter().collect();
    for dataset_id in unique_datasets {
        jobs::run(
            tx,
            tx.query(
                "UPDATE $upload SET state = 'validated'
                 WHERE state = 'pinned'
                   AND array::len((SELECT VALUE job_id FROM setup_dataset_pin WHERE dataset_id = $target_dataset LIMIT 1)) = 0
                 RETURN NONE",
            )
            .bind(("upload", jobs::rid("setup_upload", &dataset_id)))
            .bind(("target_dataset", dataset_id)),
        )
        .await?;
    }
    Ok(())
}

/// Retain verified legacy input completion before its job history is removed.
pub(super) async fn retain_completed_inputs_in(tx: &Tx, job_ids: &[String]) -> Result<(), TxError> {
    #[derive(SurrealValue)]
    struct CompletedSetup {
        job_id: String,
        operation: String,
        payload_json: String,
        result_json: String,
    }

    let mut response = jobs::run(
        tx,
        tx.query(
            "SELECT record::id(id) AS job_id,operation,payload_json,result_json FROM $operations
             WHERE operation IN $setup_pools AND result_json!=''
               AND type::record('job',record::id(id)).state='completed';",
        )
        .bind((
            "operations",
            job_ids
                .iter()
                .map(|id| jobs::rid("setup_operation", id))
                .collect::<Vec<_>>(),
        ))
        .bind(("setup_pools", vec![SEED_POOL, TRAIN_POOL])),
    )
    .await?;
    let records: Vec<CompletedSetup> = jobs::take(&mut response, 0)?;
    for record in records {
        let Some(dataset) = successful_dataset(
            &record.operation,
            &StoredResult {
                payload_json: record.payload_json,
                result_json: record.result_json,
            },
        ) else {
            continue;
        };
        let mut response = jobs::run(
            tx,
            tx.query(
                "RETURN $pin.job_id=$job AND $dataset.validated
                   AND $dataset.kind=$kind AND $dataset.sha256=$sha AND $dataset.size_bytes=$size;",
            )
            .bind((
                "pin",
                jobs::rid("setup_dataset_pin", &digest(&[&dataset.id, &record.job_id])),
            ))
            .bind(("job", record.job_id))
            .bind(("dataset", jobs::rid("setup_dataset", &dataset.id)))
            .bind(("kind", dataset_kind(dataset.kind)))
            .bind(("sha", dataset.sha256.to_ascii_lowercase()))
            .bind(("size", dataset.size_bytes as i64)),
        )
        .await?;
        if jobs::take::<Option<bool>>(&mut response, 0)? == Some(true) {
            remember_completed_input(tx, &record.operation, &dataset).await?;
        }
    }
    Ok(())
}

/// Minimal setup facts suitable for a registered Embedded maintenance operator.
pub struct EmbeddedSetupObservation {
    pub catalog_sha256: Option<String>,
    pub training_completed: bool,
}

pub async fn embedded_setup_observation(
    repo: &Repository,
) -> Result<EmbeddedSetupObservation, TxError> {
    let mut response = repo
        .db()
        .query(
            "SELECT VALUE fingerprint FROM ONLY brain_actor_seed:catalog
             WHERE status='complete' AND total>0 AND processed=total
                AND array::len((SELECT VALUE id FROM brain_actor WHERE scope_key=$scope LIMIT 1))>0;
             RETURN array::len((SELECT VALUE id FROM setup_completed_input
                WHERE operation=$training AND completed=true LIMIT 1))>0;",
        )
        .bind(("scope", crate::actor_catalog::SCOPE))
        .bind(("training", TRAIN_POOL))
        .await?
        .check()?;
    let catalog_sha256 = response
        .take::<Option<String>>(0)?
        .filter(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .map(|hash| hash.to_ascii_lowercase());
    let mut training_completed = response.take::<Option<bool>>(1)? == Some(true);
    if !training_completed {
        // Legacy successful Jobs records are authoritative while still retained.
        let mut legacy = repo.db().query(
            "SELECT payload_json, result_json FROM setup_operation WHERE operation=$training
             AND result_json!='' AND type::record('job', record::id(id)).state='completed' LIMIT 16"
        )
        .bind(("training", TRAIN_POOL))
        .await?
        .check()?;
        let stored: Vec<StoredResult> = legacy.take(0)?;
        training_completed = stored
            .iter()
            .any(|result| successful_dataset(TRAIN_POOL, result).is_some());
    }
    Ok(EmbeddedSetupObservation {
        catalog_sha256,
        training_completed,
    })
}

async fn completed_dataset_in(
    tx: &Tx,
    operation: &str,
    dataset: &DatasetRef,
) -> Result<bool, TxError> {
    if operation == SEED_POOL {
        // A prior import does not replace an incomplete or empty current catalog.
        if !catalog_complete_in(tx).await? {
            return Ok(false);
        }
        let mut response = jobs::run(
            tx,
            tx.query("SELECT VALUE fingerprint FROM ONLY brain_actor_seed:catalog"),
        )
        .await?;
        if jobs::take::<Option<String>>(&mut response, 0)?
            .is_some_and(|fingerprint| fingerprint.eq_ignore_ascii_case(&dataset.sha256))
        {
            remember_completed_input(tx, operation, dataset).await?;
            return Ok(true);
        }
    }
    let mut response = jobs::run(
        tx,
        tx.query("RETURN record::exists($record)")
            .bind(("record", completed_input_key(operation, &dataset.sha256))),
    )
    .await?;
    if jobs::take::<Option<bool>>(&mut response, 0)? == Some(true) {
        return Ok(true);
    }

    // Legacy setup operations have durable results and pins (or already-released
    // completed operations bound to validated datasets) without content receipts.
    // Read only results bound to the same validated SHA and successful job state.
    let mut response = jobs::run(
        tx,
        tx.query(
            "LET $datasets=SELECT VALUE dataset_id FROM setup_dataset
                WHERE kind=$kind AND sha256=$sha AND size_bytes=$size AND validated=true;
             LET $jobs=SELECT VALUE type::record('setup_operation', job_id) FROM setup_dataset_pin
                WHERE dataset_id IN $datasets AND type::record('job',job_id).state='completed';
             RETURN $datasets;
             SELECT payload_json, result_json FROM $jobs WHERE operation=$operation AND result_json!='';
             SELECT payload_json, result_json FROM setup_operation
                WHERE operation=$operation AND result_json!=''
                  AND type::record('job', record::id(id)).state='completed'
                  AND string::contains(string::lowercase(result_json), $sha)
                LIMIT 32;",
        )
        .bind(("kind", dataset_kind(dataset.kind)))
        .bind(("sha", dataset.sha256.to_ascii_lowercase()))
        .bind(("size", dataset.size_bytes as i64))
        .bind(("operation", operation.to_owned())),
    )
    .await?;
    let datasets: Vec<String> = jobs::take(&mut response, 2)?;
    let pinned_results: Vec<StoredResult> = jobs::take(&mut response, 3)?;
    let unpinned_results: Vec<StoredResult> = jobs::take(&mut response, 4)?;
    if pinned_results.iter().any(|stored| {
        successful_dataset(operation, stored)
            .is_some_and(|previous| same_content(&previous, dataset))
    }) || unpinned_results.iter().any(|stored| {
        successful_dataset(operation, stored).is_some_and(|previous| {
            same_content(&previous, dataset) && datasets.contains(&previous.id)
        })
    }) {
        remember_completed_input(tx, operation, dataset).await?;
        return Ok(true);
    }
    Ok(false)
}

fn same_content(left: &DatasetRef, right: &DatasetRef) -> bool {
    left.kind == right.kind
        && left.size_bytes == right.size_bytes
        && left.sha256.eq_ignore_ascii_case(&right.sha256)
}

async fn resource_has_same_content(
    tx: &Tx,
    existing: &ResourceRow,
    expected: &DatasetRef,
    operation: MaintenanceOperation,
) -> Result<bool, TxError> {
    let mut response = jobs::run(
        tx,
        tx.query("SELECT VALUE payload_json FROM ONLY $row WHERE payload_hash=$hash")
            .bind(("row", jobs::rid("setup_operation", &existing.job_id)))
            .bind(("hash", existing.payload_hash.clone())),
    )
    .await?;
    let json: Option<String> = jobs::take(&mut response, 0)?;
    let payload: Option<SetupPayload> = json
        .map(|json| serde_json::from_str(&json).map_err(|_| invalid("payload_invalid")))
        .transpose()?;
    Ok(payload.is_some_and(|payload| {
        payload.operation == operation
            && payload
                .dataset
                .is_some_and(|dataset| same_content(&dataset, expected))
    }))
}

/// Fence catalog replacement and deletion in the same transaction as index admission.
pub async fn require_seeded_actors_in(transaction: &Tx) -> Result<(), TxError> {
    let slot = lock_actor_seed_slot_in(transaction).await?;
    if slot.active() || !catalog_complete_in(transaction).await? {
        return Err(TxError::Abort("maintenance:actors_not_seeded".into()));
    }
    Ok(())
}

/// Direct maintenance uses the same slot fence as the interactive seed queue.
pub(super) async fn fence_unclaimed_seed_in(transaction: &Tx) -> Result<(), TxError> {
    if lock_actor_seed_slot_in(transaction).await?.active() {
        return Err(invalid("resource_busy"));
    }
    Ok(())
}

async fn lock_actor_seed_slot_in(transaction: &Tx) -> Result<ResourceRow, TxError> {
    let mut seed = jobs::run(
        transaction,
        transaction
            .query(format!(
                "UPSERT $resource SET revision=(revision ?? 0)+1 RETURN NONE; {}",
                resource_row_query()
            ))
            .bind(("resource", jobs::rid("setup_resource", "actor_catalog"))),
    )
    .await?;
    jobs::take::<Option<ResourceRow>>(&mut seed, 1)?.ok_or_else(|| invalid("resource_unavailable"))
}

async fn catalog_complete_in(tx: &Tx) -> Result<bool, TxError> {
    let mut result = jobs::run(
        tx,
        tx.query(
            "RETURN count(UPDATE brain_actor_seed:catalog SET status='complete'
                            WHERE status='complete' AND total>0 AND processed=total RETURN VALUE id)=1;
             RETURN count(UPDATE (SELECT VALUE id FROM brain_actor WHERE scope_key=$scope LIMIT 1)
                           SET scope_key=$scope RETURN VALUE id)=1;",
        )
        .bind(("scope", crate::actor_catalog::SCOPE)),
    )
    .await?;
    let seed_ready: Option<bool> = jobs::take(&mut result, 0)?;
    let actors_present: Option<bool> = jobs::take(&mut result, 1)?;
    Ok(seed_ready == Some(true) && actors_present == Some(true))
}

#[derive(SurrealValue)]
struct IndexSource {
    deployment_id: String,
    source_epoch: String,
    index_generation: String,
    next_sequence: i64,
    acknowledged_sequence: i64,
    backfill_complete: bool,
    pending_json: String,
    blocked: bool,
    pressure_paused: bool,
    backlog_paused: bool,
    rebuild_reason: String,
}

async fn index_already_serving_in(
    tx: &Tx,
    context: &RegisteredContext,
    status: Option<&ActorIndexStatus>,
) -> Result<bool, TxError> {
    let pending = || invalid("actor_index_observation_pending");
    let status = status.ok_or_else(pending)?;
    if status.protocol != ACTOR_INDEX_PROTOCOL
        || status.schema_version != ACTOR_INDEX_SCHEMA
        || status.analyzer_version != ACTOR_INDEX_ANALYZER
        || status.deployment_id != context.deployment_id
        || status.source_epoch.is_empty()
    {
        return Err(pending());
    }

    // This also serializes against a canonical source write or acknowledgement.
    super::actor_search_outbox::guard(tx).await?;
    let mut result = jobs::run(
        tx,
        tx.query(
            "SELECT deployment_id, source_epoch, index_generation, next_sequence,
                acknowledged_sequence, backfill_complete, pending_json, blocked,
                pressure_paused, backlog_paused,
                ((SELECT VALUE reason_code FROM ONLY actor_search_rebuild:catalog) ?? '') AS rebuild_reason
             FROM ONLY actor_search_control:catalog",
        ),
    )
    .await?;
    let source = jobs::take::<Option<IndexSource>>(&mut result, 0)?.ok_or_else(pending)?;
    if !source.deployment_id.is_empty()
        && (source.deployment_id != status.deployment_id
            || source.source_epoch != status.source_epoch)
    {
        return Err(pending());
    }
    if status.recovery_available
        || source.blocked
        || !source.rebuild_reason.is_empty()
        || (status.state == "degraded" && status.reason_code.is_some())
    {
        return Ok(false);
    }
    if status.rebuilding.is_some()
        || source.pressure_paused
        || source.backlog_paused
        || status
            .pressure
            .as_ref()
            .is_some_and(|pressure| pressure.paused)
    {
        return Err(pending());
    }
    if status.state == "not_built" {
        return Ok(false);
    }
    let active = status.active.as_ref().ok_or_else(pending)?;
    if !source.index_generation.is_empty()
        && active.generation != source.index_generation
        && status.state == "ready"
    {
        // A genuinely different generation may require a new full build.
        return Ok(false);
    }
    let caught_up = status.state == "ready"
        && active.source_complete
        && active.generation == source.index_generation
        && active.visible_checkpoint == active.committed_checkpoint
        && i64::try_from(active.visible_checkpoint).ok() == Some(source.next_sequence)
        && source.acknowledged_sequence == source.next_sequence
        && source.backfill_complete
        && source.pending_json.is_empty();
    if caught_up {
        Ok(true)
    } else {
        // A matching generation continues to catch up through the existing feed.
        Err(pending())
    }
}

/// Join setup admission to the caller's existing durable acceptance transaction.
/// The caller constructs origin from validated context/effective configuration.
pub async fn admit_in(
    tx: &Tx,
    authority: &RegistryAuthority,
    context: &RegisteredContext,
    origin: &JobOrigin,
    operation: MaintenanceOperation,
    request: &MaintenanceRequest,
) -> Result<MaintenanceReceipt, TxError> {
    admit_with_mode(
        tx,
        authority,
        context,
        origin,
        operation,
        request,
        AdmissionMode::Standard,
    )
    .await
}

enum AdmissionMode<'a> {
    Standard,
    Embedded(Option<&'a ActorIndexStatus>),
}

/// Admit local backend work with durable input reuse and fresh serving-index evidence.
pub async fn admit_embedded_in(
    tx: &Tx,
    authority: &RegistryAuthority,
    context: &RegisteredContext,
    origin: &JobOrigin,
    operation: MaintenanceOperation,
    request: &MaintenanceRequest,
    index_status: Option<&ActorIndexStatus>,
) -> Result<MaintenanceReceipt, TxError> {
    admit_with_mode(
        tx,
        authority,
        context,
        origin,
        operation,
        request,
        AdmissionMode::Embedded(index_status),
    )
    .await
}

async fn admit_with_mode(
    tx: &Tx,
    authority: &RegistryAuthority,
    context: &RegisteredContext,
    origin: &JobOrigin,
    operation: MaintenanceOperation,
    request: &MaintenanceRequest,
    mode: AdmissionMode<'_>,
) -> Result<MaintenanceReceipt, TxError> {
    let embedded = matches!(mode, AdmissionMode::Embedded(_));
    request
        .validate(operation)
        .map_err(|_| invalid("invalid_request"))?;
    if origin.request_id != request.request_id {
        return Err(invalid("effective_configuration_required"));
    }
    if request.context.registration_id != context.registration_id
        || request.context.expected_registration_revision != context.registration_revision
        || request.context.expected_context_revision != context.context_revision
    {
        return Err(invalid("context_revision_changed"));
    }
    let pool = operation_name(operation);
    let id = format!(
        "setup-{}",
        digest(&[
            &context.deployment_id,
            &context.registration_id,
            pool,
            &request.request_id
        ])
    );
    let payload = SetupPayload {
        operation,
        dataset: request.dataset.clone(),
    };
    let payload_json = serde_json::to_string(&payload).map_err(|_| invalid("invalid_payload"))?;
    let payload_hash = digest(&[&payload_json]);
    let mut replay = jobs::run(
        tx,
        tx.query("SELECT payload_hash,receipt_json FROM ONLY $row")
            .bind(("row", jobs::rid("setup_request", &id))),
    )
    .await?;
    if let Some(replay) = jobs::take::<Option<RequestRow>>(&mut replay, 0)? {
        if replay.payload_hash != payload_hash {
            return Err(invalid("request_conflict"));
        }
        let receipt: MaintenanceReceipt =
            serde_json::from_str(&replay.receipt_json).map_err(|_| invalid("receipt_invalid"))?;
        if receipt.already_completed {
            validate_noop_in(tx, authority, context, origin).await?;
            return Ok(receipt);
        }
        job_context::record_admission_in(
            tx,
            authority,
            context,
            origin,
            &receipt.job_id,
            pool,
            false,
        )
        .await?;
        return Ok(receipt);
    }
    // Exact accepted replay retains its first receipt even after a later
    // configuration save. New work must still match the effective snapshot.
    if request
        .context
        .expected_configuration_revision
        .is_some_and(|revision| revision != origin.configuration_revision)
    {
        return Err(invalid("configuration_revision_changed"));
    }
    if embedded && operation == MaintenanceOperation::ReindexActors {
        require_seeded_actors_in(tx).await?;
    }
    let mut enabled = jobs::run(
        tx,
        tx.query("SELECT VALUE enabled FROM ONLY $row")
            .bind(("row", jobs::rid("setup_dispatch", pool))),
    )
    .await?;
    if jobs::take::<Option<bool>>(&mut enabled, 0)? != Some(true) {
        return Err(invalid("dispatch_unavailable"));
    }
    if let Some(expected) = &request.dataset {
        jobs::run(
            tx,
            tx.query("UPDATE $row SET pin_revision+=1 RETURN NONE")
                .bind(("row", jobs::rid("setup_dataset", &expected.id))),
        )
        .await?;
        let row = dataset_in(tx, &expected.id).await?;
        if !row.live || row.scope_id != authority.scope_id() || reference(&row)? != *expected {
            return Err(invalid("dataset_unavailable"));
        }
    }
    let resource = jobs::rid("setup_resource", resource_name(operation));
    jobs::run(
        tx,
        tx.query("UPSERT $resource SET revision=(revision ?? 0)+1 RETURN NONE")
            .bind(("resource", resource.clone())),
    )
    .await?;
    if operation == MaintenanceOperation::TrainClassifier {
        super::classifier_activation::require_unambiguous_resource_in(tx).await?;
    }
    // The revision guard creates an empty resource on first admission. Never
    // construct a record ID from that initial empty job_id.
    let mut resource_row = jobs::run(
        tx,
        tx.query(resource_row_query())
            .bind(("resource", resource.clone())),
    )
    .await?;
    let existing: Option<ResourceRow> = jobs::take(&mut resource_row, 0)?;
    if let Some(existing) = existing.filter(ResourceRow::active) {
        if operation == MaintenanceOperation::SeedActors
            || existing.scope_id != authority.scope_id()
        {
            return Err(invalid("resource_busy"));
        }
        if existing.payload_hash != payload_hash {
            let same_content = match &request.dataset {
                Some(dataset) if embedded => {
                    resource_has_same_content(tx, &existing, dataset, operation).await?
                }
                _ => false,
            };
            if !same_content {
                return Err(invalid("resource_busy"));
            }
        }
        job_context::record_admission_in(
            tx,
            authority,
            context,
            origin,
            &existing.job_id,
            pool,
            false,
        )
        .await?;
        let receipt = MaintenanceReceipt::new(
            existing.job_id,
            operation,
            origin.clone(),
            request.dataset.clone(),
            true,
        );
        save_receipt_in(tx, &id, &payload_hash, &receipt).await?;
        return Ok(receipt);
    }
    if operation == MaintenanceOperation::SeedActors {
        let mut source = jobs::run(
            tx,
            tx.query(LIVE_SEED_SOURCE_QUERY)
                .bind(("now", jobs::ts(Utc::now()))),
        )
        .await?;
        if jobs::take::<Option<LiveSeedSource>>(&mut source, 0)?.is_some() {
            return Err(invalid("resource_busy"));
        }
    }
    let complete = match (mode, request.dataset.as_ref()) {
        (AdmissionMode::Embedded(_), Some(dataset)) => {
            completed_dataset_in(tx, pool, dataset).await?
        }
        (AdmissionMode::Embedded(status), None)
            if operation == MaintenanceOperation::ReindexActors =>
        {
            index_already_serving_in(tx, context, status).await?
        }
        _ => false,
    };
    if complete {
        validate_noop_in(tx, authority, context, origin).await?;
        let receipt =
            MaintenanceReceipt::completed(operation, origin.clone(), request.dataset.clone());
        save_receipt_in(tx, &id, &payload_hash, &receipt).await?;
        return Ok(receipt);
    }
    let task_id = format!("{id}-execute");
    let now = Utc::now();
    let created = job_dispatch::submit_in(
        tx,
        &NewJob {
            id: &id,
            operation: pool,
            kind: "maintenance",
            parent: None,
            created_at: now,
        },
        &NewTask {
            id: &task_id,
            job: &id,
            pool,
            operation: pool,
            input_hash: &payload_hash,
            priority: 0,
            deps: Vec::new(),
            created_at: now,
        },
    )
    .await?;
    if created {
        jobs::run(tx, tx.query("CREATE $row SET operation=$operation, payload_json=$payload, payload_hash=$hash, scope_id=$scope, updated_at=time::now() RETURN NONE")
            .bind(("row", jobs::rid("setup_operation", &id))).bind(("operation", pool)).bind(("payload", payload_json)).bind(("hash", payload_hash.clone())).bind(("scope", authority.scope_id().to_owned()))).await?;
        if embedded && request.dataset.is_some() {
            jobs::run(
                tx,
                tx.query("UPDATE $row SET content_reuse=true RETURN NONE")
                    .bind(("row", jobs::rid("setup_operation", &id))),
            )
            .await?;
        }
        if let Some(dataset) = &request.dataset {
            jobs::run(
                tx,
                tx.query("CREATE $pin SET dataset_id=$dataset, job_id=$job RETURN NONE")
                    .bind((
                        "pin",
                        jobs::rid("setup_dataset_pin", &digest(&[&dataset.id, &id])),
                    ))
                    .bind(("dataset", dataset.id.clone()))
                    .bind(("job", id.clone())),
            )
            .await?;
            jobs::run(
                tx,
                tx.query("UPDATE $upload SET state='pinned' RETURN NONE")
                    .bind(("upload", jobs::rid("setup_upload", &dataset.id))),
            )
            .await?;
        }
    }
    job_context::record_admission_in(tx, authority, context, origin, &id, pool, created).await?;
    jobs::run(
        tx,
        tx.query(
            "UPDATE $resource SET job_id=$job, payload_hash=$hash, scope_id=$scope RETURN NONE",
        )
        .bind(("resource", resource))
        .bind(("job", id.clone()))
        .bind(("hash", payload_hash.clone()))
        .bind(("scope", authority.scope_id().to_owned())),
    )
    .await?;
    let receipt = MaintenanceReceipt::new(
        id.clone(),
        operation,
        origin.clone(),
        request.dataset.clone(),
        !created,
    );
    save_receipt_in(tx, &id, &payload_hash, &receipt).await?;
    Ok(receipt)
}

async fn validate_noop_in(
    tx: &Tx,
    authority: &RegistryAuthority,
    context: &RegisteredContext,
    origin: &JobOrigin,
) -> Result<(), TxError> {
    if origin.source != OriginSource::Native {
        return Err(invalid("invalid_source"));
    }
    job_context::validate_admission_context_in(tx, authority, context, origin).await
}

/// Read one durable immutable payload for an actually claimed task.
pub async fn payload(
    repo: &Repository,
    job_id: &str,
    expected_hash: &str,
) -> Result<SetupPayload, TxError> {
    #[derive(SurrealValue)]
    struct PayloadRow {
        payload_json: String,
        payload_hash: String,
    }
    let mut result = repo
        .db()
        .query("SELECT payload_json, payload_hash FROM ONLY $row")
        .bind(("row", jobs::rid("setup_operation", job_id)))
        .await?
        .check()?;
    let row: Option<PayloadRow> = result.take(0)?;
    let row = row
        .filter(|row| row.payload_hash == expected_hash)
        .ok_or_else(|| invalid("payload_unavailable"))?;
    serde_json::from_str(&row.payload_json).map_err(|_| invalid("payload_invalid"))
}

/// Persist safe bounded worker result metadata; the dispatch lease owns terminal status.
pub async fn record_result(
    repo: &Repository,
    claimed: &jobs::ClaimedTask,
    result: &serde_json::Value,
) -> Result<(), TxError> {
    let encoded = serde_json::to_string(result).map_err(|_| invalid("result_invalid"))?;
    if encoded.len() > 64 * 1024 {
        return Err(invalid("result_too_large"));
    }
    run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let encoded = encoded.clone();
        async move {
            jobs::bump(&tx, "job_guard", &claimed.root_id).await?;
            let now = Utc::now().to_rfc3339();
            let fence = jobs::fence(&tx, claimed, &now).await?;
            if !fence.is_some_and(|fence| !fence.cancelled && jobs::holds(&fence, claimed)) {
                return Err(invalid("execution_lease_lost"));
            }
            jobs::run(
                &tx,
                tx.query("UPDATE $row SET result_json=$result, updated_at=time::now() RETURN NONE")
                    .bind(("row", jobs::rid("setup_operation", &claimed.job_id)))
                    .bind(("result", encoded)),
            )
            .await?;
            Ok(())
        }
    })
    .await?;
    Ok(())
}

/// Read bounded result metadata for an already authorized job. This trusted
/// storage adapter does not itself grant HTTP activity or private-data access.
pub async fn result_for_job(
    repo: &Repository,
    job_id: &str,
) -> Result<Option<serde_json::Value>, TxError> {
    if job_id.is_empty() || job_id.len() > 512 || job_id.chars().any(char::is_control) {
        return Err(invalid("job_invalid"));
    }
    let mut response = repo
        .db()
        .query("SELECT VALUE result_json FROM ONLY $row")
        .bind(("row", jobs::rid("setup_operation", job_id)))
        .await?
        .check()?;
    let result: Option<String> = response.take(0)?;
    match result {
        Some(result) if result.is_empty() => Ok(None),
        Some(result) if result.len() <= 64 * 1024 => serde_json::from_str(&result)
            .map(Some)
            .map_err(|_| invalid("result_invalid")),
        Some(_) => Err(invalid("result_too_large")),
        None => Ok(None),
    }
}

/// Progress describes committed domain work under the currently held task lease.
pub async fn record_progress(
    repo: &Repository,
    claimed: &jobs::ClaimedTask,
    phase: &str,
    done: u64,
    total: u64,
) -> Result<(), TxError> {
    if phase.len() > 128
        || phase.chars().any(char::is_control)
        || done > total
        || total > i64::MAX as u64
    {
        return Err(invalid("progress_invalid"));
    }
    run_tx(repo.db(),RetryPolicy::default(),|tx|async move {
        jobs::bump(&tx,"job_guard",&claimed.root_id).await?;
        let now=Utc::now().to_rfc3339();
        let fence=jobs::fence(&tx,claimed,&now).await?;
        if !fence.is_some_and(|fence|!fence.cancelled&&jobs::holds(&fence,claimed)){return Err(invalid("execution_lease_lost"));}
        jobs::run(&tx,tx.query("UPDATE $job SET phase=$phase,progress_done=$done,progress_total=$total,updated_at=time::now() RETURN NONE")
            .bind(("job",jobs::rid("job",&claimed.job_id))).bind(("phase",phase.to_owned())).bind(("done",done as i64)).bind(("total",total as i64))).await?;
        Ok(())
    }).await?;
    Ok(())
}

/// Publish actual scan progress when a cheap authoritative total is unavailable.
pub async fn record_progress_unknown_total(
    repo: &Repository,
    claimed: &jobs::ClaimedTask,
    phase: &str,
    done: u64,
) -> Result<(), TxError> {
    if phase.len() > 128 || phase.chars().any(char::is_control) || done > i64::MAX as u64 {
        return Err(invalid("progress_invalid"));
    }
    run_tx(repo.db(),RetryPolicy::default(),|tx|async move {
        jobs::bump(&tx,"job_guard",&claimed.root_id).await?;
        let now=Utc::now().to_rfc3339();
        let fence=jobs::fence(&tx,claimed,&now).await?;
        if !fence.is_some_and(|fence|!fence.cancelled&&jobs::holds(&fence,claimed)){return Err(invalid("execution_lease_lost"));}
        jobs::run(&tx,tx.query("UPDATE $job SET phase=$phase,progress_done=$done,progress_total=NONE,updated_at=time::now() RETURN NONE")
            .bind(("job",jobs::rid("job",&claimed.job_id))).bind(("phase",phase.to_owned())).bind(("done",done as i64))).await?;
        Ok(())
    }).await?;
    Ok(())
}

#[cfg(all(test, feature = "embedded"))]
mod pin_lifecycle_tests {
    use chrono::Utc;
    use fleetworks_contracts::connect::RegistrationEnsureRequest;
    use fleetworks_contracts::context::JobOrigin;
    use fleetworks_contracts::context::MutationContext;
    use fleetworks_contracts::context::OriginSource;
    use fleetworks_contracts::context::RegisteredContext;
    use fleetworks_contracts::readiness::DatasetKind;
    use fleetworks_contracts::readiness::DatasetRef;
    use fleetworks_contracts::readiness::MaintenanceOperation;
    use fleetworks_contracts::readiness::MaintenanceRequest;
    use serde_json::json;

    use super::super::bootstrap;
    use super::super::connect_registry;
    use super::super::connect_registry::RegistryAuthority;
    use super::super::job_actions;
    use super::super::job_actions::Action;
    use super::super::job_context::InteractiveAdmission;
    use super::super::job_dispatch;
    use super::super::job_dispatch::DeliveryClaim;
    use super::super::job_dispatch::DeliveryFinish;
    use super::super::job_dispatch::DeliveryOutcome;
    use super::super::jobs;
    use super::super::open::Target;
    use super::super::repo::Repository;
    use super::super::tx::run_tx;
    use super::super::tx::RetryPolicy;
    use super::*;

    fn test_authority() -> RegistryAuthority {
        RegistryAuthority::new("pin-scope", "pin-native", "pin-epoch")
            .expect("synthetic pin authority")
    }

    async fn setup_repo(name: &str) -> (tempfile::TempDir, Repository, RegisteredContext) {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = Repository::connect(
            &Target::Embedded {
                path: dir.path().join("db"),
            },
            "argos",
            name,
        )
        .await
        .expect("embedded repo");
        bootstrap::ensure_network_identity(repo.db())
            .await
            .expect("network identity");
        connect_registry::initialize_control(repo.db())
            .await
            .expect("registry control");
        job_dispatch::ensure_queue_transport(repo.db(), SEED_POOL)
            .await
            .expect("seed queue transport");
        job_dispatch::enable_pool(repo.db(), SEED_POOL)
            .await
            .expect("seed pool");
        enable_operation(repo.db(), MaintenanceOperation::SeedActors, true)
            .await
            .expect("seed operation");
        let authority = test_authority();
        let ensure = connect_registry::ensure(
            &repo,
            &authority,
            &RegistrationEnsureRequest::new(
                "ensure-pin-test".into(),
                Some("192.0.2.91".parse().expect("synthetic ip")),
                "pin-install".into(),
            ),
        )
        .await
        .expect("registration")
        .receipt;
        let context = connect_registry::registration_context(
            &repo,
            &authority,
            &ensure.registration_id,
            ensure.revision,
        )
        .await
        .expect("context");
        (dir, repo, context)
    }

    fn make_dataset(id: &str, ch: char) -> DatasetRef {
        DatasetRef::new(
            id.into(),
            DatasetKind::ActorCatalog,
            ch.to_string().repeat(64),
            128,
        )
        .expect("dataset ref")
    }

    async fn register_uploaded(repo: &Repository, dataset: &DatasetRef) {
        let authority = test_authority();
        begin_upload(repo, &authority, &dataset.id, dataset.kind)
            .await
            .expect("begin upload");
        register_dataset(repo, &authority, dataset, DATASET_TTL)
            .await
            .expect("register dataset");
    }

    async fn admit_seed(
        repo: &Repository,
        context: &RegisteredContext,
        request_id: &str,
        dataset: &DatasetRef,
        embedded: bool,
    ) -> MaintenanceReceipt {
        let authority = test_authority();
        let request = MaintenanceRequest::for_seed(
            request_id.into(),
            MutationContext::new(context),
            dataset.clone(),
        )
        .expect("seed request");
        let origin = JobOrigin::new(
            context,
            OriginSource::Native,
            request_id.into(),
            "2026-01-01T00:00:00Z".into(),
            1,
            Vec::new(),
        );
        run_tx(repo.db(), RetryPolicy::default(), |tx| {
            let authority = authority.clone();
            let context = context.clone();
            let origin = origin.clone();
            let request = request.clone();
            async move {
                if embedded {
                    admit_embedded_in(
                        &tx,
                        &authority,
                        &context,
                        &origin,
                        MaintenanceOperation::SeedActors,
                        &request,
                        None,
                    )
                    .await
                } else {
                    admit_in(
                        &tx,
                        &authority,
                        &context,
                        &origin,
                        MaintenanceOperation::SeedActors,
                        &request,
                    )
                    .await
                }
            }
        })
        .await
        .expect("admit seed")
        .value
    }

    async fn claim_seed_lease(repo: &Repository, label: &str) -> job_dispatch::DeliveryLease {
        let relay = job_dispatch::claim_ready(repo.db(), SEED_POOL, "pin-relay", Utc::now())
            .await
            .expect("claim ready")
            .expect("outbox row");
        job_dispatch::mark_published(repo.db(), &relay, Utc::now())
            .await
            .expect("mark published");
        match job_dispatch::claim_delivery(
            repo.db(),
            &relay.envelope,
            "pin-worker",
            300,
            Utc::now(),
            &format!("claim-{label}"),
        )
        .await
        .expect("claim delivery")
        {
            DeliveryClaim::Claimed(lease) => *lease,
            other => panic!("expected claimed delivery, got {other:?}"),
        }
    }

    async fn pin_revision(repo: &Repository, dataset_id: &str) -> Option<i64> {
        let mut res = repo
            .db()
            .query("SELECT VALUE pin_revision FROM ONLY $row")
            .bind(("row", jobs::rid("setup_dataset", dataset_id)))
            .await
            .expect("query pin_revision")
            .check()
            .expect("pin_revision check");
        res.take(0).expect("take pin_revision")
    }

    async fn upload_state(repo: &Repository, dataset_id: &str) -> Option<String> {
        let mut res = repo
            .db()
            .query("SELECT VALUE state FROM ONLY $row")
            .bind(("row", jobs::rid("setup_upload", dataset_id)))
            .await
            .expect("query upload state")
            .check()
            .expect("upload state check");
        res.take(0).expect("take upload state")
    }

    async fn dataset_validated(repo: &Repository, dataset_id: &str) -> Option<bool> {
        let mut res = repo
            .db()
            .query("SELECT VALUE validated FROM ONLY $row")
            .bind(("row", jobs::rid("setup_dataset", dataset_id)))
            .await
            .expect("query dataset validated")
            .check()
            .expect("dataset validated check");
        res.take(0).expect("take dataset validated")
    }

    async fn pin_jobs_for(repo: &Repository, dataset_id: &str) -> Vec<String> {
        let mut res = repo
            .db()
            .query("SELECT VALUE job_id FROM setup_dataset_pin WHERE dataset_id = $id")
            .bind(("id", dataset_id.to_owned()))
            .await
            .expect("query pins")
            .check()
            .expect("pins check");
        res.take(0).expect("take pins")
    }

    #[tokio::test]
    async fn active_and_failed_pins_survive_expiry_with_zero_pin_revision_writes() {
        let (_dir, repo, context) = setup_repo("active_failed_survival").await;
        let ds_queued = make_dataset("ds-queued", 'a');
        let ds_failed = make_dataset("ds-failed", 'b');
        register_uploaded(&repo, &ds_queued).await;
        register_uploaded(&repo, &ds_failed).await;

        let failed_receipt = admit_seed(&repo, &context, "req-failed", &ds_failed, false).await;
        let lease = claim_seed_lease(&repo, "fail").await;
        assert_eq!(lease.task.job_id, failed_receipt.job_id);
        assert_eq!(
            job_dispatch::finish_delivery(
                repo.db(),
                &lease,
                DeliveryOutcome::Failed {
                    reason: "offline_fixture"
                },
                Utc::now(),
            )
            .await
            .expect("fail delivery"),
            DeliveryFinish::Failed
        );

        let queued_receipt = admit_seed(&repo, &context, "req-queued", &ds_queued, false).await;

        let rev_queued_before = pin_revision(&repo, &ds_queued.id).await;
        let rev_failed_before = pin_revision(&repo, &ds_failed.id).await;

        repo.db()
            .query(
                "UPDATE setup_dataset SET expires_at = time::now() - 1s RETURN NONE;
                 UPDATE setup_upload SET expires_at = time::now() - 1s RETURN NONE;",
            )
            .await
            .expect("expire datasets")
            .check()
            .expect("expire check");

        assert!(claim_expired_uploads(&repo)
            .await
            .expect("claim expired")
            .is_empty());
        assert_eq!(pin_revision(&repo, &ds_queued.id).await, rev_queued_before);
        assert_eq!(pin_revision(&repo, &ds_failed.id).await, rev_failed_before);
        assert_eq!(
            upload_state(&repo, &ds_queued.id).await.as_deref(),
            Some("pinned")
        );
        assert_eq!(
            upload_state(&repo, &ds_failed.id).await.as_deref(),
            Some("pinned")
        );
        assert_eq!(
            pin_jobs_for(&repo, &ds_queued.id).await,
            [queued_receipt.job_id]
        );
        assert_eq!(
            pin_jobs_for(&repo, &ds_failed.id).await,
            [failed_receipt.job_id]
        );

        // Even if an upload state is 'validated' while a pin exists, the pre-check
        // skips before opening run_tx, producing zero pin_revision writes.
        repo.db()
            .query("UPDATE $upload SET state = 'validated' RETURN NONE")
            .bind(("upload", jobs::rid("setup_upload", &ds_queued.id)))
            .await
            .expect("reset upload state")
            .check()
            .expect("reset check");
        assert!(claim_expired_uploads(&repo)
            .await
            .expect("claim with precheck")
            .is_empty());
        assert_eq!(pin_revision(&repo, &ds_queued.id).await, rev_queued_before);
        assert_eq!(dataset_validated(&repo, &ds_queued.id).await, Some(true));
        assert_eq!(pin_jobs_for(&repo, &ds_queued.id).await.len(), 1);
    }

    #[tokio::test]
    async fn complete_delivery_persists_non_reuse_input_releases_pin_and_allows_reclamation() {
        let (_dir, repo, context) = setup_repo("complete_non_reuse").await;
        let ds = make_dataset("ds-complete", 'c');
        register_uploaded(&repo, &ds).await;

        // Standard admission leaves content_reuse unset; completion must still
        // persist setup_completed_input before deleting setup_dataset_pin.
        let receipt = admit_seed(&repo, &context, "req-complete", &ds, false).await;
        assert_eq!(upload_state(&repo, &ds.id).await.as_deref(), Some("pinned"));
        assert_eq!(pin_jobs_for(&repo, &ds.id).await, [receipt.job_id.clone()]);

        let lease = claim_seed_lease(&repo, "complete").await;
        record_result(
            &repo,
            &lease.task,
            &json!({
                "operation": "actor_seed",
                "dataset_sha256": ds.sha256,
                "processed": 3,
                "total": 3,
                "database_seeded": true,
            }),
        )
        .await
        .expect("record result");
        assert_eq!(
            job_dispatch::finish_delivery(
                repo.db(),
                &lease,
                DeliveryOutcome::Complete {
                    result_ref: "seed-ok"
                },
                Utc::now(),
            )
            .await
            .expect("finish delivery"),
            DeliveryFinish::Completed
        );

        assert!(pin_jobs_for(&repo, &ds.id).await.is_empty());
        assert_eq!(
            upload_state(&repo, &ds.id).await.as_deref(),
            Some("validated")
        );
        let mut completed_res = repo
            .db()
            .query("RETURN record::exists($record)")
            .bind(("record", completed_input_key(SEED_POOL, &ds.sha256)))
            .await
            .expect("check completed input")
            .check()
            .expect("completed input check");
        assert_eq!(completed_res.take::<Option<bool>>(0).unwrap(), Some(true));

        repo.db()
            .query(
                "UPDATE setup_dataset SET expires_at = time::now() - 1s RETURN NONE;
                 UPDATE setup_upload SET expires_at = time::now() - 1s RETURN NONE;",
            )
            .await
            .expect("expire completed dataset")
            .check()
            .expect("expire check");
        let rev_before = pin_revision(&repo, &ds.id).await.unwrap_or(0);
        let claimed = claim_expired_uploads(&repo)
            .await
            .expect("reclaim unpinned upload");
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].dataset_id, ds.id);
        assert!(claimed[0].registered);
        assert_eq!(pin_revision(&repo, &ds.id).await, Some(rev_before + 1));
        assert_eq!(dataset_validated(&repo, &ds.id).await, Some(false));
        assert_eq!(
            upload_state(&repo, &ds.id).await.as_deref(),
            Some("cleanup_pending")
        );

        finish_upload_cleanup(&repo, &ds.id)
            .await
            .expect("finish cleanup");
        assert_eq!(
            upload_state(&repo, &ds.id).await.as_deref(),
            Some("cleaned")
        );

        // New upload with same content sha256 still reuses the retained completed input.
        let ds_repeat = make_dataset("ds-repeat", 'c');
        register_uploaded(&repo, &ds_repeat).await;
        let repeat_receipt = admit_seed(&repo, &context, "req-repeat", &ds_repeat, true).await;
        assert!(repeat_receipt.already_completed && repeat_receipt.job_id.is_empty());
    }

    #[tokio::test]
    async fn legacy_terminal_and_missing_pins_are_pruned_and_checkpoint_cancel_releases_pin() {
        let (_dir, repo, context) = setup_repo("legacy_and_cancel").await;

        // 1. Legacy completed job still holding pin with no setup_completed_input.
        let ds_legacy = make_dataset("ds-legacy", 'd');
        register_uploaded(&repo, &ds_legacy).await;
        let legacy_job = "legacy-completed-job";
        let legacy_payload = serde_json::to_string(&SetupPayload {
            operation: MaintenanceOperation::SeedActors,
            dataset: Some(ds_legacy.clone()),
        })
        .unwrap();
        let legacy_result = json!({
            "operation": "actor_seed",
            "dataset_sha256": ds_legacy.sha256,
            "processed": 4,
            "total": 4,
            "database_seeded": true,
        })
        .to_string();
        repo.db()
            .query(
                "CREATE $job SET kind='maintenance',operation='actor_seed',root=$job,state='completed',
                   created_at=time::now(),updated_at=time::now(),finished_at=time::now() RETURN NONE;
                 CREATE $op SET operation='actor_seed',payload_json=$payload,payload_hash='h',
                   scope_id='pin-scope',result_json=$result,updated_at=time::now() RETURN NONE;
                 CREATE $pin SET dataset_id=$ds,job_id=$job_id RETURN NONE;
                 UPDATE $upload SET state='pinned',expires_at=time::now()-1s RETURN NONE;
                 UPDATE $dataset SET expires_at=time::now()-1s RETURN NONE;",
            )
            .bind(("job", jobs::rid("job", legacy_job)))
            .bind(("op", jobs::rid("setup_operation", legacy_job)))
            .bind(("pin", jobs::rid("setup_dataset_pin", &digest(&[&ds_legacy.id, legacy_job]))))
            .bind(("upload", jobs::rid("setup_upload", &ds_legacy.id)))
            .bind(("dataset", jobs::rid("setup_dataset", &ds_legacy.id)))
            .bind(("payload", legacy_payload))
            .bind(("result", legacy_result))
            .bind(("ds", ds_legacy.id.clone()))
            .bind(("job_id", legacy_job.to_owned()))
            .await
            .expect("seed legacy pin")
            .check()
            .expect("legacy seed check");

        // 2. Orphaned pin whose job record is missing.
        let ds_orphan = make_dataset("ds-orphan", 'e');
        register_uploaded(&repo, &ds_orphan).await;
        repo.db()
            .query(
                "CREATE $pin SET dataset_id=$ds,job_id='missing-job' RETURN NONE;
                 UPDATE $upload SET state='pinned',expires_at=time::now()-1s RETURN NONE;
                 UPDATE $dataset SET expires_at=time::now()-1s RETURN NONE;",
            )
            .bind((
                "pin",
                jobs::rid(
                    "setup_dataset_pin",
                    &digest(&[&ds_orphan.id, "missing-job"]),
                ),
            ))
            .bind(("upload", jobs::rid("setup_upload", &ds_orphan.id)))
            .bind(("dataset", jobs::rid("setup_dataset", &ds_orphan.id)))
            .bind(("ds", ds_orphan.id.clone()))
            .await
            .expect("seed orphan pin")
            .check()
            .expect("orphan seed check");

        // 3. Shared dataset pinned by both a cancelled job and an active queued job.
        let ds_shared = make_dataset("ds-shared", 'f');
        register_uploaded(&repo, &ds_shared).await;
        repo.db()
            .query(
                "CREATE $done_job SET kind='maintenance',operation='actor_seed',root=$done_job,state='cancelled',
                   created_at=time::now(),updated_at=time::now(),finished_at=time::now() RETURN NONE;
                 CREATE $active_job SET kind='maintenance',operation='actor_seed',root=$active_job,state='queued',
                   created_at=time::now(),updated_at=time::now() RETURN NONE;
                 CREATE $done_pin SET dataset_id=$ds,job_id='shared-cancelled' RETURN NONE;
                 CREATE $active_pin SET dataset_id=$ds,job_id='shared-queued' RETURN NONE;
                 UPDATE $upload SET state='pinned',expires_at=time::now()-1s RETURN NONE;
                 UPDATE $dataset SET expires_at=time::now()-1s RETURN NONE;",
            )
            .bind(("done_job", jobs::rid("job", "shared-cancelled")))
            .bind(("active_job", jobs::rid("job", "shared-queued")))
            .bind((
                "done_pin",
                jobs::rid("setup_dataset_pin", &digest(&[&ds_shared.id, "shared-cancelled"])),
            ))
            .bind((
                "active_pin",
                jobs::rid("setup_dataset_pin", &digest(&[&ds_shared.id, "shared-queued"])),
            ))
            .bind(("upload", jobs::rid("setup_upload", &ds_shared.id)))
            .bind(("dataset", jobs::rid("setup_dataset", &ds_shared.id)))
            .bind(("ds", ds_shared.id.clone()))
            .await
            .expect("seed shared pins")
            .check()
            .expect("shared seed check");

        let reclaimed = claim_expired_uploads(&repo)
            .await
            .expect("prune legacy and reclaim");
        let reclaimed_ids: BTreeSet<String> =
            reclaimed.into_iter().map(|item| item.dataset_id).collect();
        assert_eq!(
            reclaimed_ids,
            BTreeSet::from([ds_legacy.id.clone(), ds_orphan.id.clone()])
        );

        let mut completed_res = repo
            .db()
            .query("RETURN record::exists($record)")
            .bind(("record", completed_input_key(SEED_POOL, &ds_legacy.sha256)))
            .await
            .expect("check legacy completed input")
            .check()
            .expect("legacy completed input check");
        assert_eq!(completed_res.take::<Option<bool>>(0).unwrap(), Some(true));
        assert!(pin_jobs_for(&repo, &ds_legacy.id).await.is_empty());
        assert!(pin_jobs_for(&repo, &ds_orphan.id).await.is_empty());
        assert_eq!(pin_jobs_for(&repo, &ds_shared.id).await, ["shared-queued"]);
        assert_eq!(
            upload_state(&repo, &ds_shared.id).await.as_deref(),
            Some("pinned")
        );

        // 4. Cancelling a paused checkpointed actor seed releases its pin immediately.
        let ds_cancel = make_dataset("ds-cancel", '1');
        register_uploaded(&repo, &ds_cancel).await;
        let cancel_receipt = admit_seed(&repo, &context, "req-cancel", &ds_cancel, true).await;
        let lease = claim_seed_lease(&repo, "cancel").await;
        let owner = format!(
            "{}{}:1",
            super::super::actor_catalog::job_owner_prefix(&cancel_receipt.job_id),
            lease.task.lease_epoch
        );
        repo.db()
            .query(
                "UPSERT brain_actor_seed:catalog SET status='failed',fingerprint=$fp,owner=$owner,
                   processed=1,total=2,aliases=0,lease_until='',updated_at=$now RETURN NONE;",
            )
            .bind(("fp", ds_cancel.sha256.clone()))
            .bind(("owner", owner))
            .bind(("now", Utc::now().to_rfc3339()))
            .await
            .expect("seed checkpoint")
            .check()
            .expect("checkpoint check");
        let authority = test_authority();
        let stop_origin = JobOrigin::new(
            &context,
            OriginSource::Native,
            "stop-for-cancel".into(),
            "2026-01-01T00:00:00Z".into(),
            1,
            Vec::new(),
        );
        let stop_admission =
            InteractiveAdmission::native(authority.clone(), context.clone(), stop_origin)
                .expect("stop admission");
        let paused =
            job_actions::perform(&repo, &stop_admission, Action::Stop, &cancel_receipt.job_id)
                .await
                .expect("pause seed");
        assert_eq!(paused.state, "paused");
        assert_eq!(
            pin_jobs_for(&repo, &ds_cancel.id).await,
            [cancel_receipt.job_id.clone()]
        );

        let cancel_origin = JobOrigin::new(
            &context,
            OriginSource::Native,
            "cancel-paused-seed".into(),
            "2026-01-01T00:00:00Z".into(),
            1,
            Vec::new(),
        );
        let cancel_admission = InteractiveAdmission::native(authority, context, cancel_origin)
            .expect("cancel admission");
        let cancelled = job_actions::perform(
            &repo,
            &cancel_admission,
            Action::Cancel,
            &cancel_receipt.job_id,
        )
        .await
        .expect("cancel paused seed");
        assert_eq!(cancelled.state, "cancelled");
        assert!(pin_jobs_for(&repo, &ds_cancel.id).await.is_empty());
        assert_eq!(
            upload_state(&repo, &ds_cancel.id).await.as_deref(),
            Some("validated")
        );
    }

    #[tokio::test]
    async fn release_dataset_pin_in_respects_all_active_retryable_and_terminal_states() {
        let (_dir, repo, _context) = setup_repo("state_matrix").await;
        let active_or_retryable = [
            "queued",
            "running",
            "waiting",
            "reconciling",
            "paused",
            "failed",
        ];
        let terminal_non_retryable = ["completed", "cancelled", "superseded", "stopped", "skipped"];

        for (index, state) in active_or_retryable.iter().enumerate() {
            let ds = make_dataset(&format!("ds-keep-{index}"), '2');
            let job_id = format!("job-keep-{index}");
            register_uploaded(&repo, &ds).await;
            repo.db()
                .query(
                    "CREATE $job SET kind='maintenance',operation='actor_seed',root=$job,state=$state,
                       created_at=time::now(),updated_at=time::now() RETURN NONE;
                     CREATE $pin SET dataset_id=$ds,job_id=$job_id RETURN NONE;
                     UPDATE $upload SET state='pinned' RETURN NONE;",
                )
                .bind(("job", jobs::rid("job", &job_id)))
                .bind(("state", (*state).to_owned()))
                .bind(("pin", jobs::rid("setup_dataset_pin", &digest(&[&ds.id, &job_id]))))
                .bind(("upload", jobs::rid("setup_upload", &ds.id)))
                .bind(("ds", ds.id.clone()))
                .bind(("job_id", job_id.clone()))
                .await
                .expect("seed active job")
                .check()
                .expect("seed check");

            run_tx(repo.db(), RetryPolicy::default(), |tx| {
                let job_id = job_id.clone();
                async move { release_dataset_pin_in(&tx, &job_id).await }
            })
            .await
            .expect("release check");

            assert_eq!(
                pin_jobs_for(&repo, &ds.id).await,
                [job_id],
                "state {state} must retain pin"
            );
            assert_eq!(
                upload_state(&repo, &ds.id).await.as_deref(),
                Some("pinned"),
                "state {state} must keep upload pinned"
            );
        }

        for (index, state) in terminal_non_retryable.iter().enumerate() {
            let ds = make_dataset(&format!("ds-drop-{index}"), '3');
            let job_id = format!("job-drop-{index}");
            register_uploaded(&repo, &ds).await;
            repo.db()
                .query(
                    "CREATE $job SET kind='maintenance',operation='actor_seed',root=$job,state=$state,
                       created_at=time::now(),updated_at=time::now(),finished_at=time::now() RETURN NONE;
                     CREATE $pin SET dataset_id=$ds,job_id=$job_id RETURN NONE;
                     UPDATE $upload SET state='pinned' RETURN NONE;",
                )
                .bind(("job", jobs::rid("job", &job_id)))
                .bind(("state", (*state).to_owned()))
                .bind(("pin", jobs::rid("setup_dataset_pin", &digest(&[&ds.id, &job_id]))))
                .bind(("upload", jobs::rid("setup_upload", &ds.id)))
                .bind(("ds", ds.id.clone()))
                .bind(("job_id", job_id.clone()))
                .await
                .expect("seed terminal job")
                .check()
                .expect("seed check");

            run_tx(repo.db(), RetryPolicy::default(), |tx| {
                let job_id = job_id.clone();
                async move { release_dataset_pin_in(&tx, &job_id).await }
            })
            .await
            .expect("release terminal");

            assert!(
                pin_jobs_for(&repo, &ds.id).await.is_empty(),
                "state {state} must release pin"
            );
            assert_eq!(
                upload_state(&repo, &ds.id).await.as_deref(),
                Some("validated"),
                "state {state} must reset upload to validated"
            );
        }
    }
}
