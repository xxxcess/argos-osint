//! Abrupt recovery across the production Dataset Studio commit and Jobs queue.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use anyhow::{ensure, Context, Result};
use chrono::Utc;
use fleetworks_contracts::analysis::{AnalysisScope, CsvDelimiter, RunStatus};
use fleetworks_jobs::queue::{Delivery, Queue, QueueCommand, QueueRequest, QueueResponse};
use sha2::{Digest, Sha256};
use tokio::{process::Command, time};

use super::{repo, request};
use crate::osint::manual::DurableToolOutcome;
use crate::storage::job_dispatch::{DeliveryClaim, DeliveryLease, Envelope};
use crate::storage::repo::Repository;
use crate::storage::tx::{run_tx, RetryPolicy};
use crate::storage::{analysis, bootstrap, job_dispatch, jobs, jobs_view};
use crate::store;

const FIXTURE: &str = "fleetworks-profile-recovery-";
const PHASE: &str = "FLEETWORKS_TEST_PROFILE_LOSS_PHASE";
const TEST: &str = "storage::analysis::tests::jobs_recovery::profile_delivery_process_loss";
const LOST: i32 = 86;
const TRIALS: usize = 25;
const LEASE_SECS: i64 = 5;
const VISIBILITY_MS: i64 = LEASE_SECS * 1_000;
const POLL: Duration = Duration::from_millis(100);
const OWNER: &str = "profile-recovery-owner";
const JOB: &str = "profile-recovery-job";
const TASK: &str = "profile-recovery-task";
const RESULT: &str = "dataset-profile:profile-recovery-job";
const QUEUE: &str = "fleetworks.native";
const BEFORE_CLAIM: &str = "before-claim";
const AFTER_CLAIM: &str = "after-claim";
const BEFORE_COMMIT: &str = "before-domain-commit";
const AFTER_COMMIT: &str = "after-domain-commit";
const BEFORE_ACK: &str = "before-ack";
const AFTER_ACK: &str = "after-ack";
const BOUNDARIES: [&str; 6] = [
    BEFORE_CLAIM,
    AFTER_CLAIM,
    BEFORE_COMMIT,
    AFTER_COMMIT,
    BEFORE_ACK,
    AFTER_ACK,
];

async fn prepare(repo: &Repository, root: &Path) -> Result<(AnalysisScope, String)> {
    bootstrap::ensure_network_identity(repo.db()).await?;
    job_dispatch::ensure_queue_transport(repo.db(), analysis::POOL).await?;
    job_dispatch::enable_pool(repo.db(), analysis::POOL).await?;
    let csv = b"item,amount\nbox,7\nbag,11\n";
    let path = root.join("input.csv");
    tokio::fs::write(&path, csv).await?;
    let record = analysis::import_csv(
        repo,
        OWNER,
        &request(csv, CsvDelimiter::Comma),
        &path,
        Arc::new(AtomicBool::new(false)),
        None,
    )
    .await?;
    let scope = AnalysisScope::new(record.key, record.revision);
    let key = profile_key(&scope)?;
    tokio::fs::write(root.join("scope.json"), serde_json::to_vec(&scope)?).await?;
    let now = Utc::now();
    let job = jobs::NewJob {
        id: JOB,
        kind: "analysis",
        operation: analysis::PROFILE_OPERATION,
        parent: None,
        created_at: now,
    };
    let task = jobs::NewTask {
        id: TASK,
        job: JOB,
        pool: analysis::POOL,
        operation: analysis::PROFILE_OPERATION,
        priority: 50,
        deps: Vec::new(),
        input_hash: &key,
        created_at: now,
    };
    run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let (scope, key, job, task) = (&scope, &key, &job, &task);
        async move {
            let prepared = analysis::prepare_profile_in(&tx, OWNER, key, scope).await?;
            let analysis::ProfileAdmission::New(dataset) = prepared else {
                panic!("a disposable store has no existing profile");
            };
            assert!(job_dispatch::submit_in(&tx, job, task).await?);
            analysis::insert_profile_in(&tx, OWNER, key, scope.clone(), &dataset, JOB).await
        }
    })
    .await?;
    Ok((scope, key))
}

fn profile_key(scope: &AnalysisScope) -> Result<String> {
    analysis::profile_key("profile-recovery", "test-deployment", OWNER, scope)
}

async fn queue_command(queue: &Queue, command: QueueCommand) -> Result<QueueResponse> {
    queue
        .execute_live(QueueRequest::new(store::new_id(), 0, command))
        .await
}

