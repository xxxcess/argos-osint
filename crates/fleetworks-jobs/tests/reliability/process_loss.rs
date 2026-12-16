//! Reopen SQLite after a worker exits without unwinding or closing the WAL.
//! This exercises Jobs publication, not a transaction in another datastore.

use std::cell::Cell;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{ensure, Context, Result};
use fleetworks_jobs::{Command, Lease, OutboxEntry, Response, Store};
use serde_json::json;
use tokio::time;

use super::{claim_for_owner, exec, owned_submit};

const LEASE_MS: i64 = 500;
const RECOVERY_BUDGET: Duration = Duration::from_millis(2 * LEASE_MS as u64);
const TRIALS: usize = 25;
const LOST: i32 = 86;
const CHILD: &str = "FLEETWORKS_JOBS_LOSS_BOUNDARY";

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

async fn claim(store: &Store, worker: &str) -> Result<Lease> {
    let task = claim_for_owner(
        store,
        worker,
        now(),
        ("a", "pool"),
        worker,
        LEASE_MS,
        Some("task".into()),
    )
    .await?
    .expect("claimable job");
    Ok(task.lease().expect("active lease"))
}

async fn finish(store: &Store, key: &str, lease: Lease, expected: bool) -> Result<()> {
    let reply = exec(
        store,
        key,
        now(),
        Command::Complete {
            lease,
            output: json!({"value":1}),
        },
    )
    .await?;
    assert_eq!(reply, Response::Changed(expected));
    Ok(())
}

async fn pending(store: &Store) -> Result<Vec<OutboxEntry>> {
    let Response::Outbox(entries) = exec(
        store,
        "",
        now(),
        Command::OutboxForOwner {
            owner: "a".into(),
            kind: Some("publish".into()),
            limit: 10,
        },
    )
    .await?
    else {
        anyhow::bail!("missing outbox response")
    };
    Ok(entries)
}

async fn acknowledge(store: &Store) -> Result<()> {
    let entries = pending(store).await?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].job_id, "job");
    let reply = exec(
        store,
        "ack",
        now(),
        Command::Acknowledge {
            seq: entries[0].seq,
        },
    )
    .await?;
    assert_eq!(reply, Response::Changed(true));
    Ok(())
}

async fn worker(path: &Path, boundary: &str) -> Result<()> {
    ensure!(
        !tokio::fs::try_exists(path).await?,
        "worker requires an unused fixture path"
    );
    let store = Store::open(path).await?;
    exec(
        &store,
        "submit",
        now(),
        owned_submit("job", "a", "request", "pool", "task"),
    )
    .await?;
    if boundary != "before_claim" {
        let claim_started = now();
        let lease = claim(&store, "original").await?;
        if matches!(boundary, "after_claim" | "cancelled") {
            tokio::fs::write(
                path.with_extension("lease"),
                serde_json::to_vec(&(lease.clone(), claim_started))?,
            )
            .await?;
        }
        match boundary {
            "after_claim" => (),
            "cancelled" => {
                let reply = exec(
                    &store,
                    "cancel",
                    now(),
                    Command::CancelForOwner {
                        owner: "a".into(),
                        job_id: "job".into(),
                    },
                )
                .await?;
                assert_eq!(reply, Response::Changed(true));
            }
            "after_outbox_commit" | "after_ack" => {
                finish(&store, "complete", lease, true).await?;
                if boundary == "after_ack" {
                    acknowledge(&store).await?;
                }
            }
            _ => anyhow::bail!("unknown boundary"),
        }
    }
    // Deliberately skip Drop, including the connection's final checkpoint.
    std::process::exit(LOST)
}

struct RecoveryProgress {
    stage: Cell<&'static str>,
    lease_until_ms: Cell<Option<i64>>,
}

