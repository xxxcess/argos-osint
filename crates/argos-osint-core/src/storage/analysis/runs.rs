//! Analysis receipts live on the same transactional fence as their Jobs task.

use anyhow::Result;
use fleetworks_contracts::analysis::{AnalysisRun, AnalysisScope, Lens, RunStatus, StageStatus};
use surrealdb::types::{RecordId, SurrealValue};

use super::super::job_dispatch::{self, DeliveryLease};
use super::super::jobs::{self, rid, run as query, take};
use super::super::repo::Repository;
use super::super::tx::{run_tx, RetryPolicy, Tx, TxError};
use super::{hash, scoped_dataset_in, SOURCE_CHANGED};

const ALGORITHM_VERSION: &str = "deterministic-v1";
const MAX_ACTIVE_RUNS: i64 = 8;
const MAX_ARTIFACT_BYTES: usize = 2 * 1024 * 1024;

fn scope_key(scope: &AnalysisScope) -> Result<String, TxError> {
    let encoded = serde_json::to_string(scope).map_err(|_| invalid("analysis_scope_invalid"))?;
    Ok(hash(&[ALGORITHM_VERSION, &encoded]))
}

fn invalid(reason: &str) -> TxError {
    TxError::Abort(reason.to_owned())
}

fn encode(run: &AnalysisRun) -> Result<String, TxError> {
    let encoded = serde_json::to_string(run).map_err(|_| invalid("analysis_artifact_invalid"))?;
    if encoded.len() > MAX_ARTIFACT_BYTES {
        return Err(invalid("analysis_artifact_limit"));
    }
    Ok(encoded)
}

fn covered_stages(run: &AnalysisRun) -> i64 {
    run.receipts
        .iter()
        .take_while(|receipt| {
            matches!(receipt.status, StageStatus::Complete | StageStatus::Skipped)
        })
        .count() as i64
}

/// Create the initial checkpoint in the transaction admitting its Jobs task.
pub async fn insert_run_in(tx: &Tx, owner: &str, run: &AnalysisRun) -> Result<(), TxError> {
    jobs::bump(tx, "job_guard", &format!("analysis-admission-{owner}")).await?;
    if scoped_dataset_in(tx, owner, &run.scope).await?.is_none() {
        return Err(invalid(SOURCE_CHANGED));
    }
    let mut active = query(
        tx,
        tx.query(
            "SELECT VALUE id FROM analysis_run WHERE owner=$owner AND
             type::record('job', record::id(id)).state IN ['queued','running','reconciling']
             LIMIT $limit",
        )
        .bind(("owner", owner.to_owned()))
        .bind(("limit", MAX_ACTIVE_RUNS)),
    )
    .await?;
    if take::<Vec<RecordId>>(&mut active, 0)?.len() >= MAX_ACTIVE_RUNS as usize {
        return Err(invalid("analysis_admission_busy"));
    }
    query(
        tx,
        tx.query(
            "CREATE $row SET owner=$owner, scope_hash=$scope, lens=$lens, covered=$covered,
             saved_at=time::now(), payload=$payload RETURN NONE",
        )
        .bind(("row", rid("analysis_run", &run.job_id)))
        .bind(("owner", owner.to_owned()))
        .bind(("scope", scope_key(&run.scope)?))
        .bind(("lens", run.lens.id()))
        .bind(("covered", covered_stages(run)))
        .bind(("payload", encode(run)?)),
    )
    .await?;
    Ok(())
}

#[derive(SurrealValue)]
struct VisibleRun {
    payload: String,
    state: String,
}

impl VisibleRun {
    fn decode(self) -> Result<AnalysisRun> {
        let mut run: AnalysisRun = serde_json::from_str(&self.payload)?;
        run.status = match self.state.as_str() {
            "running" | "reconciling" => RunStatus::Running,
            "completed" => RunStatus::Completed,
            "failed" => RunStatus::Failed,
            "cancelled" => RunStatus::Cancelled,
            _ => RunStatus::Queued,
        };
        let next = run
            .receipts
            .iter_mut()
            .find(|stage| matches!(stage.status, StageStatus::Pending | StageStatus::Running));
        if let Some(stage) = next {
            match run.status {
                RunStatus::Cancelled => {
                    stage.status = StageStatus::Cancelled;
                    stage.detail = Some("Job cancelled.".to_owned());
                }
                RunStatus::Failed => {
                    stage.status = StageStatus::Failed;
                    stage.detail = Some("The job ended before this stage could finish.".to_owned());
                }
                RunStatus::Queued if stage.status == StageStatus::Running => {
                    stage.status = StageStatus::Pending;
                    stage.detail = Some("Waiting for the worker to resume.".to_owned());
                }
                _ => {}
            }
        }
        Ok(run)
    }
}

/// Project current Jobs lifecycle state onto this registered owner's receipt.
pub async fn read_run(repo: &Repository, owner: &str, job_id: &str) -> Result<Option<AnalysisRun>> {
    let mut output = repo
        .db()
        .query(
            "SELECT payload, $job.state AS state FROM ONLY $row
             WHERE owner=$owner AND record::exists($job) AND !record::exists($retired)",
        )
        .bind(("row", rid("analysis_run", job_id)))
        .bind(("job", rid("job", job_id)))
        .bind(("retired", rid("job_retirement", job_id)))
        .bind(("owner", owner.to_owned()))
        .await?
        .check()?;
    let row: Option<VisibleRun> = output.take(0)?;
    row.map(VisibleRun::decode).transpose()
}