async fn relay(repo: &Repository, queue: &Queue) -> Result<bool> {
    let Some(claim) =
        job_dispatch::claim_ready(repo.db(), analysis::POOL, "profile-relay", Utc::now()).await?
    else {
        return Ok(false);
    };
    let envelope = &claim.envelope;
    let identity = serde_json::to_vec(&(
        &envelope.workspace_generation,
        &envelope.task_id,
        envelope.revision,
    ))?;
    let id = format!("{:x}", Sha256::digest(identity));
    assert_eq!(
        queue_command(
            queue,
            QueueCommand::Publish {
                queue: QUEUE.into(),
                id,
                payload: serde_json::to_vec(envelope)?,
            }
        )
        .await?,
        QueueResponse::Published(true)
    );
    assert!(job_dispatch::mark_published(repo.db(), &claim, Utc::now()).await?);
    Ok(true)
}

async fn receive(queue: &Queue, owner: &str) -> Result<Option<Delivery>> {
    let response = queue_command(
        queue,
        QueueCommand::Claim {
            queue: QUEUE.into(),
            owner: owner.into(),
            visibility_ms: VISIBILITY_MS,
        },
    )
    .await?;
    let QueueResponse::Delivery(delivery) = response else {
        anyhow::bail!("expected a delivery response, received {response:?}");
    };
    Ok(delivery)
}

async fn claim(repo: &Repository, delivery: &Delivery, owner: &str) -> Result<DeliveryClaim> {
    let envelope = Envelope::decode(&delivery.payload)?;
    assert_eq!(
        (envelope.job_id.as_str(), envelope.task_id.as_str()),
        (JOB, TASK)
    );
    Ok(job_dispatch::claim_delivery(
        repo.db(),
        &envelope,
        owner,
        LEASE_SECS,
        Utc::now(),
        &store::new_id(),
    )
    .await?)
}

async fn commit(repo: &Repository, lease: &DeliveryLease) -> Result<()> {
    let result = analysis::execute_profile(repo, lease, &AtomicBool::new(false)).await?;
    assert!(matches!(result, DurableToolOutcome::Complete { result_ref } if result_ref == RESULT));
    Ok(())
}

async fn ack(queue: &Queue, delivery: Delivery) -> Result<()> {
    assert_eq!(
        queue_command(
            queue,
            QueueCommand::Ack {
                token: delivery.token
            }
        )
        .await?,
        QueueResponse::Changed(true)
    );
    Ok(())
}

async fn reconcile(repo: &Repository, scope: &AnalysisScope, key: &str) -> Result<()> {
    let profile = analysis::read_profile(repo, OWNER, key, scope)
        .await?
        .context("persisted profile")?;
    assert_eq!(profile.status, RunStatus::Completed);
    assert_eq!(profile.job_id, JOB);
    assert_eq!(profile.rows_profiled, 2);
    assert_eq!(profile.total_rows, Some(2));
    let job = jobs_view::get_job(repo.db(), JOB)
        .await?
        .context("terminal job")?;
    assert_eq!(
        (job.state.as_str(), job.result_ref.as_str()),
        ("completed", RESULT)
    );
    let mut rows = repo.db().query("SELECT VALUE record::id(id) FROM analysis_profile; SELECT VALUE record::id(id) FROM job;").await?.check()?;
    assert_eq!(rows.take::<Vec<String>>(0)?, [JOB]);
    assert_eq!(rows.take::<Vec<String>>(1)?, [JOB]);
    Ok(())
}

async fn crash(repo: &Repository, queue: &Queue, root: &Path, boundary: &str) -> Result<()> {
    let (scope, key) = prepare(repo, root).await?;
    assert!(relay(repo, queue).await?);
    let owner = "first-worker";
    let delivery = receive(queue, owner).await?.context("first delivery")?;
    if boundary == BEFORE_CLAIM {
        std::process::exit(LOST);
    }
    let DeliveryClaim::Claimed(lease) = claim(repo, &delivery, owner).await? else {
        anyhow::bail!("expected the first execution lease");
    };
    if boundary == AFTER_CLAIM {
        std::process::exit(LOST);
    }
    if boundary == BEFORE_COMMIT {
        assert_eq!(
            queue_command(
                queue,
                QueueCommand::Renew {
                    token: delivery.token.clone(),
                    visibility_ms: VISIBILITY_MS,
                }
            )
            .await?,
            QueueResponse::Changed(true)
        );
        assert!(job_dispatch::renew_delivery(repo.db(), &lease, LEASE_SECS, Utc::now()).await?);
        analysis::crash_before_profile_commit(async { commit(repo, &lease).await }).await?;
        anyhow::bail!("domain transaction returned without reaching the crash point");
    }
    commit(repo, &lease).await?;
    if boundary == AFTER_COMMIT {
        std::process::exit(LOST);
    }
    reconcile(repo, &scope, &key).await?;
    if boundary == BEFORE_ACK {
        std::process::exit(LOST);
    }
    tokio::fs::write(
        root.join("ack-boundary-ms"),
        delivery.visible_until.to_string(),
    )
    .await?;
    ack(queue, delivery).await?;
    std::process::exit(LOST);
}

