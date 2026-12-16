//! Opt-in SurrealDB scheduler and durable delivery queue benchmark.
//! See the readiness plan's JOB-4 measurement procedure.
#![cfg(feature = "embedded")]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use argos_osint_core::storage::bootstrap;
use argos_osint_core::storage::connect_registry;
use argos_osint_core::storage::connect_registry::RegistryAuthority;
use argos_osint_core::storage::job_context::InteractiveAdmission;
use argos_osint_core::storage::job_dispatch;
use argos_osint_core::storage::job_dispatch::DeliveryClaim;
use argos_osint_core::storage::job_dispatch::DeliveryFinish;
use argos_osint_core::storage::job_dispatch::DeliveryOutcome;
use argos_osint_core::storage::job_dispatch::Envelope;
use argos_osint_core::storage::jobs::NewJob;
use argos_osint_core::storage::jobs::NewTask;
use argos_osint_core::storage::jobs_paging;
use argos_osint_core::storage::open::Target;
use argos_osint_core::storage::repo::Repository;
use chrono::Utc;
use fleetworks_contracts::connect::RegistrationEnsureRequest;
use fleetworks_contracts::context::ActivityScope;
use fleetworks_contracts::context::JobOrigin;
use fleetworks_contracts::context::OriginSource;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_jobs::queue::Queue;
use fleetworks_jobs::queue::QueueCommand;
use fleetworks_jobs::queue::QueueRequest;
use fleetworks_jobs::queue::QueueResponse;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;
use tokio::process::Command;
use tokio::task::JoinSet;
use tokio::time;

const TEST: &str = "job_4_surrealdb_scheduler";
const CHILD_PHASE: &str = "FLEETWORKS_JOB4_SCHEDULER_PHASE";
const TRIAL_PREFIX: &str = "fleetworks-job4-scheduler-";
const JOBS: usize = 200;
const WORKERS: usize = 8;
const PAGE_SIZE: usize = 23;
const EXECUTION_LEASE_SECS: i64 = 45;
const DELIVERY_VISIBILITY_MS: i64 = 45_000;
const EMPTY_POLL_INTERVAL: Duration = Duration::from_millis(10);
const PHASE_TIMEOUT: Duration = Duration::from_secs(180);
const POOL: &str = "job4_scheduler";
const QUEUE_NAME: &str = "fleetworks.job4.scheduler";
const SCOPE: &str = "job4-scope";
const STORE: &str = "surreal";
const QUEUE: &str = "queue";
const REGISTRATION: &str = "registration.json";

fn authority() -> RegistryAuthority {
    RegistryAuthority::new(SCOPE, "job4-native", "job4-access")
        .expect("explicit benchmark authority")
}

fn job_id(index: usize) -> String {
    format!("job4-{index:03}")
}

async fn initialize(repo: &Repository) -> Result<RegisteredContext> {
    bootstrap::ensure_network_identity(repo.db()).await?;
    connect_registry::initialize_control(repo.db()).await?;
    job_dispatch::ensure_queue_transport(repo.db(), POOL).await?;
    job_dispatch::enable_pool(repo.db(), POOL).await?;
    let receipt = connect_registry::ensure(
        repo,
        &authority(),
        &RegistrationEnsureRequest::new(
            "job4-registration".into(),
            Some("192.0.2.74".parse()?),
            "job4-installation".into(),
        ),
    )
    .await?
    .receipt;
    Ok(connect_registry::registration_context(
        repo,
        &authority(),
        &receipt.registration_id,
        receipt.revision,
    )
    .await?)
}

