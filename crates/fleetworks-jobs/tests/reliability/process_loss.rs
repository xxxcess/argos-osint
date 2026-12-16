//! Reopen SQLite after a worker exits without unwinding or closing the WAL.
//! This exercises Jobs publication, not a transaction in another datastore.

use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{ensure, Context, Result};
use fleetworks_jobs::{Command, Lease, OutboxEntry, Response, Store};
use serde_json::json;
use tokio::time;

use super::{claim_for_owner, exec, owned_submit};

const LEASE_MS: i64 = 500;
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

async fn recover(path: &Path, boundary: &str, phase: &mut &'static str) -> Result<()> {
    *phase = "open";
    let store = Store::open(path).await?;
    if boundary == "after_claim" || boundary == "cancelled" {
        *phase = "read original lease";
        // Use the persisted worker token, including its exact epoch.
        let (old, claim_started): (Lease, i64) =
            serde_json::from_slice(&tokio::fs::read(path.with_extension("lease")).await?)?;
        if boundary == "after_claim" {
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
            *phase = "wait for lease expiry";
            while now() < expiry {
                time::sleep(Duration::from_millis((expiry - now()).max(1) as u64)).await;
            }
            *phase = "reject expired token and reap";
            // An expired token must fail even before the reaper changes state.
            finish(&store, "expired", old.clone(), false).await?;
            assert_eq!(
                exec(&store, "reap", now(), Command::Reap).await?,
                Response::Count(1)
            );
        } else {
            ensure!(
                now() < claim_started + LEASE_MS,
                "cannot distinguish cancellation from expiry"
            );
        }
        *phase = "reject stale token";
        finish(&store, "stale", old, false).await?;
    }
    if matches!(boundary, "before_claim" | "after_claim") {
        *phase = "claim replacement";
        let lease = claim(&store, "replacement").await?;
        *phase = "complete replacement";
        finish(&store, "recovered", lease, true).await?;
    }
    if !matches!(boundary, "after_ack" | "cancelled") {
        *phase = "acknowledge publication";
        acknowledge(&store).await?;
    }
    *phase = "verify durable state";
    assert!(pending(&store).await?.is_empty());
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
        for trial in 0..TRIALS {
            let dir = tokio::task::spawn_blocking(tempfile::tempdir).await??;
            let mut child = tokio::process::Command::new(&exe);
            child
                .current_dir(dir.path())
                .kill_on_drop(true)
                .env(CHILD, boundary)
                .args(["--exact", "process_loss::abrupt_worker_loss", "--nocapture"]);
            let result = time::timeout(Duration::from_secs(15), child.output()).await??;
            ensure!(
                result.status.code() == Some(LOST),
                "{boundary} trial {trial}: {:?} {}",
                result.status,
                String::from_utf8_lossy(&result.stderr)
            );
            let mut phase = "start";
            let start = Instant::now();
            time::timeout(
                Duration::from_millis(2 * LEASE_MS as u64),
                recover(&dir.path().join("jobs.sqlite3"), boundary, &mut phase),
            )
            .await
            .with_context(|| {
                format!(
                    "{boundary} trial {trial} timed out during {phase} after {:?}",
                    start.elapsed()
                )
            })??;
            let elapsed = start.elapsed();
            ensure!(
                elapsed <= Duration::from_millis(2 * LEASE_MS as u64),
                "{boundary} trial {trial} recovered too late after {phase}: {elapsed:?}"
            );
            peak = peak.max(elapsed);
            tokio::task::spawn_blocking(move || dir.close()).await??;
        }
        eprintln!(
            "JOB-3 boundary={boundary} trials={TRIALS} lease_ms={LEASE_MS} max_recovery_us={}",
            peak.as_micros()
        );
    }
    Ok(())
}
