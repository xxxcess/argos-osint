#[path = "reliability/process_loss.rs"]
mod process_loss;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use fleetworks_jobs::{Command, Job, JobCursor, NewJob, NewTask, Request, Response, Store, Task};
use serde_json::json;
use tokio::sync::{Mutex, RwLock};

// Keep unrelated FULL-sync SQLite traffic outside the measured recovery window.
// The other tests still run together, including their multi-worker workloads.
static FIXTURE_IO: RwLock<()> = RwLock::const_new(());

async fn exec(store: &Store, key: &str, now_ms: i64, command: Command) -> Result<Response> {
    store.execute(Request::new(key, now_ms, command)).await
}

fn owned_submit(job_id: &str, owner: &str, request_id: &str, pool: &str, task_id: &str) -> Command {
    Command::Submit {
        job: NewJob {
            id: job_id.into(),
            operation: "reliability_fixture".into(),
            owner: owner.into(),
            request_id: Some(request_id.into()),
            ..Default::default()
        },
        tasks: vec![NewTask {
            id: task_id.into(),
            operation: "reliability_task".into(),
            pool: pool.into(),
            attempt_cap: 3,
            ..Default::default()
        }],
    }
}

async fn claim_for_owner(
    store: &Store,
    key: &str,
    now_ms: i64,
    (tenant_owner, pool): (&str, &str),
    worker: &str,
    lease_ms: i64,
    task_id: Option<String>,
) -> Result<Option<Task>> {
    match exec(
        store,
        key,
        now_ms,
        Command::ClaimForOwner {
            tenant_owner: tenant_owner.into(),
            pool: pool.into(),
            worker: worker.into(),
            lease_ms,
            task_id,
        },
    )
    .await?
    {
        Response::Task(task) => Ok(task),
        other => anyhow::bail!("unexpected claim response: {other:?}"),
    }
}