async fn admit(
    repo: &Repository,
    context: &RegisteredContext,
) -> Result<BTreeMap<String, Instant>> {
    // All creation keys tie, so pagination must use the job ID tie-breaker.
    let created_at = Utc::now();
    let mut ready = BTreeMap::new();
    for index in 0..JOBS {
        let id = job_id(index);
        let task_id = format!("{id}-task");
        let admission = InteractiveAdmission::native(
            authority(),
            context.clone(),
            JobOrigin::new(
                context,
                OriginSource::Native,
                id.clone(),
                Utc::now().to_rfc3339(),
                0,
                Vec::new(),
            ),
        )?;
        let accepted = job_dispatch::submit_interactive(
            repo.db(),
            &NewJob {
                id: &id,
                kind: "task",
                operation: POOL,
                parent: None,
                created_at,
            },
            &NewTask {
                id: &task_id,
                job: &id,
                pool: POOL,
                operation: POOL,
                priority: 0,
                deps: Vec::new(),
                input_hash: "job4-fixture",
                created_at,
            },
            &admission,
        )
        .await?;
        let acknowledged_at = Instant::now();
        ensure!(accepted, "fresh admission expected for {id}");
        ready.insert(id, acknowledged_at);
    }
    Ok(ready)
}

async fn queue_command(queue: &Queue, key: String, command: QueueCommand) -> Result<QueueResponse> {
    queue
        .execute(QueueRequest::new(
            key,
            Utc::now().timestamp_millis(),
            command,
        ))
        .await
}

async fn relay(repo: &Repository, queue: &Queue) -> Result<()> {
    for index in 0..JOBS {
        let claim = job_dispatch::claim_ready(repo.db(), POOL, "job4-relay", Utc::now())
            .await?
            .with_context(|| format!("missing ready outbox entry {index}"))?;
        let envelope = &claim.envelope;
        let identity = serde_json::to_vec(&(
            &envelope.workspace_generation,
            &envelope.task_id,
            envelope.revision,
        ))?;
        let delivery_id = format!("{:x}", Sha256::digest(identity));
        ensure!(
            queue_command(
                queue,
                format!("publish:{delivery_id}"),
                QueueCommand::Publish {
                    queue: QUEUE_NAME.into(),
                    id: delivery_id,
                    payload: serde_json::to_vec(envelope)?,
                },
            )
            .await?
                == QueueResponse::Published(true),
            "expected a durable first publish for {}",
            envelope.job_id
        );
        ensure!(
            job_dispatch::mark_published(repo.db(), &claim, Utc::now()).await?,
            "relay lost its publish lease for {}",
            envelope.job_id
        );
    }
    Ok(())
}

struct Sample {
    job_id: String,
    dispatch_us: u128,
    queue_wait_us: u128,
}

async fn worker(
    repo: Repository,
    queue: Queue,
    ready: Arc<BTreeMap<String, Instant>>,
    index: usize,
) -> Result<Vec<Sample>> {
    let owner = format!("job4-worker-{index}");
    let mut samples = Vec::with_capacity(JOBS / WORKERS);
    let mut poll = 0;
    while samples.len() < JOBS / WORKERS {
        poll += 1;
        let response = queue_command(
            &queue,
            format!("{owner}-receive-{poll}"),
            QueueCommand::Claim {
                queue: QUEUE_NAME.into(),
                owner: owner.clone(),
                visibility_ms: DELIVERY_VISIBILITY_MS,
            },
        )
        .await?;
        let QueueResponse::Delivery(delivery) = response else {
            anyhow::bail!("expected Jobs queue delivery for {owner}");
        };
        let Some(delivery) = delivery else {
            time::sleep(EMPTY_POLL_INTERVAL).await;
            continue;
        };
        let envelope = Envelope::decode(&delivery.payload)?;
        let eligible_at = ready
            .get(&envelope.job_id)
            .with_context(|| format!("unexpected job {}", envelope.job_id))?;
        let operation = format!("{owner}-claim-{poll}");
        let now = Utc::now();
        let claim_start = Instant::now();
        let claim = job_dispatch::claim_delivery(
            repo.db(),
            &envelope,
            &owner,
            EXECUTION_LEASE_SECS,
            now,
            &operation,
        )
        .await?;
        let claim_end = Instant::now();
        let DeliveryClaim::Claimed(lease) = claim else {
            anyhow::bail!(
                "expected an authoritative lease for {}: {claim:?}",
                envelope.job_id
            );
        };
        let job_id = envelope.job_id;
        ensure!(
            job_dispatch::finish_delivery(
                repo.db(),
                &lease,
                DeliveryOutcome::Complete {
                    result_ref: &job_id
                },
                Utc::now(),
            )
            .await?
                == DeliveryFinish::Completed,
            "failed to settle {job_id}"
        );
        ensure!(
            queue_command(
                &queue,
                format!("{owner}-ack-{poll}"),
                QueueCommand::Ack {
                    token: delivery.token
                },
            )
            .await?
                == QueueResponse::Changed(true),
            "failed to acknowledge {job_id}"
        );
        samples.push(Sample {
            job_id,
            dispatch_us: claim_end.duration_since(claim_start).as_micros(),
            queue_wait_us: claim_end.duration_since(*eligible_at).as_micros(),
        });
    }
    Ok(samples)
}