async fn recover(path: &Path, boundary: &str, progress: &RecoveryProgress) -> Result<()> {
    progress.stage.set("reopen SQLite store");
    let store = Store::open(path).await?;
    if boundary == "after_claim" || boundary == "cancelled" {
        // Use the persisted worker token, including its exact epoch.
        progress.stage.set("read worker lease receipt");
        let (old, claim_started): (Lease, i64) =
            serde_json::from_slice(&tokio::fs::read(path.with_extension("lease")).await?)?;
        if boundary == "after_claim" {
            progress.stage.set("read persisted task and lease");
            let Response::Tasks(tasks) = exec(
                &store,
                "",
                now(),
                Command::Tasks {
                    job_id: "job".into(),
                },
            )
            .await?
            else {
                anyhow::bail!("missing task")
            };
            assert_eq!(tasks[0].lease().as_ref(), Some(&old));
            let expiry = tasks[0].lease_until.unwrap();
            progress.lease_until_ms.set(Some(expiry));
            progress.stage.set("wait for original lease expiry");
            while now() < expiry {
                time::sleep(Duration::from_millis((expiry - now()).max(1) as u64)).await;
            }
            // An expired token must fail even before the reaper changes state.
            progress.stage.set("reject expired lease before reaping");
            finish(&store, "expired", old.clone(), false).await?;
            progress.stage.set("reap expired lease");
            assert_eq!(
                exec(&store, "reap", now(), Command::Reap).await?,
                Response::Count(1)
            );
        } else {
            progress
                .stage
                .set("verify cancellation before lease expiry");
            ensure!(
                now() < claim_started + LEASE_MS,
                "cannot distinguish cancellation from expiry"
            );
        }
        progress.stage.set("reject stale lease");
        finish(&store, "stale", old, false).await?;
    }
    if matches!(boundary, "before_claim" | "after_claim") {
        progress.stage.set("claim replacement task");
        let lease = claim(&store, "replacement").await?;
        progress.stage.set("complete replacement task");
        finish(&store, "recovered", lease, true).await?;
    }
    if !matches!(boundary, "after_ack" | "cancelled") {
        progress.stage.set("acknowledge pending publication");
        acknowledge(&store).await?;
    }
    progress.stage.set("verify empty publication outbox");
    assert!(pending(&store).await?.is_empty());
    progress.stage.set("read terminal job state");
    let Response::Job(Some(job)) = exec(
        &store,
        "",
        now(),
        Command::GetForOwner {
            owner: "a".into(),
            job_id: "job".into(),
        },
    )
    .await?
    else {
        anyhow::bail!("job missing after restart")
    };
    assert_eq!(
        job.state,
        if boundary == "cancelled" {
            "cancelled"
        } else {
            "completed"
        }
    );
    Ok(())
}

#[tokio::test]
async fn abrupt_worker_loss() -> Result<()> {
    if let Ok(boundary) = std::env::var(CHILD) {
        return worker(Path::new("jobs.sqlite3"), &boundary).await;
    }
    let _io = super::FIXTURE_IO.write().await;
    let exe = std::env::current_exe()?;
    for boundary in [
        "before_claim",
        "after_claim",
        "after_outbox_commit",
        "after_ack",
        "cancelled",
    ] {
        let mut peak = Duration::ZERO;
        for trial in 1..=TRIALS {
            let trial_id = format!("{boundary} trial {trial}/{TRIALS}");
            let dir = tokio::task::spawn_blocking(tempfile::tempdir)
                .await
                .with_context(|| format!("{trial_id}: join fixture directory creation"))?
                .with_context(|| format!("{trial_id}: create fixture directory"))?;
            let path = dir.path().join("jobs.sqlite3");
            let progress = RecoveryProgress {
                stage: Cell::new("start recovery"),
                lease_until_ms: Cell::new(None),
            };
            let mut child = tokio::process::Command::new(&exe);
            child
                .current_dir(dir.path())
                .kill_on_drop(true)
                .env(CHILD, boundary)
                .args(["--exact", "process_loss::abrupt_worker_loss", "--nocapture"]);
            let result = time::timeout(Duration::from_secs(15), child.output())
                .await
                .with_context(|| format!("{trial_id}: crash worker did not exit within 15s"))?
                .with_context(|| format!("{trial_id}: run crash worker"))?;
            ensure!(
                result.status.code() == Some(LOST),
                "{trial_id}: expected deliberate worker exit {LOST}, got {:?} {}",
                result.status,
                String::from_utf8_lossy(&result.stderr)
            );
            let start = Instant::now();
            let observed_exit_ms = now();
            time::timeout(RECOVERY_BUDGET, recover(&path, boundary, &progress))
                .await
                .with_context(|| {
                    let wall_now_ms = now();
                    let remaining_lease_ms = progress
                        .lease_until_ms
                        .get()
                        .map(|expiry| expiry - wall_now_ms);
                    format!(
                        "{trial_id}: recovery exceeded {RECOVERY_BUDGET:?} during {}; elapsed={:?}, wall_elapsed_ms={}, remaining_lease_ms={remaining_lease_ms:?}",
                        progress.stage.get(),
                        start.elapsed(),
                        wall_now_ms - observed_exit_ms
                    )
                })?
                .with_context(|| format!("{trial_id}: recovery failed during {}", progress.stage.get()))?;
            let elapsed = start.elapsed();
            ensure!(
                elapsed <= RECOVERY_BUDGET,
                "{trial_id}: recovery took {elapsed:?} through {}, exceeding {RECOVERY_BUDGET:?}",
                progress.stage.get()
            );
            peak = peak.max(elapsed);
            tokio::task::spawn_blocking(move || dir.close())
                .await
                .with_context(|| format!("{trial_id}: join fixture directory cleanup"))?
                .with_context(|| format!("{trial_id}: remove fixture directory"))?;
        }
        eprintln!(
            "JOB-3 boundary={boundary} trials={TRIALS} lease_ms={LEASE_MS} max_recovery_us={}",
            peak.as_micros()
        );
    }
    Ok(())
}