async fn find_run(
    repo: &Repository,
    owner: &str,
    scope: &AnalysisScope,
    lens: Lens,
    reusable: bool,
) -> Result<Option<AnalysisRun>> {
    scope.validate()?;
    let ordering = if reusable {
        "covered DESC, saved_at DESC, id ASC"
    } else {
        "saved_at DESC, id ASC"
    };
    let mut output = repo
        .db()
        .query(format!(
            "SELECT id, covered, saved_at, payload, type::record('job',record::id(id)).state AS state
             FROM analysis_run WHERE owner=$owner AND scope_hash=$scope AND lens=$lens
             AND record::exists(type::record('job',record::id(id)))
             AND !record::exists(type::record('job_retirement',record::id(id)))
             ORDER BY {ordering} LIMIT 1"
        ))
        .bind(("owner", owner.to_owned()))
        .bind(("scope", scope_key(scope)?))
        .bind(("lens", lens.id()))
        .await?
        .check()?;
    let rows: Vec<VisibleRun> = output.take(0)?;
    rows.into_iter().next().map(VisibleRun::decode).transpose()
}

/// Restore the most recently updated job for this exact lens and scope.
pub async fn latest_run(
    repo: &Repository,
    owner: &str,
    scope: &AnalysisScope,
    lens: Lens,
) -> Result<Option<AnalysisRun>> {
    find_run(repo, owner, scope, lens, false).await
}

/// Find the longest reusable stage prefix, including interrupted checkpoints.
pub async fn reusable_run(
    repo: &Repository,
    owner: &str,
    scope: &AnalysisScope,
    lens: Lens,
) -> Result<Option<AnalysisRun>> {
    find_run(repo, owner, scope, lens, true).await
}

/// Load the stored plan for a trusted worker operating a durable delivery.
/// Public reads use owner-bound read_run and are projected from Jobs.
pub async fn run_for_worker(
    repo: &Repository,
    job_id: &str,
) -> Result<Option<(String, AnalysisRun)>> {
    #[derive(SurrealValue)]
    struct StoredRun {
        owner: String,
        payload: String,
    }

    let mut output = repo
        .db()
        .query("SELECT owner, payload FROM ONLY $row WHERE record::exists($job)")
        .bind(("row", rid("analysis_run", job_id)))
        .bind(("job", rid("job", job_id)))
        .await?
        .check()?;
    let row: Option<StoredRun> = output.take(0)?;
    row.map(|row| Ok((row.owner, serde_json::from_str(&row.payload)?)))
        .transpose()
}

fn phase(run: &AnalysisRun) -> &'static str {
    run.receipts
        .iter()
        .find(|receipt| matches!(receipt.status, StageStatus::Running | StageStatus::Failed))
        .or_else(|| {
            run.receipts.iter().rev().find(|receipt| {
                matches!(receipt.status, StageStatus::Complete | StageStatus::Skipped)
            })
        })
        .map(|receipt| receipt.stage.label())
        .unwrap_or("Analysis")
}

/// Commit the checkpoint under the exact lease, operation and Jobs guard.
/// Final output visibility and the finished task commit together.
pub async fn save_run_for_worker(
    repo: &Repository,
    lease: &DeliveryLease,
    run: &AnalysisRun,
    complete: bool,
) -> Result<bool, TxError> {
    if run.job_id != lease.task.job_id || lease.task.operation != super::POOL {
        return Err(invalid("analysis_lease_mismatch"));
    }
    let payload = encode(run)?;
    let scope = scope_key(&run.scope)?;
    run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let payload = payload.clone();
        let scope = scope.clone();
        async move {
            let now = jobs::ts(chrono::Utc::now());
            jobs::bump(&tx, "job_guard", &lease.task.root_id).await?;
            if !job_dispatch::holds_delivery(&tx, lease, &now).await? {
                return Ok(false);
            }
            let row = rid("analysis_run", &run.job_id);
            if complete {
                let mut owner = query(
                    &tx,
                    tx.query("SELECT VALUE owner FROM ONLY $row")
                        .bind(("row", row.clone())),
                )
                .await?;
                let owner = take::<Option<String>>(&mut owner, 0)?
                    .ok_or_else(|| invalid("analysis_plan_missing"))?;
                if scoped_dataset_in(&tx, &owner, &run.scope).await?.is_none() {
                    return Err(invalid(SOURCE_CHANGED));
                }
            }
            let mut changed = query(
                &tx,
                tx.query(
                    "UPDATE $row SET payload=$payload, covered=$covered, saved_at=<datetime>$now
                     WHERE scope_hash=$scope AND lens=$lens RETURN VALUE id",
                )
                .bind(("row", row))
                .bind(("payload", payload))
                .bind(("covered", covered_stages(run)))
                .bind(("scope", scope))
                .bind(("lens", run.lens.id()))
                .bind(("now", now.clone())),
            )
            .await?;
            if take::<Vec<RecordId>>(&mut changed, 0)?.len() != 1 {
                return Err(invalid("analysis_plan_mismatch"));
            }
            query(
                &tx,
                tx.query(
                    "UPDATE $job SET progress_done=$done, progress_total=$total,
                     phase=$phase, updated_at=<datetime>$now RETURN NONE",
                )
                .bind(("job", rid("job", &run.job_id)))
                .bind(("done", covered_stages(run)))
                .bind(("total", run.receipts.len() as i64))
                .bind(("phase", phase(run)))
                .bind(("now", now.clone())),
            )
            .await?;
            if complete {
                job_dispatch::complete_delivery_in(
                    &tx,
                    &lease.task,
                    &format!("analysis:{}", run.job_id),
                    &now,
                )
                .await?;
            }
            Ok(true)
        }
    })
    .await
    .map(|committed| committed.value)
}