fn p95(mut samples: Vec<u128>) -> u128 {
    samples.sort_unstable();
    samples[(samples.len() * 95).div_ceil(100) - 1]
}

async fn measure(repo: &Repository, queue: &Queue, root: &Path) -> Result<()> {
    let context = initialize(repo).await?;
    tokio::fs::write(root.join(REGISTRATION), serde_json::to_vec(&context)?).await?;
    let admission_start = Instant::now();
    let ready = Arc::new(admit(repo, &context).await?);
    let admission_us = admission_start.elapsed().as_micros();

    let drain_start = Instant::now();
    let mut workers = JoinSet::new();
    for index in 0..WORKERS {
        workers.spawn(worker(repo.clone(), queue.clone(), ready.clone(), index));
    }
    let (_, samples) = tokio::try_join!(relay(repo, queue), async {
        let mut samples = BTreeMap::new();
        while let Some(result) = workers.join_next().await {
            for sample in result?? {
                ensure!(
                    samples.insert(sample.job_id.clone(), sample).is_none(),
                    "logical job settled more than once"
                );
            }
        }
        Ok::<_, anyhow::Error>(samples)
    })?;
    let drain_us = drain_start.elapsed().as_micros();
    ensure!(
        samples.keys().eq(ready.keys()),
        "submitted and settled job IDs differ"
    );
    let dispatch_p95 = p95(samples.values().map(|s| s.dispatch_us).collect());
    let queue_wait_p95 = p95(samples.values().map(|s| s.queue_wait_us).collect());
    // Retain the existing SQLite fixture's absolute JOB-4 bounds alongside
    // the paired comparison, which the evidence runner computes separately.
    let receipt = json!({
        "concurrency": WORKERS,
        "samples": samples.len(),
        "dispatch_p95_us": dispatch_p95,
        "queue_wait_p95_us": queue_wait_p95,
        "admission_wall_us": admission_us,
        "drain_wall_us": drain_us,
        "observations": samples.values().map(|s| json!({
            "job_id": s.job_id,
            "dispatch_us": s.dispatch_us,
            "queue_wait_us": s.queue_wait_us,
        })).collect::<Vec<_>>(),
    });
    println!("JOB-4-SCHEDULER {receipt}");
    ensure!(
        dispatch_p95 < 5_000_000,
        "dispatch p95 exceeds five seconds"
    );
    ensure!(
        queue_wait_p95 < 30_000_000,
        "queue wait p95 exceeds 30 seconds"
    );
    Ok(())
}