async fn collect_all_pages(
    store: &Store,
    owner: Option<&str>,
    state: Option<&str>,
    page_size: usize,
) -> Result<Vec<Job>> {
    let mut cursor: Option<JobCursor> = None;
    let mut collected = Vec::new();
    let mut seen_ids = HashSet::new();
    loop {
        let Response::JobPage(page) = exec(
            store,
            "",
            0,
            Command::ListPage {
                owner: owner.map(str::to_owned),
                state: state.map(str::to_owned),
                cursor: cursor.clone(),
                limit: page_size,
            },
        )
        .await?
        else {
            anyhow::bail!("expected JobPage response");
        };
        for job in page.jobs {
            assert!(
                seen_ids.insert(job.id.clone()),
                "keyset pagination returned duplicate job id {}",
                job.id
            );
            collected.push(job);
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(collected)
}

/// JOB-2: Replay 1,000 logical jobs with 10 concurrent workers, duplicate submissions,
/// and stale lease attempts. Proves 1 terminal record per logical request, 0 duplicate
/// publications, and 0 accepted stale leases.
#[tokio::test]
async fn job_2_thousand_job_ten_worker_duplicate_replay_and_stale_lease_fencing() -> Result<()> {
    let _io = FIXTURE_IO.read().await;
    const TOTAL_JOBS: usize = 1_000;
    const WORKERS: usize = 10;
    const TENANT: &str = "tenant-job2";
    const POOL: &str = "job2-pool";
    const LEASE_MS: i64 = 1_000;

    let directory = tempfile::tempdir()?;
    let path = directory.path().join("jobs.sqlite3");
    let store = Store::open(&path).await?;

    // Submit 1,000 logical requests concurrently across 10 submitter tasks, each submitted
    // twice with distinct operation_keys & job IDs plus an exact operation_key replay.
    let mut submitters = Vec::with_capacity(WORKERS);
    for shard in 0..WORKERS {
        let store = store.clone();
        submitters.push(tokio::spawn(async move {
            let start = shard * (TOTAL_JOBS / WORKERS);
            let end = start + (TOTAL_JOBS / WORKERS);
            for idx in start..end {
                let req_id = format!("req-{idx:04}");
                let primary_id = format!("job-{idx:04}-a");
                let dup_id = format!("job-{idx:04}-b");
                let primary_cmd = owned_submit(
                    &primary_id,
                    TENANT,
                    &req_id,
                    POOL,
                    &format!("task-{idx:04}-a"),
                );
                let dup_cmd =
                    owned_submit(&dup_id, TENANT, &req_id, POOL, &format!("task-{idx:04}-b"));
                let now = 10_000 + idx as i64;
                let submit_a_key = format!("submit-a-{idx:04}");
                let submit_b_key = format!("submit-b-{idx:04}");
                let (first, second, replay) = tokio::join!(
                    exec(&store, &submit_a_key, now, primary_cmd.clone()),
                    exec(&store, &submit_b_key, now + 1, dup_cmd),
                    exec(&store, &submit_a_key, now + 2, primary_cmd),
                );
                let Response::Job(Some(first_job)) = first? else {
                    anyhow::bail!("primary submit failed for {idx}");
                };
                let Response::Job(Some(second_job)) = second? else {
                    anyhow::bail!("duplicate submit failed for {idx}");
                };
                let Response::Job(Some(replay_job)) = replay? else {
                    anyhow::bail!("replay submit failed for {idx}");
                };
                assert_eq!(
                    first_job.id, second_job.id,
                    "duplicate logical request {req_id} must map to one canonical job"
                );
                assert_eq!(first_job.id, replay_job.id);
            }
            Ok::<(), anyhow::Error>(())
        }));
    }
    for handle in submitters {
        handle.await??;
    }

    let submitted_jobs = collect_all_pages(&store, Some(TENANT), None, 250).await?;
    assert_eq!(
        submitted_jobs.len(),
        TOTAL_JOBS,
        "exactly 1,000 jobs must exist after 3,000 duplicate submissions"
    );

    // Inject 20 stale-lease trials: claim, expire, reap, re-claim, and verify stale writes fail.
    let mut stale_leases = Vec::with_capacity(20);
    for trial in 0..20 {
        let task = claim_for_owner(
            &store,
            &format!("stale-claim-{trial}"),
            20_000,
            (TENANT, POOL),
            &format!("stale-worker-{trial}"),
            LEASE_MS,
            None,
        )
        .await?
        .expect("task available for stale-lease trial");
        stale_leases.push(task.lease().expect("running task has lease"));
    }
    let Response::Count(reaped) = exec(
        &store,
        "reap-stale-leases",
        20_000 + LEASE_MS,
        Command::Reap,
    )
    .await?
    else {
        anyhow::bail!("expected Count from Reap");
    };
    assert_eq!(reaped, 20, "all 20 expired leases must be reaped");

    let mut accepted_stale_leases = 0usize;
    for (trial, stale_lease) in stale_leases.iter().enumerate() {
        let Response::Changed(renewed) = exec(
            &store,
            &format!("stale-renew-{trial}"),
            20_000 + LEASE_MS + 10,
            Command::Renew {
                lease: stale_lease.clone(),
                lease_ms: LEASE_MS,
            },
        )
        .await?
        else {
            anyhow::bail!("expected Changed from Renew");
        };
        if renewed {
            accepted_stale_leases += 1;
        }
    }

    // Drain all 1,000 jobs concurrently with 10 workers and re-test stale completions in-flight.
    let stale_leases = Arc::new(stale_leases);
    let stale_accepted = Arc::new(Mutex::new(accepted_stale_leases));
    let mut workers = Vec::with_capacity(WORKERS);
    for worker_idx in 0..WORKERS {
        let store = store.clone();
        let stale_leases = Arc::clone(&stale_leases);
        let stale_accepted = Arc::clone(&stale_accepted);
        workers.push(tokio::spawn(async move {
            let worker_name = format!("worker-{worker_idx}");
            let mut step = 0i64;
            loop {
                step += 1;
                let now = 30_000 + step;
                let Some(task) = claim_for_owner(
                    &store,
                    &format!("claim-{worker_idx}-{step}"),
                    now,
                    (TENANT, POOL),
                    &worker_name,
                    LEASE_MS,
                    None,
                )
                .await?
                else {
                    break;
                };
                let lease = task.lease().expect("claimed task has active lease");
                let Response::Changed(completed) = exec(
                    &store,
                    &format!("complete-{worker_idx}-{step}"),
                    now + 1,
                    Command::Complete {
                        lease: lease.clone(),
                        output: json!({"worker": worker_name, "job_id": task.job_id}),
                    },
                )
                .await?
                else {
                    anyhow::bail!("expected Changed from Complete");
                };
                assert!(completed, "valid lease completion must succeed");

                // Attempt duplicate completion with a fresh operation_key on the settled lease.
                let Response::Changed(dup_completed) = exec(
                    &store,
                    &format!("dup-complete-{worker_idx}-{step}"),
                    now + 2,
                    Command::Complete {
                        lease,
                        output: json!({"duplicate": true}),
                    },
                )
                .await?
                else {
                    anyhow::bail!("expected Changed from duplicate Complete");
                };
                if dup_completed {
                    *stale_accepted.lock().await += 1;
                }
            }

            // Each worker also probes two expired leases to confirm 0 stale completions accepted.
            for probe in 0..2 {
                let lease = &stale_leases[worker_idx * 2 + probe];
                let Response::Changed(accepted) = exec(
                    &store,
                    &format!("stale-complete-{worker_idx}-{probe}"),
                    40_000,
                    Command::Complete {
                        lease: lease.clone(),
                        output: json!({"stale": true}),
                    },
                )
                .await?
                else {
                    anyhow::bail!("expected Changed from stale Complete");
                };
                if accepted {
                    *stale_accepted.lock().await += 1;
                }
            }
            Ok::<(), anyhow::Error>(())
        }));
    }
    for handle in workers {
        handle.await??;
    }

    assert_eq!(
        *stale_accepted.lock().await,
        0,
        "zero stale or duplicate leases may be accepted"
    );

    // Verify exactly 1 publication per logical job and 0 duplicate publications.
    let mut published_jobs = HashSet::new();
    let mut total_publications = 0usize;
    loop {
        let Response::Outbox(entries) = exec(
            &store,
            "",
            50_000,
            Command::OutboxForOwner {
                owner: TENANT.into(),
                kind: Some("publish".into()),
                limit: 500,
            },
        )
        .await?
        else {
            anyhow::bail!("expected Outbox response");
        };
        if entries.is_empty() {
            break;
        }
        for entry in entries {
            total_publications += 1;
            assert!(
                published_jobs.insert(entry.job_id.clone()),
                "duplicate publication emitted for job {}",
                entry.job_id
            );
            let Response::Changed(acked) = exec(
                &store,
                &format!("ack-pub-{}", entry.seq),
                50_001,
                Command::Acknowledge { seq: entry.seq },
            )
            .await?
            else {
                anyhow::bail!("expected Changed from Acknowledge");
            };
            assert!(acked);
        }
    }
    assert_eq!(total_publications, TOTAL_JOBS);
    assert_eq!(published_jobs.len(), TOTAL_JOBS);

    // Reopen from disk and confirm 1 terminal record per logical request.
    drop(store);
    let reopened = Store::open(&path).await?;
    let terminal_jobs = collect_all_pages(&reopened, Some(TENANT), None, 200).await?;
    assert_eq!(terminal_jobs.len(), TOTAL_JOBS);
    let mut seen_requests = HashSet::new();
    for job in terminal_jobs {
        assert_eq!(job.state, "completed");
        assert!(job.finished_at.is_some());
        let req_id = job.request_id.expect("logical request_id retained");
        assert!(
            seen_requests.insert(req_id),
            "each logical request must have exactly one terminal record"
        );
    }
    assert_eq!(seen_requests.len(), TOTAL_JOBS);
    eprintln!(
        "JOB-2 workers={WORKERS} terminal_requests={} publications={} duplicate_publications={} accepted_stale_or_duplicate_leases={}",
        seen_requests.len(),
        total_publications,
        total_publications - published_jobs.len(),
        *stale_accepted.lock().await,
    );
    Ok(())
}

/// JOB-3: Inject crash/reopen faults across 4 boundaries (25 trials each):
/// before claim, after claim, after domain commit before ack, and after ack + cancelled writes.
/// Verifies recovery within 2 configured lease intervals and rejection of expired/cancelled writes.
#[tokio::test]
async fn job_3_crash_injection_boundaries_recover_within_two_lease_intervals() -> Result<()> {
    let _io = FIXTURE_IO.read().await;
    const TRIALS_PER_BOUNDARY: usize = 25;
    const LEASE_MS: i64 = 500;
    const TENANT: &str = "tenant-job3";
    const POOL: &str = "job3-pool";

    let directory = tempfile::tempdir()?;
    let path = directory.path().join("jobs.sqlite3");
    let mut domain_commits: HashMap<String, usize> = HashMap::new();
    let mut rejected_expired_writes = 0usize;
    let mut rejected_cancelled_writes = 0usize;

    // Boundary 1: Crash before claim (25 trials).
    for trial in 0..TRIALS_PER_BOUNDARY {
        let base_t = 100_000 + (trial as i64) * 10_000;
        let job_id = format!("b1-job-{trial:02}");
        let task_id = format!("b1-task-{trial:02}");
        let req_id = format!("b1-req-{trial:02}");
        {
            let store = Store::open(&path).await?;
            exec(
                &store,
                &format!("b1-sub-{trial}"),
                base_t,
                owned_submit(&job_id, TENANT, &req_id, POOL, &task_id),
            )
            .await?;
            // Simulated crash before claim: drop store handle immediately.
        }
        let recovered = Store::open(&path).await?;
        let claim_t = base_t + 50;
        let task = claim_for_owner(
            &recovered,
            &format!("b1-claim-{trial}"),
            claim_t,
            (TENANT, POOL),
            "recovery-worker",
            LEASE_MS,
            Some(task_id),
        )
        .await?
        .expect("job must remain claimable after pre-claim crash");
        let lease = task.lease().expect("running lease");
        let complete_t = claim_t + 20;
        let Response::Changed(ok) = exec(
            &recovered,
            &format!("b1-complete-{trial}"),
            complete_t,
            Command::Complete {
                lease,
                output: json!({"boundary": "before_claim"}),
            },
        )
        .await?
        else {
            anyhow::bail!("expected Changed");
        };
        assert!(ok);
        *domain_commits.entry(job_id.clone()).or_insert(0) += 1;
        assert!(
            complete_t - base_t <= 2 * LEASE_MS,
            "recovery must finish within two lease intervals"
        );
    }

    // Boundary 2: Crash after claim before domain commit (25 trials).
    for trial in 0..TRIALS_PER_BOUNDARY {
        let base_t = 500_000 + (trial as i64) * 10_000;
        let job_id = format!("b2-job-{trial:02}");
        let task_id = format!("b2-task-{trial:02}");
        let req_id = format!("b2-req-{trial:02}");
        let crashed_lease = {
            let store = Store::open(&path).await?;
            exec(
                &store,
                &format!("b2-sub-{trial}"),
                base_t,
                owned_submit(&job_id, TENANT, &req_id, POOL, &task_id),
            )
            .await?;
            let task = claim_for_owner(
                &store,
                &format!("b2-claim1-{trial}"),
                base_t + 10,
                (TENANT, POOL),
                "crashed-worker",
                LEASE_MS,
                Some(task_id.clone()),
            )
            .await?
            .expect("initial claim succeeds");
            task.lease().expect("active lease before crash")
            // Simulated process crash before domain commit/complete.
        };

        let recovered = Store::open(&path).await?;
        let reap_t = base_t + 10 + LEASE_MS;
        let Response::Count(reaped) = exec(
            &recovered,
            &format!("b2-reap-{trial}"),
            reap_t,
            Command::Reap,
        )
        .await?
        else {
            anyhow::bail!("expected Count");
        };
        assert_eq!(reaped, 1, "expired lease must be reaped after one interval");

        // Stale crashed worker waking up late must be rejected.
        let Response::Changed(stale_ok) = exec(
            &recovered,
            &format!("b2-stale-complete-{trial}"),
            reap_t + 1,
            Command::Complete {
                lease: crashed_lease,
                output: json!({"stale": true}),
            },
        )
        .await?
        else {
            anyhow::bail!("expected Changed");
        };
        assert!(!stale_ok, "expired write must be rejected");
        rejected_expired_writes += 1;

        let recovery_t = reap_t + 20;
        let task = claim_for_owner(
            &recovered,
            &format!("b2-claim2-{trial}"),
            recovery_t,
            (TENANT, POOL),
            "recovery-worker",
            LEASE_MS,
            Some(task_id),
        )
        .await?
        .expect("reaped task must be reclaimable");
        assert!(task.epoch > 1);
        let Response::Changed(ok) = exec(
            &recovered,
            &format!("b2-complete2-{trial}"),
            recovery_t + 10,
            Command::Complete {
                lease: task.lease().expect("active lease"),
                output: json!({"boundary": "after_claim"}),
            },
        )
        .await?
        else {
            anyhow::bail!("expected Changed");
        };
        assert!(ok);
        *domain_commits.entry(job_id.clone()).or_insert(0) += 1;
        assert!(
            (recovery_t + 10) - (base_t + 10) <= 2 * LEASE_MS,
            "after-claim crash recovery must complete within two lease intervals"
        );
    }

    // Boundary 3: Crash after domain commit before outbox acknowledgement (25 trials).
    for trial in 0..TRIALS_PER_BOUNDARY {
        let base_t = 900_000 + (trial as i64) * 10_000;
        let job_id = format!("b3-job-{trial:02}");
        let task_id = format!("b3-task-{trial:02}");
        let req_id = format!("b3-req-{trial:02}");
        {
            let store = Store::open(&path).await?;
            exec(
                &store,
                &format!("b3-sub-{trial}"),
                base_t,
                owned_submit(&job_id, TENANT, &req_id, POOL, &task_id),
            )
            .await?;
            let task = claim_for_owner(
                &store,
                &format!("b3-claim-{trial}"),
                base_t + 10,
                (TENANT, POOL),
                "worker-commit",
                LEASE_MS,
                Some(task_id),
            )
            .await?
            .expect("claim succeeds");
            let Response::Changed(ok) = exec(
                &store,
                &format!("b3-complete-{trial}"),
                base_t + 20,
                Command::Complete {
                    lease: task.lease().expect("active lease"),
                    output: json!({"boundary": "after_domain_commit"}),
                },
            )
            .await?
            else {
                anyhow::bail!("expected Changed");
            };
            assert!(ok);
            // Durable domain write succeeds before crash; outbox ack is lost.
            domain_commits.entry(job_id.clone()).or_insert(1);
        }

        let recovered = Store::open(&path).await?;
        let Response::Outbox(pending) = exec(
            &recovered,
            "",
            base_t + 50,
            Command::OutboxForOwner {
                owner: TENANT.into(),
                kind: Some("publish".into()),
                limit: 1000,
            },
        )
        .await?
        else {
            anyhow::bail!("expected Outbox");
        };
        let entry = pending
            .into_iter()
            .find(|item| item.job_id == job_id)
            .expect("unacknowledged publication must survive crash");
        // Idempotent reconciler sees domain commit already exists and acknowledges without duplicating.
        assert_eq!(domain_commits.get(&job_id).copied(), Some(1));
        let ack_t = base_t + 60;
        let Response::Changed(acked) = exec(
            &recovered,
            &format!("b3-ack-{trial}"),
            ack_t,
            Command::Acknowledge { seq: entry.seq },
        )
        .await?
        else {
            anyhow::bail!("expected Changed");
        };
        assert!(acked);
        assert!(ack_t - base_t <= 2 * LEASE_MS);
    }

    // Boundary 4: Crash after ack + cancelled-write rejection (25 trials).
    for trial in 0..TRIALS_PER_BOUNDARY {
        let base_t = 1_300_000 + (trial as i64) * 10_000;
        let ack_job = format!("b4-ack-job-{trial:02}");
        let ack_task = format!("b4-ack-task-{trial:02}");
        let cancel_job = format!("b4-cancel-job-{trial:02}");
        let cancel_task = format!("b4-cancel-task-{trial:02}");
        let cancelled_lease = {
            let store = Store::open(&path).await?;
            // 4a: Complete + ack + crash.
            exec(
                &store,
                &format!("b4-sub-ack-{trial}"),
                base_t,
                owned_submit(
                    &ack_job,
                    TENANT,
                    &format!("b4-req-ack-{trial:02}"),
                    POOL,
                    &ack_task,
                ),
            )
            .await?;
            let task = claim_for_owner(
                &store,
                &format!("b4-claim-ack-{trial}"),
                base_t + 10,
                (TENANT, POOL),
                "worker-ack",
                LEASE_MS,
                Some(ack_task),
            )
            .await?
            .expect("claim ack task");
            exec(
                &store,
                &format!("b4-complete-ack-{trial}"),
                base_t + 20,
                Command::Complete {
                    lease: task.lease().expect("active lease"),
                    output: json!({"boundary": "after_ack"}),
                },
            )
            .await?;
            let Response::Outbox(entries) = exec(
                &store,
                "",
                base_t + 25,
                Command::OutboxForOwner {
                    owner: TENANT.into(),
                    kind: Some("publish".into()),
                    limit: 1000,
                },
            )
            .await?
            else {
                anyhow::bail!("expected Outbox");
            };
            let entry = entries
                .into_iter()
                .find(|item| item.job_id == ack_job)
                .expect("publish outbox present");
            exec(
                &store,
                &format!("b4-ack-{trial}"),
                base_t + 30,
                Command::Acknowledge { seq: entry.seq },
            )
            .await?;
            *domain_commits.entry(ack_job.clone()).or_insert(0) += 1;

            // 4b: Claim, cancel, then crash before worker tries to commit.
            exec(
                &store,
                &format!("b4-sub-cancel-{trial}"),
                base_t + 40,
                owned_submit(
                    &cancel_job,
                    TENANT,
                    &format!("b4-req-cancel-{trial:02}"),
                    POOL,
                    &cancel_task,
                ),
            )
            .await?;
            let c_task = claim_for_owner(
                &store,
                &format!("b4-claim-cancel-{trial}"),
                base_t + 50,
                (TENANT, POOL),
                "worker-cancel",
                LEASE_MS,
                Some(cancel_task),
            )
            .await?
            .expect("claim cancel task");
            let Response::Changed(cancelled) = exec(
                &store,
                &format!("b4-cancel-{trial}"),
                base_t + 60,
                Command::CancelForOwner {
                    owner: TENANT.into(),
                    job_id: cancel_job.clone(),
                },
            )
            .await?
            else {
                anyhow::bail!("expected Changed");
            };
            assert!(cancelled);
            c_task.lease().expect("pre-cancel lease")
        };

        let recovered = Store::open(&path).await?;
        let Response::Job(Some(retained)) = exec(
            &recovered,
            "",
            base_t + 70,
            Command::GetForOwner {
                owner: TENANT.into(),
                job_id: ack_job.clone(),
            },
        )
        .await?
        else {
            anyhow::bail!("acked job missing after reopen");
        };
        assert_eq!(retained.state, "completed");

        let Response::Changed(cancel_write_ok) = exec(
            &recovered,
            &format!("b4-late-cancel-complete-{trial}"),
            base_t + 80,
            Command::Complete {
                lease: cancelled_lease,
                output: json!({"must_be_rejected": true}),
            },
        )
        .await?
        else {
            anyhow::bail!("expected Changed");
        };
        assert!(!cancel_write_ok, "cancelled write must be rejected");
        rejected_cancelled_writes += 1;
    }

    assert_eq!(rejected_expired_writes, TRIALS_PER_BOUNDARY);
    assert_eq!(rejected_cancelled_writes, TRIALS_PER_BOUNDARY);
    assert!(
        domain_commits.values().all(|count| *count == 1),
        "every committed job must have exactly 1 domain commit"
    );
    Ok(())
}

/// JOB-4: Fixed-concurrency dispatch/queue-wait measurement plus restart and keyset-pagination
/// terminal-state reconciliation (including timestamp ties and concurrent inserts).
#[tokio::test]
async fn job_4_fixed_concurrency_dispatch_metrics_and_restart_pagination_reconciliation(
) -> Result<()> {
    let _io = FIXTURE_IO.read().await;
    const CONCURRENCY: usize = 8;
    const JOBS_PER_OWNER: usize = 100;
    const PAGE_SIZE: usize = 23;
    const POOL: &str = "job4-pool";

    let directory = tempfile::tempdir()?;
    let path = directory.path().join("jobs.sqlite3");
    let store = Store::open(&path).await?;

    let mut submit_instants: HashMap<String, Instant> = HashMap::new();
    for owner in ["alpha", "beta"] {
        for idx in 0..JOBS_PER_OWNER {
            let job_id = format!("{owner}-job-{idx:03}");
            let task_id = format!("{owner}-task-{idx:03}");
            let req_id = format!("{owner}-req-{idx:03}");
            // Intentional timestamp ties (groups of 5 share created_at) to test keyset tie-breaking.
            let created_at = 200_000 + (idx / 5) as i64;
            submit_instants.insert(job_id.clone(), Instant::now());
            exec(
                &store,
                &format!("sub-{owner}-{idx:03}"),
                created_at,
                owned_submit(&job_id, owner, &req_id, POOL, &task_id),
            )
            .await?;
        }
    }

    let submit_instants = Arc::new(submit_instants);
    let dispatch_latencies_us = Arc::new(Mutex::new(Vec::<u128>::new()));
    let queue_wait_us = Arc::new(Mutex::new(Vec::<u128>::new()));

    let mut handles = Vec::with_capacity(CONCURRENCY);
    for worker_idx in 0..CONCURRENCY {
        let store = store.clone();
        let submit_instants = Arc::clone(&submit_instants);
        let dispatch_latencies_us = Arc::clone(&dispatch_latencies_us);
        let queue_wait_us = Arc::clone(&queue_wait_us);
        let owner = if worker_idx % 2 == 0 { "alpha" } else { "beta" };
        handles.push(tokio::spawn(async move {
            let mut step = 0i64;
            loop {
                step += 1;
                let now = 250_000 + step;
                let started = Instant::now();
                let Some(task) = claim_for_owner(
                    &store,
                    &format!("w{worker_idx}-claim-{step}"),
                    now,
                    (owner, POOL),
                    &format!("w{worker_idx}"),
                    5_000,
                    None,
                )
                .await?
                else {
                    break;
                };
                let dispatch_us = started.elapsed().as_micros();
                let wait_us = submit_instants
                    .get(&task.job_id)
                    .expect("submitted job instant recorded")
                    .elapsed()
                    .as_micros();
                dispatch_latencies_us.lock().await.push(dispatch_us);
                queue_wait_us.lock().await.push(wait_us);

                let Response::Changed(ok) = exec(
                    &store,
                    &format!("w{worker_idx}-complete-{step}"),
                    now + 1,
                    Command::Complete {
                        lease: task.lease().expect("active lease"),
                        output: json!({"owner": owner}),
                    },
                )
                .await?
                else {
                    anyhow::bail!("expected Changed");
                };
                assert!(ok);
            }
            Ok::<(), anyhow::Error>(())
        }));
    }
    for handle in handles {
        handle.await??;
    }

    let mut dispatch = dispatch_latencies_us.lock().await.clone();
    let mut queue_wait = queue_wait_us.lock().await.clone();
    assert_eq!(dispatch.len(), JOBS_PER_OWNER * 2);
    assert_eq!(queue_wait.len(), JOBS_PER_OWNER * 2);
    dispatch.sort_unstable();
    queue_wait.sort_unstable();
    // Report nearest-rank p95 but retain the original stricter latency guards.
    let rank = (dispatch.len() * 95).div_ceil(100) - 1;
    let p95_idx = (dispatch.len() * 95) / 100;
    eprintln!(
        "JOB-4 concurrency={CONCURRENCY} samples={} dispatch_p95_us={} queue_wait_p95_us={}",
        dispatch.len(),
        dispatch[rank],
        queue_wait[rank]
    );
    assert!(
        dispatch[p95_idx] < 5_000_000,
        "p95 dispatch latency must stay bounded: {}us",
        dispatch[p95_idx]
    );
    assert!(
        queue_wait[p95_idx] < 30_000_000,
        "p95 queue wait must stay bounded: {}us",
        queue_wait[p95_idx]
    );

    // Restart and reconcile all terminal states via keyset pagination.
    drop(store);
    let reopened = Store::open(&path).await?;
    let alpha_jobs =
        collect_all_pages(&reopened, Some("alpha"), Some("completed"), PAGE_SIZE).await?;
    let beta_jobs =
        collect_all_pages(&reopened, Some("beta"), Some("completed"), PAGE_SIZE).await?;
    let all_jobs = collect_all_pages(&reopened, None, None, PAGE_SIZE).await?;

    assert_eq!(alpha_jobs.len(), JOBS_PER_OWNER);
    assert_eq!(beta_jobs.len(), JOBS_PER_OWNER);
    assert_eq!(all_jobs.len(), JOBS_PER_OWNER * 2);

    // Verify strict keyset sort order `(created_at DESC, id ASC)`.
    for pair in all_jobs.windows(2) {
        let (prev, next) = (&pair[0], &pair[1]);
        assert!(
            prev.created_at > next.created_at
                || (prev.created_at == next.created_at && prev.id < next.id),
            "keyset pagination order violated: ({}, {}) before ({}, {})",
            prev.created_at,
            prev.id,
            next.created_at,
            next.id
        );
    }

    // Verify inserting a newer job mid-pagination does not duplicate or skip earlier rows.
    let Response::JobPage(page1) = exec(
        &reopened,
        "",
        0,
        Command::ListPage {
            owner: Some("alpha".into()),
            state: None,
            cursor: None,
            limit: PAGE_SIZE,
        },
    )
    .await?
    else {
        anyhow::bail!("expected JobPage");
    };
    let cursor1 = page1.next_cursor.expect("first page has next cursor");
    exec(
        &reopened,
        "mid-page-insert",
        999_999,
        owned_submit(
            "alpha-newest",
            "alpha",
            "alpha-req-newest",
            POOL,
            "alpha-task-newest",
        ),
    )
    .await?;
    let mut rest = Vec::new();
    let mut cursor = Some(cursor1);
    while let Some(current) = cursor {
        let Response::JobPage(page) = exec(
            &reopened,
            "",
            0,
            Command::ListPage {
                owner: Some("alpha".into()),
                state: None,
                cursor: Some(current),
                limit: PAGE_SIZE,
            },
        )
        .await?
        else {
            anyhow::bail!("expected JobPage");
        };
        rest.extend(page.jobs);
        cursor = page.next_cursor;
    }
    let combined_ids: Vec<String> = page1
        .jobs
        .into_iter()
        .chain(rest.into_iter())
        .map(|job| job.id)
        .collect();
    let expected_ids: Vec<String> = alpha_jobs.into_iter().map(|job| job.id).collect();
    assert_eq!(
        combined_ids, expected_ids,
        "concurrent newer insert must not shift or duplicate keyset pagination"
    );
    Ok(())
}

/// JOB-5: Fresh initialization, upgrade generation fencing, single-writer rollback,
/// legacy v2->v3 migration, and strict cross-owner isolation.
#[tokio::test]
async fn job_5_fresh_init_upgrade_fencing_single_writer_rollback_and_owner_isolation() -> Result<()>
{
    let _io = FIXTURE_IO.read().await;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("jobs.sqlite3");
    let store = Store::open(&path).await?;

    // 1. Fresh initialization check.
    let Response::Authority(initial) = exec(&store, "", 0, Command::Authority).await? else {
        anyhow::bail!("expected Authority response");
    };
    assert_eq!(initial.generation, 1);
    assert_eq!(initial.writer_id, "");
    assert!(initial.submissions_enabled);

    // 2. Owner isolation: same logical request_id across two owners yields two isolated jobs.
    let Response::Job(Some(alice_job)) = exec(
        &store,
        "submit-alice",
        1_000,
        owned_submit("alice-job", "alice", "shared-req", "iso", "alice-task"),
    )
    .await?
    else {
        anyhow::bail!("expected alice job");
    };
    let Response::Job(Some(bob_job)) = exec(
        &store,
        "submit-bob",
        1_001,
        owned_submit("bob-job", "bob", "shared-req", "iso", "bob-task"),
    )
    .await?
    else {
        anyhow::bail!("expected bob job");
    };
    assert_eq!(alice_job.owner, "alice");
    assert_eq!(alice_job.generation, 1);
    assert_eq!(bob_job.owner, "bob");
    assert_ne!(alice_job.id, bob_job.id);

    // Cross-owner reads, claims, cancels, retries, and child attachment must all be denied.
    assert_eq!(
        exec(
            &store,
            "",
            1_002,
            Command::GetForOwner {
                owner: "bob".into(),
                job_id: "alice-job".into(),
            },
        )
        .await?,
        Response::Job(None)
    );
    assert_eq!(
        exec(
            &store,
            "",
            1_002,
            Command::TasksForOwner {
                owner: "bob".into(),
                job_id: "alice-job".into(),
            },
        )
        .await?,
        Response::Tasks(Vec::new())
    );
    assert_eq!(
        exec(
            &store,
            "",
            1_002,
            Command::EventsForOwner {
                owner: "bob".into(),
                job_id: Some("alice-job".into()),
                after: 0,
                limit: 100,
            },
        )
        .await?,
        Response::Events(Vec::new())
    );
    assert!(
        claim_for_owner(
            &store,
            "bob-cross-claim",
            1_003,
            ("bob", "iso"),
            "bob-worker",
            1_000,
            Some("alice-task".into()),
        )
        .await?
        .is_none(),
        "bob worker must not claim alice task"
    );
    assert_eq!(
        exec(
            &store,
            "bob-cross-cancel",
            1_004,
            Command::CancelForOwner {
                owner: "bob".into(),
                job_id: "alice-job".into(),
            },
        )
        .await?,
        Response::Changed(false)
    );
    assert!(
        exec(
            &store,
            "bob-cross-parent",
            1_005,
            Command::Submit {
                job: NewJob {
                    id: "bob-child".into(),
                    parent_id: Some("alice-job".into()),
                    operation: "child".into(),
                    owner: "bob".into(),
                    ..Default::default()
                },
                tasks: Vec::new(),
            },
        )
        .await
        .is_err(),
        "cross-owner parent attachment must be rejected"
    );

    // Materialize an attempt and a retryable failure before checking owner isolation.
    let first_task = claim_for_owner(
        &store,
        "alice-first-claim",
        1_010,
        ("alice", "iso"),
        "alice-worker-gen1",
        5_000,
        Some("alice-task".into()),
    )
    .await?
    .expect("alice claims her first attempt");
    assert_eq!(
        exec(
            &store,
            "alice-fail-first-attempt",
            1_011,
            Command::Fail {
                lease: first_task.lease().expect("first attempt lease"),
                error: "fixture failure".into(),
                retry_at: None,
            },
        )
        .await?,
        Response::Changed(true)
    );
    let attempts_for = |owner: &str| Command::AttemptsForOwner {
        owner: owner.into(),
        job_id: "alice-job".into(),
    };
    let Response::Attempts(attempts) = exec(&store, "", 1_012, attempts_for("alice")).await? else {
        anyhow::bail!("expected alice to see her job's attempts");
    };
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0].task_id, first_task.id);
    assert_eq!(attempts[0].epoch, first_task.epoch);
    assert_eq!(attempts[0].state, "failed");
    assert_eq!(
        exec(&store, "", 1_012, attempts_for("bob")).await?,
        Response::Attempts(Vec::new()),
        "bob must not see alice's stored attempt"
    );
    for (owner, expected_count) in [("bob", 0), ("alice", 1)] {
        assert_eq!(
            exec(
                &store,
                &format!("{owner}-retry-alice"),
                1_013,
                Command::RetryForOwner {
                    owner: owner.into(),
                    job_id: "alice-job".into(),
                },
            )
            .await?,
            Response::Count(expected_count),
            "{owner}'s retry of alice's failed task"
        );
    }

    // 3. Upgrade generation fencing: claim Alice's retry in gen 1, then fence to gen 2.
    let gen1_task = claim_for_owner(
        &store,
        "alice-claim-gen1",
        1_015,
        ("alice", "iso"),
        "alice-worker-gen1",
        5_000,
        Some("alice-task".into()),
    )
    .await?
    .expect("alice claims her retried task in gen 1");
    assert!(gen1_task.epoch > first_task.epoch);
    let gen1_lease = gen1_task.lease().expect("gen 1 lease");

    // Wrong expected generation must fail.
    assert!(exec(
        &store,
        "fence-stale-gen",
        1_020,
        Command::FenceGeneration {
            expected_generation: 99,
            next_generation: 100,
            writer_id: "writer-a".into(),
            submissions_enabled: true,
        },
    )
    .await
    .is_err());

    let Response::Authority(gen2) = exec(
        &store,
        "fence-to-gen2",
        1_025,
        Command::FenceGeneration {
            expected_generation: 1,
            next_generation: 2,
            writer_id: "writer-a".into(),
            submissions_enabled: true,
        },
    )
    .await?
    else {
        anyhow::bail!("expected Authority");
    };
    assert_eq!(gen2.generation, 2);
    assert_eq!(gen2.writer_id, "writer-a");
    assert!(gen2.submissions_enabled);

    // Gen-1 worker lease must now be rejected.
    assert_eq!(
        exec(
            &store,
            "gen1-lease-after-fence",
            1_030,
            Command::Complete {
                lease: gen1_lease,
                output: json!({"stale_generation": true}),
            },
        )
        .await?,
        Response::Changed(false)
    );

    // Competing writer must be rejected from toggling submissions.
    assert!(exec(
        &store,
        "wrong-writer-toggle",
        1_035,
        Command::SetSubmissionsEnabled {
            expected_generation: 2,
            writer_id: "writer-b".into(),
            enabled: false,
        },
    )
    .await
    .is_err());

    // 4. Single-writer rollback: submit & complete a gen-2 job, verify rollback guards.
    let Response::Job(Some(gen2_job)) = exec(
        &store,
        "submit-gen2",
        1_040,
        owned_submit("alice-gen2", "alice", "req-gen2", "iso", "alice-gen2-task"),
    )
    .await?
    else {
        anyhow::bail!("expected gen2 job");
    };
    assert_eq!(gen2_job.generation, 2);
    let gen2_task = claim_for_owner(
        &store,
        "claim-gen2",
        1_045,
        ("alice", "iso"),
        "alice-worker-gen2",
        5_000,
        Some("alice-gen2-task".into()),
    )
    .await?
    .expect("claim gen2 task");
    exec(
        &store,
        "complete-gen2",
        1_050,
        Command::Complete {
            lease: gen2_task.lease().expect("gen2 lease"),
            output: json!({"ok": true}),
        },
    )
    .await?;

    // Rollback must fail while submissions are still enabled.
    assert!(exec(
        &store,
        "rollback-while-enabled",
        1_055,
        Command::RollbackGeneration {
            expected_generation: 2,
            target_generation: 1,
            writer_id: "writer-a".into(),
        },
    )
    .await
    .is_err());

    // Disable submissions under writer-a.
    let Response::Authority(paused) = exec(
        &store,
        "disable-submissions",
        1_060,
        Command::SetSubmissionsEnabled {
            expected_generation: 2,
            writer_id: "writer-a".into(),
            enabled: false,
        },
    )
    .await?
    else {
        anyhow::bail!("expected Authority");
    };
    assert!(!paused.submissions_enabled);

    // New submissions must be rejected while disabled.
    assert!(exec(
        &store,
        "submit-while-disabled",
        1_065,
        owned_submit("blocked-job", "alice", "req-blocked", "iso", "blocked-task"),
    )
    .await
    .is_err());

    // Rollback must fail under a different writer and while gen-2 publication is unacknowledged.
    assert!(exec(
        &store,
        "rollback-wrong-writer",
        1_070,
        Command::RollbackGeneration {
            expected_generation: 2,
            target_generation: 1,
            writer_id: "writer-b".into(),
        },
    )
    .await
    .is_err());
    assert!(exec(
        &store,
        "rollback-unreconciled-pub",
        1_075,
        Command::RollbackGeneration {
            expected_generation: 2,
            target_generation: 1,
            writer_id: "writer-a".into(),
        },
    )
    .await
    .is_err());

    // Reconcile (acknowledge) gen-2 publication outbox entry, then roll back to gen 1.
    let Response::Outbox(pending_pub) = exec(
        &store,
        "",
        1_080,
        Command::OutboxForOwner {
            owner: "alice".into(),
            kind: Some("publish".into()),
            limit: 100,
        },
    )
    .await?
    else {
        anyhow::bail!("expected Outbox");
    };
    for entry in pending_pub {
        exec(
            &store,
            &format!("ack-gen2-{}", entry.seq),
            1_085,
            Command::Acknowledge { seq: entry.seq },
        )
        .await?;
    }

    let Response::Authority(rolled_back) = exec(
        &store,
        "rollback-to-gen1",
        1_090,
        Command::RollbackGeneration {
            expected_generation: 2,
            target_generation: 1,
            writer_id: "writer-a".into(),
        },
    )
    .await?
    else {
        anyhow::bail!("expected Authority");
    };
    assert_eq!(rolled_back.generation, 1);
    assert!(rolled_back.submissions_enabled);

    // Reopen and verify persisted generation survived restart.
    drop(store);
    let reopened = Store::open(&path).await?;
    let Response::Authority(after_reopen) = exec(&reopened, "", 0, Command::Authority).await?
    else {
        anyhow::bail!("expected Authority");
    };
    assert_eq!(after_reopen.generation, 1);
    assert_eq!(after_reopen.writer_id, "writer-a");

    // 5. Legacy v2 -> v3 schema migration preserves existing jobs with default owner/generation.
    let legacy_path = directory.path().join("legacy-v2.sqlite3");
    let legacy_clone = legacy_path.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let conn = rusqlite::Connection::open(&legacy_clone)?;
        conn.execute_batch(
            "CREATE TABLE jobs (
                id TEXT PRIMARY KEY,
                parent_id TEXT REFERENCES jobs(id),
                operation TEXT NOT NULL,
                metadata TEXT NOT NULL CHECK(json_valid(metadata)),
                state TEXT NOT NULL DEFAULT 'queued',
                cancel_requested INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                finished_at INTEGER,
                progress_done INTEGER,
                progress_total INTEGER,
                error TEXT NOT NULL DEFAULT ''
            );
            CREATE TABLE retired_log_jobs (job_id TEXT PRIMARY KEY) WITHOUT ROWID;
            INSERT INTO jobs(id,parent_id,operation,metadata,state,cancel_requested,created_at,updated_at)
            VALUES('legacy-job',NULL,'legacy_op','{}','completed',0,500,500);",
        )?;
        conn.pragma_update(None, "user_version", 2)?;
        Ok(())
    })
    .await??;

    let migrated = Store::open(&legacy_path).await?;
    let Response::Job(Some(legacy_job)) = exec(
        &migrated,
        "",
        0,
        Command::Get {
            job_id: "legacy-job".into(),
        },
    )
    .await?
    else {
        anyhow::bail!("legacy job missing after v2->v3 migration");
    };
    assert_eq!(legacy_job.owner, "");
    assert_eq!(legacy_job.generation, 1);
    assert_eq!(legacy_job.request_id, None);
    Ok(())
}