async fn recover(repo: &Repository, queue: &Queue, root: &Path, boundary: &str) -> Result<()> {
    let scope: AnalysisScope =
        serde_json::from_slice(&tokio::fs::read(root.join("scope.json")).await?)?;
    let key = profile_key(&scope)?;
    let old_delivery_pending = matches!(boundary, AFTER_COMMIT | BEFORE_ACK);
    let needs_commit = matches!(boundary, BEFORE_CLAIM | AFTER_CLAIM | BEFORE_COMMIT);
    if needs_commit {
        let profile = analysis::read_profile(repo, OWNER, &key, &scope)
            .await?
            .context("profile after abrupt exit")?;
        assert_eq!(
            profile.rows_profiled, 0,
            "an incomplete transaction published rows"
        );
        assert_ne!(profile.status, RunStatus::Completed);
    } else {
        reconcile(repo, &scope, &key).await?;
    }
    if needs_commit || old_delivery_pending {
        let owner = "recovery-worker";
        let mut stale = 0;
        let mut recovered = 0;
        loop {
            recovered +=
                job_dispatch::recover_expired(repo.db(), analysis::POOL, Utc::now()).await?;
            relay(repo, queue).await?;
            if let Some(delivery) = receive(queue, owner).await? {
                match claim(repo, &delivery, owner).await? {
                    DeliveryClaim::Claimed(lease) => {
                        assert!(needs_commit, "a terminal profile was claimed again");
                        let expected_attempts = if boundary == BEFORE_CLAIM { 1 } else { 2 };
                        assert_eq!(lease.task.attempts, expected_attempts);
                        commit(repo, &lease).await?;
                        ack(queue, delivery).await?;
                        break;
                    }
                    DeliveryClaim::Stale => {
                        ack(queue, delivery).await?;
                        stale += 1;
                        if old_delivery_pending {
                            break;
                        }
                    }
                    DeliveryClaim::Deferred => anyhow::bail!("fixture has no deferred work"),
                }
            } else {
                time::sleep(POLL).await;
            }
        }
        assert_eq!(
            recovered,
            usize::from(matches!(boundary, AFTER_CLAIM | BEFORE_COMMIT))
        );
        // Queue visibility starts before the execution lease. By the time
        // recovery commits, both the old revision and any successor are due.
        while let Some(delivery) = receive(queue, owner).await? {
            assert!(matches!(
                claim(repo, &delivery, owner).await?,
                DeliveryClaim::Stale
            ));
            ack(queue, delivery).await?;
            stale += 1;
        }
        assert_eq!(stale, usize::from(boundary != BEFORE_CLAIM));
    }
    if boundary == AFTER_ACK {
        // Allow the old visibility window to close so a lost Ack cannot look
        // like an empty queue while the delivery is still hidden.
        let deadline: i64 = tokio::fs::read_to_string(root.join("ack-boundary-ms"))
            .await?
            .parse()?;
        while Utc::now().timestamp_millis() <= deadline {
            time::sleep(POLL).await;
        }
    }
    reconcile(repo, &scope, &key).await?;
    assert!(!relay(repo, queue).await?);
    assert!(receive(queue, "final-probe").await?.is_none());
    println!("JOB-3 profile recovery verified boundary={boundary}");
    Ok(())
}