async fn reconcile(repo: &Repository, queue: &Queue, root: &Path) -> Result<()> {
    let saved: RegisteredContext =
        serde_json::from_slice(&tokio::fs::read(root.join(REGISTRATION)).await?)?;
    let context = connect_registry::registration_context(
        repo,
        &authority(),
        &saved.registration_id,
        saved.registration_revision,
    )
    .await?;
    let scope = ActivityScope::for_workstation(&context);
    let mut filters = jobs_paging::Filters::default();
    filters.operation = POOL.into();
    let window = jobs_paging::CreationWindow::at(Utc::now());
    let mut cursor = None;
    let mut seen = 0;
    let total_pages = JOBS.div_ceil(PAGE_SIZE);
    for number in 1..=total_pages {
        let page = jobs_paging::page(
            repo.db(),
            SCOPE,
            &scope,
            &filters,
            &window,
            cursor.as_ref(),
            PAGE_SIZE,
        )
        .await?;
        assert_eq!(page.matched_total, Some(JOBS as u64));
        assert_eq!(page.rows.len(), (JOBS - seen).min(PAGE_SIZE));
        for row in page.rows {
            let expected_id = job_id(seen);
            assert_eq!(row.job.id, expected_id, "job order or identity changed");
            assert_eq!(row.job.state, "completed", "{expected_id}");
            assert_eq!(row.job.result_ref, expected_id);
            assert!(
                !row.job.finished_at.is_empty(),
                "{expected_id} lacks terminal timestamp"
            );
            seen += 1;
        }
        assert_eq!(page.has_more, number < total_pages);
        assert_eq!(page.next_anchor.is_some(), page.has_more);
        cursor = page.next_anchor;
    }
    assert_eq!(seen, JOBS);
    assert_eq!(
        queue_command(
            queue,
            "reconcile-empty-queue".into(),
            QueueCommand::Claim {
                queue: QUEUE_NAME.into(),
                owner: "job4-reconcile".into(),
                visibility_ms: DELIVERY_VISIBILITY_MS,
            },
        )
        .await?,
        QueueResponse::Delivery(None)
    );
    println!(
        "JOB-4-SCHEDULER-REOPEN {}",
        json!({"terminal_jobs": seen, "pages": total_pages})
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "opt-in on-disk JOB-4 production scheduler measurement"]
async fn job_4_surrealdb_scheduler() -> Result<()> {
    if let Ok(phase) = std::env::var(CHILD_PHASE) {
        let root = std::env::current_dir()?;
        ensure!(
            root.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(TRIAL_PREFIX)),
            "scheduler child requires a disposable benchmark directory"
        );
        let reopen = match phase.as_str() {
            "measure" => false,
            "reconcile" => true,
            _ => anyhow::bail!("invalid scheduler benchmark phase"),
        };
        let store = root.join(STORE);
        let queue_path = root.join(QUEUE);
        ensure!(
            store.exists() == reopen && queue_path.exists() == reopen,
            "unexpected store state for {phase}"
        );
        let repo = Repository::connect(&Target::Embedded { path: store }, "argos", "job4").await?;
        let queue = Queue::open(queue_path).await?;
        if reopen {
            return reconcile(&repo, &queue, &root).await;
        }
        return measure(&repo, &queue, &root).await;
    }

    let fixture =
        tokio::task::spawn_blocking(|| tempfile::Builder::new().prefix(TRIAL_PREFIX).tempdir())
            .await??;
    let executable = std::env::current_exe()?;
    for phase in ["measure", "reconcile"] {
        let result = time::timeout(
            PHASE_TIMEOUT,
            Command::new(&executable)
                .current_dir(fixture.path())
                .env(CHILD_PHASE, phase)
                .args(["--ignored", "--exact", TEST, "--nocapture"])
                .kill_on_drop(true)
                .output(),
        )
        .await
        .with_context(|| format!("scheduler benchmark {phase} timed out"))??;
        print!("{}", String::from_utf8_lossy(&result.stdout));
        ensure!(
            result.status.success()
                && String::from_utf8_lossy(&result.stdout)
                    .contains("1 passed; 0 failed; 0 ignored"),
            "scheduler benchmark {phase} did not complete: {} {}",
            result.status,
            String::from_utf8_lossy(&result.stderr)
        );
    }
    tokio::task::spawn_blocking(move || fixture.close()).await??;
    Ok(())
}