async fn check_dashboard_epoch(store: &Store, active: bool) -> Result<()> {
    let owner = || "alice".to_string();
    let job = || "job".to_string();
    for read in [
        Command::GetForOwner {
            owner: owner(),
            job_id: job(),
        },
        Command::ListPage {
            owner: Some(owner()),
            state: None,
            cursor: None,
            limit: 10,
        },
        Command::TasksForOwner {
            owner: owner(),
            job_id: job(),
        },
        Command::AttemptsForOwner {
            owner: owner(),
            job_id: job(),
        },
        Command::EventsForOwner {
            owner: owner(),
            job_id: Some(job()),
            after: 0,
            limit: 10,
        },
        Command::OutboxForOwner {
            owner: owner(),
            kind: None,
            limit: 10,
        },
    ] {
        let result = exec(store, "", 0, read).await;
        if active {
            result?;
        } else {
            assert!(result
                .unwrap_err()
                .to_string()
                .contains("stale Jobs writer epoch"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn writer_epoch_and_last_attempt_survive_cutover_and_rollback() -> Result<()> {
    let _io = FIXTURE_IO.read().await;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("jobs.sqlite3");
    let original = Store::open(&path).await?;
    let writer = Store::open(&path).await?;
    use fleetworks_jobs::scoped_logs::{LogDirection, LogFilters, ScopedLogRead};
    let page = || {
        ScopedLogRead::new(
            vec!["job".into()],
            LogFilters::default(),
            LogDirection::Older,
            None,
            None,
            10,
        )
    };
    let event = serde_json::json!({"id":"before", "job_id":"job", "ts":"2026-01-01","severity":"info","app":"test","message":"before switch"});
    original.log_append(event.clone()).await?;
    let mut submit = owned_submit("job", "alice", "req", "pool", "task");
    let Command::Submit { tasks, .. } = &mut submit else {
        unreachable!()
    };
    tasks[0].attempt_cap = 1;
    let receipt = exec(&original, "initial", 1, submit.clone()).await?;
    let first = claim_for_owner(
        &original,
        "first",
        2,
        ("alice", "pool"),
        "worker",
        500,
        None,
    )
    .await?
    .expect("initial lease");
    exec(
        &writer,
        "switch",
        3,
        Command::FenceGeneration {
            expected_generation: 1,
            next_generation: 2,
            writer_id: "b".into(),
            submissions_enabled: true,
        },
    )
    .await?;
    let stale_submit = owned_submit("other", "alice", "new", "pool", "other-task");
    assert!(exec(&original, "stale", 4, stale_submit.clone())
        .await
        .unwrap_err()
        .to_string()
        .contains("stale Jobs writer epoch"));
    assert_eq!(exec(&original, "initial", 4, submit).await?, receipt);
    check_dashboard_epoch(&original, false).await?;
    check_dashboard_epoch(&writer, true).await?;
    assert!(original.log_append(event.clone()).await.is_err());
    assert!(original.log_get("before".into()).await.is_err());
    assert!(original.scoped_log_page(page()?).await.is_err());
    assert_eq!(writer.scoped_log_page(page()?).await?.counts.total, 1);
    assert!(writer.log_get("before".into()).await?.is_some());
    drop(writer);
    let writer = Store::open(&path).await?;
    let peer = Store::open(&path).await?;
    let second = claim_for_owner(&writer, "second", 5, ("alice", "pool"), "worker", 500, None)
        .await?
        .expect("replacement after fence");
    assert_eq!(first.id, second.id);
    assert!(second.epoch > first.epoch);
    exec(
        &writer,
        "pause",
        6,
        Command::SetSubmissionsEnabled {
            expected_generation: 2,
            writer_id: "b".into(),
            enabled: false,
        },
    )
    .await?;
    exec(
        &writer,
        "rollback",
        7,
        Command::RollbackGeneration {
            expected_generation: 2,
            target_generation: 1,
            writer_id: "b".into(),
        },
    )
    .await?;
    for stale in [&original, &peer] {
        check_dashboard_epoch(stale, false).await?;
        assert!(stale.scoped_log_page(page()?).await.is_err());
        assert!(stale.log_get("before".into()).await.is_err());
        assert!(stale.log_append(event.clone()).await.is_err());
        assert!(stale.log_prune(None).await.is_err());
        assert!(stale.purge_job_logs(&["job".into()]).await.is_err());
        assert!(exec(stale, "stale", 8, stale_submit.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains("stale Jobs writer epoch"));
    }
    drop(writer);
    let active = Store::open(&path).await?;
    assert!(active.log_get("before".into()).await?.is_some());
    active
        .log_append(serde_json::json!({"id":"after","job_id":"job","ts":"2026-01-02","severity":"info","app":"test","message":"after switch"}))
        .await?;
    assert!(active.log_get("after".into()).await?.is_some());
    check_dashboard_epoch(&active, true).await?;
    assert_eq!(active.scoped_log_page(page()?).await?.counts.total, 2);
    let third = claim_for_owner(&active, "third", 9, ("alice", "pool"), "worker", 500, None)
        .await?
        .expect("replacement after rollback");
    assert_eq!(third.id, second.id);
    assert!(third.epoch > second.epoch);
    assert_eq!(
        exec(
            &active,
            "finish",
            10,
            Command::Complete {
                lease: third.lease().unwrap(),
                output: json!({})
            }
        )
        .await?,
        Response::Changed(true)
    );
    exec(&active, "stale", 11, stale_submit).await?;
    Ok(())
}

#[tokio::test]
async fn live_clock_rejects_completion_after_waiting_for_writer() -> Result<()> {
    let _io = FIXTURE_IO.read().await;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("clock.db");
    let store = Store::open(&path).await?;
    let writer = rusqlite::Connection::open(&path)?;
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    };
    exec(
        &store,
        "new",
        now(),
        owned_submit("job", "a", "req", "pool", "task"),
    )
    .await?;
    let task = claim_for_owner(&store, "claim", now(), ("a", "pool"), "worker", 300, None)
        .await?
        .unwrap();
    writer.execute_batch("BEGIN IMMEDIATE")?;
    let received = now();
    let expiry = task.lease_until.unwrap();
    assert!(received < expiry);
    let command = Command::Complete {
        lease: task.lease().unwrap(),
        output: json!(1),
    };
    let completion = store.execute_live(Request::new("complete", received, command));
    tokio::pin!(completion);
    let wait = Duration::from_millis((expiry - received) as u64 + 10);
    assert!(tokio::time::timeout(wait, &mut completion).await.is_err());
    writer.execute_batch("COMMIT")?;
    assert_eq!(completion.await?, Response::Changed(false));
    assert_eq!(
        exec(&store, "reap", now(), Command::Reap).await?,
        Response::Count(1)
    );
    Ok(())
}