#[tokio::test]
#[ignore = "opt-in process loss and two-store reopen across 150 independent stores"]
async fn profile_delivery_process_loss() -> Result<()> {
    if let Ok(phase) = std::env::var(PHASE) {
        let root = std::env::current_dir()?;
        ensure!(
            root.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(FIXTURE)),
            "recovery child requires a disposable trial directory"
        );
        let (reopen, boundary) = phase
            .strip_prefix("reopen-")
            .map_or((false, phase.as_str()), |stage| (true, stage));
        ensure!(BOUNDARIES.contains(&boundary), "unexpected phase {phase}");
        let queue_path = root.join("queue");
        ensure!(
            root.join("db").exists() == reopen && queue_path.exists() == reopen,
            "unexpected store state for {phase}"
        );
        let repo = repo(&root).await;
        let queue = Queue::open(queue_path).await?;
        return if reopen {
            recover(&repo, &queue, &root, boundary).await
        } else {
            crash(&repo, &queue, &root, boundary).await
        };
    }

    let executable = std::env::current_exe()?;
    let limit = Duration::from_secs(u64::try_from(LEASE_SECS)? * 2);
    for boundary in BOUNDARIES {
        let mut peak = Duration::ZERO;
        for trial in 0..TRIALS {
            let fixture =
                tokio::task::spawn_blocking(|| tempfile::Builder::new().prefix(FIXTURE).tempdir())
                    .await??;
            let reopen = format!("reopen-{boundary}");
            let mut loss_seen = None;
            for (phase, exit, timeout) in [
                (boundary, LOST, Duration::from_secs(60)),
                (reopen.as_str(), 0, limit),
            ] {
                let result = time::timeout(
                    timeout,
                    Command::new(&executable)
                        .current_dir(fixture.path())
                        .env(PHASE, phase)
                        .args(["--ignored", "--exact", TEST, "--nocapture"])
                        .kill_on_drop(true)
                        .output(),
                )
                .await
                .with_context(|| format!("{phase} trial {trial} exceeded {timeout:?}"))??;
                let finished = Instant::now();
                let stdout = String::from_utf8_lossy(&result.stdout);
                assert_eq!(
                    result.status.code(),
                    Some(exit),
                    "{phase} trial {trial}: {stdout}\n{}",
                    String::from_utf8_lossy(&result.stderr)
                );
                if exit == LOST {
                    loss_seen = Some(finished);
                } else {
                    assert!(
                        stdout.contains(&format!(
                            "JOB-3 profile recovery verified boundary={boundary}"
                        )),
                        "recovery child skipped assertions: {stdout}"
                    );
                    peak = peak.max(finished.duration_since(loss_seen.context("observed exit")?));
                }
            }
            tokio::task::spawn_blocking(move || fixture.close()).await??;
        }
        assert!(
            peak <= limit,
            "{boundary} exceeded the two-lease recovery limit"
        );
        println!(
            "JOB-3 profile boundary={boundary} trials={TRIALS} max_recovery_ms={} limit_ms={}",
            peak.as_millis(),
            limit.as_millis()
        );
    }
    Ok(())
}

#[tokio::test]
async fn profile_checkpoint_rejects_expired_and_cancelled_deliveries() -> Result<()> {
    for cancelled in [false, true] {
        let root = tempfile::tempdir()?;
        let repo = repo(root.path()).await;
        let queue = Queue::open(root.path().join("queue")).await?;
        let (scope, key) = prepare(&repo, root.path()).await?;
        assert!(relay(&repo, &queue).await?);
        let owner = "fenced-worker";
        let delivery = receive(&queue, owner).await?.context("fenced delivery")?;
        let DeliveryClaim::Claimed(lease) = claim(&repo, &delivery, owner).await? else {
            anyhow::bail!("fixture never held an execution lease");
        };
        if cancelled {
            assert!(job_dispatch::renew_delivery(repo.db(), &lease, LEASE_SECS, Utc::now()).await?);
            assert!(
                jobs::stop_job(repo.db(), JOB, Utc::now(), 8, None)
                    .await?
                    .done
            );
        } else {
            time::sleep(Duration::from_millis(u64::try_from(VISIBILITY_MS)?)).await;
        }
        let profile = analysis::read_profile(&repo, OWNER, &key, &scope)
            .await?
            .context("initial profile")?;
        assert_eq!(profile.rows_profiled, 0);
        assert!(matches!(
            analysis::execute_profile(&repo, &lease, &AtomicBool::new(false)).await?,
            DurableToolOutcome::Stale
        ));
        let saved = analysis::read_profile(&repo, OWNER, &key, &scope)
            .await?
            .context("fenced profile")?;
        assert_eq!(saved, profile);
        if cancelled {
            assert_eq!(saved.status, RunStatus::Cancelled);
        } else {
            assert_eq!(
                queue_command(
                    &queue,
                    QueueCommand::Ack {
                        token: delivery.token
                    }
                )
                .await?,
                QueueResponse::Changed(false)
            );
        }
    }
    Ok(())
}
