//! Durable native maintenance/tool consumers and the independent index pump.

use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use anyhow::Result;
use argos_osint_api::datasets::DatasetStore;
use argos_osint_core::events::Severity;
use argos_osint_core::osint::manual;
use argos_osint_core::osint::manual::DurableToolOutcome;
use argos_osint_core::storage::analysis;
use argos_osint_core::storage::classifier_activation;
use argos_osint_core::storage::job_dispatch;
use argos_osint_core::storage::job_dispatch::AdmissionReadiness;
use argos_osint_core::storage::job_dispatch::DeliveryClaim;
use argos_osint_core::storage::job_dispatch::DeliveryFinish;
use argos_osint_core::storage::job_dispatch::DeliveryOutcome;
use argos_osint_core::storage::job_dispatch::Envelope;
use argos_osint_core::storage::job_dispatch::PressureStreak;
use argos_osint_core::storage::job_resources::{Allocator, Demand, DiskSpace, Grant, WorkId};
use argos_osint_core::storage::jobs;
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::setup_jobs;
use chrono::Utc;
use fleetworks_contracts::readiness::MaintenanceOperation;
use fleetworks_contracts::resource_admission::{ResourceVector, ResourceWait};
use sha2::Digest;
use sha2::Sha256;
use tokio::sync::mpsc;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::MissedTickBehavior;

use crate::actor_index_worker::ActorIndexWorker;
use crate::actor_index_worker::TickReport;
use crate::queue_client::Client;
use crate::queue_client::Disposition;
use crate::queue_client::Received;

const LEASE_SECONDS: i64 = 45;
const PRESSURE_RETRY_BASE_SECS: i64 = 60;
const PRESSURE_RETRY_MAX_SECS: i64 = 5 * 60;
const INDEX_ACTIVE_EMBEDDED: Duration = Duration::from_millis(250);
const INDEX_ACTIVE_DISTRIBUTED: Duration = Duration::from_secs(1);
const INDEX_IDLE_MAX: Duration = Duration::from_secs(3);
const RELAY_ACTIVE_DELAY: Duration = Duration::from_millis(500);
const RELAY_IDLE_MAX: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct AdaptiveBackoff {
    active: Duration,
    max: Duration,
    current: Duration,
}

impl AdaptiveBackoff {
    fn new(active: Duration, max: Duration) -> Self {
        Self {
            active,
            max: max.max(active),
            current: active,
        }
    }

    fn delay(self) -> Duration {
        self.current
    }

    fn record(&mut self, active_work: bool) -> Duration {
        if active_work {
            self.current = self.active;
        } else {
            self.current = if self.current < self.active {
                self.active
            } else {
                self.current.saturating_mul(2).min(self.max)
            };
        }
        self.current
    }
}

#[derive(Debug, PartialEq, Eq)]
enum PressureRetry {
    After {
        delay_secs: i64,
        streak: PressureStreak,
    },
    TimedOut,
}

/// The open attempt comes first. Interruption, relinquish and non-pressure
/// outcomes interrupt the evidence of continuous pressure.
fn previous_pressure_streak(
    attempts: &[job_dispatch::AttemptSummary],
    now_ms: i64,
) -> Option<PressureStreak> {
    let mut since_ms = None;
    let mut retries = 0_i64;
    for attempt in attempts.iter().skip(1) {
        if attempt.outcome != "retry_scheduled"
            || !crate::setup_jobs::is_worker_pressure_failure(&attempt.error_message)
        {
            break;
        }
        if let (Some(since_ms), Some(saved_retries)) =
            (attempt.pressure_since_ms, attempt.pressure_retry_count)
        {
            return Some(PressureStreak {
                since_ms,
                retries: saved_retries.saturating_add(retries),
            });
        }
        // Old attempts only have a reliable pressure event at finish.
        let Some(since_finish) = attempt.finished_age_ms else {
            break;
        };
        since_ms = Some(now_ms.saturating_sub(since_finish.max(0)));
        retries += 1;
    }
    since_ms.map(|since_ms| PressureStreak { since_ms, retries })
}

/// Back off 1, 2 and 4 min, then up to 5 min, while worker pressure persists.
fn pressure_retry(
    previous: Option<PressureStreak>,
    event: crate::setup_jobs::PressureEvent,
    now_ms: i64,
) -> PressureRetry {
    let mut streak = previous
        .filter(|_| !event.committed_new_rows)
        .unwrap_or(PressureStreak {
            since_ms: event.observed_at_ms,
            retries: 0,
        });
    let age = crate::setup_jobs::seed_pressure_age(streak.since_ms, now_ms);
    let limit = crate::setup_jobs::SEED_PRESSURE_LIMIT;
    if age >= limit {
        return PressureRetry::TimedOut;
    }
    let remaining_secs = (limit - age).as_millis().div_ceil(1000) as i64;
    let delay_secs = (PRESSURE_RETRY_BASE_SECS << streak.retries.clamp(0, 3))
        .min(PRESSURE_RETRY_MAX_SECS)
        .min(remaining_secs);
    streak.retries = streak.retries.saturating_add(1);
    PressureRetry::After { delay_secs, streak }
}

#[path = "analysis_job.rs"]
mod analysis_job;
#[path = "native_pool.rs"]
mod lanes;
#[path = "actor_reindex_job.rs"]
mod reindex_job;

/// In-process or remote service configuration for [`run_with_config`].
pub(crate) struct LocalWorkerConfig {
    pub(crate) broker: Client,
    pub(crate) store: DatasetStore,
    pub(crate) index: Option<ActorIndexWorker>,
    pub(crate) relinquish_on_shutdown: bool,
}

pub(crate) async fn run(
    repo: Repository,
    workspace: PathBuf,
    signal: impl Future<Output = ()>,
) -> Result<()> {
    let (broker, store, index) = tokio::task::spawn_blocking({
        let workspace = workspace.clone();
        move || {
            let queue = std::env::var("FLEETWORKS_NATIVE_QUEUE_NAME")
                .unwrap_or_else(|_| "fleetworks.native".into());
            anyhow::ensure!(
                queue != "fleetworks.atlas" && !queue.trim().is_empty() && queue.len() <= 128,
                "native queue must be separate from Atlas"
            );
            let broker = Client::new(
                &std::env::var("FLEETWORKS_JOBS_ORIGIN")?,
                &crate::fleetworks::read_secret("FLEETWORKS_JOBS_TOKEN")?,
                queue,
            )?;
            let store = DatasetStore::open(workspace.join("staged-datasets"))?;
            let index = match std::env::var("FLEETWORKS_SEARCH_ORIGIN") {
                Ok(origin) => Some(ActorIndexWorker::new(
                    &origin,
                    &crate::fleetworks::read_secret("FLEETWORKS_SEARCH_TOKEN")?,
                    &crate::fleetworks::read_secret("FLEETWORKS_SEARCH_WRITE_TOKEN")?,
                    format!("actor-index-{}", argos_osint_core::store::new_id()),
                )?),
                Err(std::env::VarError::NotPresent) => None,
                Err(_) => anyhow::bail!("invalid search origin encoding"),
            };
            Ok::<_, anyhow::Error>((broker, store, index))
        }
    })
    .await??;
    run_with_config(
        repo,
        workspace,
        LocalWorkerConfig {
            broker,
            store,
            index,
            relinquish_on_shutdown: false,
        },
        signal,
    )
    .await?;
    Ok(())
}

/// Run the durable native maintenance worker lanes until `signal` resolves,
/// returning the count of active leases cleanly relinquished on shutdown.
pub(crate) async fn run_with_config(
    repo: Repository,
    workspace: PathBuf,
    config: LocalWorkerConfig,
    signal: impl Future<Output = ()>,
) -> Result<usize> {
    let LocalWorkerConfig {
        broker,
        store,
        index,
        relinquish_on_shutdown,
    } = config;
    let reindex = index.is_some();
    // This configuration flag already selects the Embedded runtime and its
    // checkpoint-preserving shutdown behavior. Distributed receives no analysis lane.
    let (routes, receivers) =
        lanes::bounded_for_capabilities::<Received>(reindex, false, relinquish_on_shutdown);
    let pools: Vec<_> = receivers.iter().map(|(lane, _)| lane.pool()).collect();
    job_dispatch::configure_pool(repo.db(), setup_jobs::TRAIN_POOL, false).await?;
    classifier_activation::configure_consumer(&repo, false).await?;
    setup_jobs::enable_operation(repo.db(), MaintenanceOperation::TrainClassifier, false).await?;
    for pool in &pools {
        job_dispatch::ensure_queue_transport(repo.db(), pool).await?;
        job_dispatch::enable_pool(repo.db(), pool).await?;
    }
    setup_jobs::enable_operation(repo.db(), MaintenanceOperation::SeedActors, true).await?;
    if reindex {
        setup_jobs::enable_operation(repo.db(), MaintenanceOperation::ReindexActors, true).await?;
    }
    let (stop, receive) = watch::channel(false);
    let tools = Arc::new(manual::Tools::default());
    let relinquished = Arc::new(AtomicUsize::new(0));
    let mut tasks = JoinSet::new();
    tasks.spawn(index_loop(
        repo.clone(),
        index,
        receive.clone(),
        relinquish_on_shutdown,
        store.resource_allocator().cloned(),
    ));
    let runtime = LaneRuntime {
        repo: repo.clone(),
        workspace,
        store: store.clone(),
        tools,
        relinquish_on_shutdown,
        relinquished: Arc::clone(&relinquished),
    };
    for (lane, receiver) in receivers {
        tasks.spawn(consume_lane(
            runtime.clone(),
            lane,
            receiver,
            receive.clone(),
        ));
    }
    tracing::info!(
        role = if relinquish_on_shutdown {
            "local-ipc-worker"
        } else {
            "native-worker"
        },
        worker_pools = pools.len(),
        actor_index_pump = reindex,
        storage = "connected",
        "Fleetworks startup summary: maintenance worker ready"
    );
    let relay_repo = repo.clone();
    let relay_stop = receive.clone();
    tasks.spawn(
        async move { relay(&relay_repo, &store, &broker, &pools, &routes, relay_stop).await },
    );
    tokio::pin!(signal);
    let mut result = tokio::select! {
        _=&mut signal=>Ok(()),
        ended=tasks.join_next()=>match ended {
            Some(Ok(Err(error)))=>Err(error),Some(Err(error))=>Err(error.into()),
            _=>Err(anyhow::anyhow!("native worker lane ended before shutdown")),
        },
    };
    let _ = stop.send(true);
    while let Some(ended) = tasks.join_next().await {
        let ended = ended.map_err(anyhow::Error::from).and_then(|result| result);
        if result.is_ok() {
            result = ended;
        }
    }
    result.map(|()| relinquished.load(Ordering::Acquire))
}

async fn index_work_pending(repo: &Repository) -> bool {
    let Ok(reply) = repo
        .db()
        .query(
            "RETURN (SELECT VALUE (blocked OR retry_at > time::now()) FROM ONLY actor_search_control:catalog) ?? false;
             RETURN (SELECT VALUE (next_sequence > acknowledged_sequence OR pending_json != '' OR !backfill_complete) FROM ONLY actor_search_control:catalog) ?? false;
             RETURN (SELECT VALUE (phase != 'completed' AND reason_code != 'reindex_job_not_active') FROM ONLY actor_search_rebuild:catalog) ?? false;
             RETURN ((SELECT VALUE status FROM ONLY brain_actor_seed:catalog) = 'running');",
        )
        .await
    else {
        return false;
    };
    let Ok(mut reply) = reply.check() else {
        return false;
    };
    let cooling_or_blocked: Option<bool> = reply.take(0).ok().flatten();
    if cooling_or_blocked.unwrap_or(false) {
        return false;
    }
    let outbox_pending: Option<bool> = reply.take(1).ok().flatten();
    let rebuild_active: Option<bool> = reply.take(2).ok().flatten();
    let seed_running: Option<bool> = reply.take(3).ok().flatten();
    outbox_pending.unwrap_or(false)
        || rebuild_active.unwrap_or(false)
        || seed_running.unwrap_or(false)
}

async fn index_loop(
    repo: Repository,
    mut index: Option<ActorIndexWorker>,
    mut stop: watch::Receiver<bool>,
    embedded: bool,
    allocator: Option<Arc<Allocator>>,
) -> Result<()> {
    if index.is_none() {
        wait_stop(&mut stop).await;
        return Ok(());
    }
    let base = if embedded {
        // Poll between writer admission windows without changing write pacing.
        INDEX_ACTIVE_EMBEDDED
    } else {
        INDEX_ACTIVE_DISTRIBUTED
    };
    let mut backoff = AdaptiveBackoff::new(base, INDEX_IDLE_MAX);
    let poll_sleep = tokio::time::sleep(backoff.delay());
    tokio::pin!(poll_sleep);
    loop {
        tokio::select! {
            biased;
            _ = wait_stop(&mut stop) => break,
            _ = &mut poll_sleep => {
                if let Some(index) = index.as_mut() {
                    let work = index.tick(&repo, allocator.as_ref());
                    let result = if embedded && allocator.is_none() {
                        // Shutdown can leave a prepared batch replayable. The
                        // coordinator releases its fenced lease after this loop.
                        let Some(result) = index_tick_until_stop(&mut stop, work).await else {
                            break;
                        };
                        result
                    } else {
                        work.await
                    };
                    let active_work = match result {
                        Ok(TickReport::Visible { .. }) => true,
                        Ok(TickReport::Waiting) => index_work_pending(&repo).await,
                        Ok(TickReport::Deferred { .. }) => false,
                        Err(_) => {
                            tracing::warn!(
                                code = "actor_index_tick_failed",
                                "Actor index coordinator will reconcile durable state"
                            );
                            false
                        }
                    };
                    let delay = backoff.record(active_work);
                    poll_sleep
                        .as_mut()
                        .reset(tokio::time::Instant::now() + delay);
                }
            }
        }
        if *stop.borrow() {
            break;
        }
    }
    if let Some(index) = index.as_ref() {
        let _ = index.release(&repo).await;
    }
    Ok(())
}

async fn index_tick_until_stop<T>(
    stop: &mut watch::Receiver<bool>,
    work: impl Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        _ = wait_stop(stop) => None,
        result = work => Some(result),
    }
}

async fn relay(
    repo: &Repository,
    store: &DatasetStore,
    broker: &Client,
    pools: &[&str],
    routes: &lanes::Routes<Received>,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let owner = format!("native-worker-{}", argos_osint_core::store::new_id());
    let mut turn = 0;
    let mut last_recovery = Option::<std::time::Instant>::None;
    let mut backoff = AdaptiveBackoff::new(RELAY_ACTIVE_DELAY, RELAY_IDLE_MAX);
    let poll_sleep = tokio::time::sleep(backoff.delay());
    tokio::pin!(poll_sleep);
    let mut housekeeping = tokio::time::interval(Duration::from_secs(60));
    housekeeping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            _ = wait_stop(&mut stop) => return Ok(()),
            _ = housekeeping.tick() => {
                if store.expire_abandoned(repo).await.is_err() {
                    tracing::warn!(code = "dataset_expiry_pending", "Dataset expiry cleanup remains pending");
                }
            }
            _ = &mut poll_sleep => {
                let run_recovery = last_recovery.is_none_or(|at| at.elapsed() >= Duration::from_secs(5));
                let result = async {
                    let mut did_work = false;
                    // Publishing and routing remain independent of every long
                    // operation. Rotate the first pool; one source item per pool.
                    for offset in 0..pools.len() {
                        let pool = pools[(turn + offset) % pools.len()];
                        if run_recovery {
                            job_dispatch::recover_expired(repo.db(), pool, Utc::now()).await?;
                        }
                        if let Some(claim) = job_dispatch::claim_ready(repo.db(), pool, &owner, Utc::now()).await? {
                            did_work = true;
                            let envelope = &claim.envelope;
                            let identity = serde_json::to_vec(&(&envelope.workspace_generation, &envelope.task_id, envelope.revision))?;
                            broker.publish(format!("{:x}", Sha256::digest(identity)), serde_json::to_vec(envelope)?).await?;
                            job_dispatch::mark_published(repo.db(), &claim, Utc::now()).await?;
                        }
                    }
                    if run_recovery {
                        last_recovery = Some(std::time::Instant::now());
                    }
                    if !pools.is_empty() {
                        turn = (turn + 1) % pools.len();
                    }
                    if let Some(received) = broker.claim(&owner).await? {
                        did_work = true;
                        let pool = match Envelope::decode(received.payload()) {
                            Ok(envelope) => envelope.pool,
                            Err(_) => {
                                received.settle(Disposition::DeadLetter).await?;
                                return Ok::<_, anyhow::Error>(did_work);
                            }
                        };
                        match routes.try_send(&pool, received) {
                            Ok(()) => (),
                            Err(lanes::RouteError::Full(received)) => received.settle(Disposition::Requeue).await?,
                            Err(lanes::RouteError::Unknown(received)) => {
                                // A replica without configured search must not
                                // destroy a Reindex delivery for another replica.
                                let known = lanes::Lane::ALL.iter().any(|lane| lane.pool() == pool);
                                received.settle(if known { Disposition::Requeue } else { Disposition::DeadLetter }).await?;
                            }
                        }
                    }
                    Ok::<_, anyhow::Error>(did_work)
                }.await;
                let did_work = match result {
                    Ok(did_work) => did_work,
                    Err(_) => {
                        tracing::warn!(code = "native_dispatch_retry", "Durable native dispatch will reconcile after service interruption");
                        false
                    }
                };
                let delay = backoff.record(did_work);
                poll_sleep
                    .as_mut()
                    .reset(tokio::time::Instant::now() + delay);
            }
        }
        if *stop.borrow() {
            return Ok(());
        }
    }
}

async fn wait_stop(stop: &mut watch::Receiver<bool>) {
    if !*stop.borrow() {
        let _ = stop.changed().await;
    }
}

#[derive(Clone)]
struct LaneRuntime {
    repo: Repository,
    workspace: PathBuf,
    store: DatasetStore,
    tools: Arc<manual::Tools>,
    relinquish_on_shutdown: bool,
    relinquished: Arc<AtomicUsize>,
}

async fn consume_lane(
    runtime: LaneRuntime,
    lane: lanes::Lane,
    mut receiver: mpsc::Receiver<lanes::Routed<Received>>,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let owner = format!(
        "native-{}-{}",
        lane.pool(),
        argos_osint_core::store::new_id()
    );
    let mut active = JoinSet::new();
    let channel_closed = loop {
        tokio::select! {
            biased;
            _ = wait_stop(&mut stop) => break false,
            ended = active.join_next(), if !active.is_empty() => {
                report_delivery(lane, ended);
            }
            value = receiver.recv() => {
                let Some(routed) = value else { break true; };
                let runtime = runtime.clone();
                let mut stop = stop.clone();
                let owner = owner.clone();
                active.spawn(async move {
                    let (received, _delivery_slot) = routed.into_parts();
                    // Box the long-lived worker future to keep parser/analysis
                    // state off the executor's normal thread stack.
                    Box::pin(handle(
                        &runtime.repo,
                        &runtime.workspace,
                        &runtime.store,
                        &runtime.tools,
                        &DeliveryLane { owner: &owner, pools: &[lane.pool()] },
                        received,
                        &mut stop,
                        runtime.relinquish_on_shutdown,
                        &runtime.relinquished,
                    ))
                    .await
                });
            }
        }
    };
    receiver.close();
    while let Ok(routed) = receiver.try_recv() {
        let (received, _delivery_slot) = routed.into_parts();
        let _ = received.settle(Disposition::Requeue).await;
    }
    // Active jobs observe stop and join their blocking workers before their
    // capacity is released. Dropping the JoinSet would abort that cleanup.
    while let Some(ended) = active.join_next().await {
        report_delivery(lane, Some(ended));
    }
    anyhow::ensure!(
        !channel_closed || *stop.borrow(),
        "native lane channel closed"
    );
    Ok(())
}

fn report_delivery(lane: lanes::Lane, ended: Option<Result<Result<()>, tokio::task::JoinError>>) {
    if !matches!(ended, Some(Ok(Ok(())))) {
        tracing::warn!(
            code = "native_lane_delivery_retry",
            pool = lane.pool(),
            "Durable native delivery will reconcile its database and queue leases"
        );
    }
}

const MIB: u64 = 1024 * 1024;

/// Admit a queued task before a durable running attempt or working buffers.
/// Reindex deliveries only observe a separate coordinator; the actual writer's
/// storage and memory are provisioned with the Embedded search engine.
async fn reserve_delivery(
    repo: &Repository,
    store: &DatasetStore,
    workspace: &std::path::Path,
    envelope: &Envelope,
) -> Result<Result<Option<Arc<Grant>>, Disposition>> {
    let Some(allocator) = store.resource_allocator().filter(|_| {
        matches!(
            envelope.pool.as_str(),
            setup_jobs::SEED_POOL | analysis::POOL
        )
    }) else {
        return Ok(Ok(None));
    };
    let now = Utc::now();
    let candidate = match job_dispatch::admission_readiness(repo.db(), envelope, now).await? {
        AdmissionReadiness::Ready(candidate) => candidate,
        AdmissionReadiness::Stale => {
            allocator.forget(&envelope.task_id);
            return Ok(Err(Disposition::Ack));
        }
        AdmissionReadiness::Deferred { waiting_for_parent } => {
            allocator.forget(&envelope.task_id);
            if waiting_for_parent {
                job_dispatch::record_admission_wait(
                    repo.db(),
                    envelope,
                    ResourceWait::ParentInput,
                    now,
                )
                .await?;
            }
            return Ok(Err(Disposition::Requeue));
        }
    };
    let seed = envelope.pool == setup_jobs::SEED_POOL;
    let demand = if seed {
        if setup_jobs::seed_source_owned_elsewhere(repo, &envelope.job_id, now).await? {
            allocator.forget(&envelope.task_id);
            job_dispatch::record_admission_wait(repo.db(), envelope, ResourceWait::Source, now)
                .await?;
            return Ok(Err(Disposition::Requeue));
        }
        crate::setup_jobs::seed_resource_demand(repo, &envelope.job_id, &candidate.input_hash)
            .await?
    } else if candidate.operation == analysis::PROFILE_OPERATION {
        ResourceVector {
            cpu_millicores: 250,
            memory_bytes: 64 * MIB,
            disk_bytes: 16 * MIB,
        }
    } else {
        // The 16 MiB retained input window, one page, reducers, bounded graph
        // or CPU model scratch and serialized stage receipts all fit here.
        ResourceVector {
            cpu_millicores: 300,
            memory_bytes: 128 * MIB,
            disk_bytes: 32 * MIB,
        }
    };
    let identity = WorkId {
        root: candidate.root_id,
        job: envelope.job_id.clone(),
        task: envelope.task_id.clone(),
        depth: candidate.depth,
    };
    let free = tokio::task::spawn_blocking({
        let workspace = workspace.to_path_buf();
        move || argos_osint_core::hardware::filesystem_available_bytes(&workspace)
    })
    .await?;
    let preferred = ResourceVector {
        cpu_millicores: 1_000,
        ..demand
    };
    let mut demand = Demand::new(demand, preferred);
    if seed {
        demand = demand.with_seed_drain(ResourceVector {
            cpu_millicores: 100,
            memory_bytes: 8 * MIB,
            disk_bytes: 16 * MIB,
        });
    }
    let wait = match allocator.reserve_observed(
        identity,
        demand,
        Instant::now(),
        DiskSpace::Measured(free),
    ) {
        Ok(grant) => return Ok(Ok(Some(Arc::new(grant)))),
        Err(wait) => wait,
    };
    job_dispatch::record_admission_wait(repo.db(), envelope, wait, now).await?;
    Ok(Err(Disposition::Requeue))
}

struct DeliveryLane<'a> {
    owner: &'a str,
    pools: &'a [&'a str],
}

enum WorkerOutcome {
    Complete { result_ref: String },
    AnalysisCommitted,
    Failed { reason: &'static str },
    RetryAnalysisStorage,
    RetrySeedPressure { reason: &'static str },
    Relinquish { reason: &'static str },
    Stale,
}

#[allow(clippy::too_many_arguments)]
async fn handle(
    repo: &Repository,
    workspace: &std::path::Path,
    store: &DatasetStore,
    tools: &manual::Tools,
    lane: &DeliveryLane<'_>,
    received: Received,
    stop: &mut watch::Receiver<bool>,
    relinquish_on_shutdown: bool,
    relinquished: &AtomicUsize,
) -> Result<()> {
    let envelope = match Envelope::decode(received.payload()) {
        Ok(envelope) if lane.pools.contains(&envelope.pool.as_str()) => envelope,
        _ => {
            received.settle(Disposition::DeadLetter).await?;
            return Ok(());
        }
    };
    if *stop.borrow() {
        received.settle(Disposition::Requeue).await?;
        return Ok(());
    }
    let grant = match reserve_delivery(repo, store, workspace, &envelope).await? {
        Ok(grant) => grant,
        Err(disposition) => {
            received.settle(disposition).await?;
            return Ok(());
        }
    };
    let claim = job_dispatch::claim_delivery(
        repo.db(),
        &envelope,
        lane.owner,
        LEASE_SECONDS,
        Utc::now(),
        &argos_osint_core::store::new_id(),
    )
    .await?;
    let lease = match claim {
        DeliveryClaim::Stale => {
            received.settle(Disposition::Ack).await?;
            return Ok(());
        }
        DeliveryClaim::Deferred => {
            received.settle(Disposition::Requeue).await?;
            return Ok(());
        }
        DeliveryClaim::Claimed(lease) => lease,
    };
    // Seed and reindex have durable, idempotent checkpoints on both runtimes.
    // A planned Distributed restart must not turn those checkpoints into a
    // terminal failure or consume a failure retry.
    let shutdown_reason = if relinquish_on_shutdown {
        Some("local_backend_shutdown")
    } else if matches!(
        lease.task.pool.as_str(),
        setup_jobs::SEED_POOL | setup_jobs::REINDEX_POOL
    ) {
        Some("native_worker_shutdown")
    } else {
        None
    };
    let shutdown_outcome = || match shutdown_reason {
        Some(reason) => WorkerOutcome::Relinquish { reason },
        None => WorkerOutcome::Failed {
            reason: "native_worker_shutdown",
        },
    };
    let embedded_seed = relinquish_on_shutdown && lease.task.pool == setup_jobs::SEED_POOL;
    let analysis_delivery = lease.task.pool == analysis::POOL;
    let already_stopping = *stop.borrow();
    let previous_pressure = if embedded_seed && !already_stopping && lease.task.attempts > 1 {
        let now = Utc::now();
        let attempts = job_dispatch::recent_attempts(repo.db(), &lease, 64, now).await?;
        previous_pressure_streak(&attempts, now.timestamp_millis())
    } else {
        None
    };
    let mut pressure_event = None;
    let outcome = if *stop.borrow() {
        shutdown_outcome()
    } else {
        crate::setup_jobs::record_job_event(
            repo,
            &lease.task,
            Severity::Info,
            "task.started",
            format!(
                "Worker claimed {} (attempt {})",
                jobs::job_title(&lease.task.operation),
                lease.task.attempts
            ),
        )
        .await;
        let cancel = Arc::new(AtomicBool::new(false));
        let operation = async {
            if lease.task.pool == manual::TOOLS_POOL {
                tools
                    .execute_claimed(repo, &lease.task, cancel.clone())
                    .await
            } else if lease.task.pool == setup_jobs::REINDEX_POOL {
                reindex_job::execute(repo, &lease.task, &cancel).await
            } else if analysis_delivery && lease.task.operation == analysis::PROFILE_OPERATION {
                analysis::execute_profile_with_resources(repo, &lease, &cancel, grant.as_deref())
                    .await
            } else if analysis_delivery {
                analysis_job::execute(repo, &lease, &cancel, grant.as_ref()).await
            } else {
                match crate::setup_jobs::execute(
                    repo,
                    workspace.to_path_buf(),
                    store,
                    &lease.task,
                    cancel.clone(),
                    crate::setup_jobs::ExecutionAdmission {
                        embedded: relinquish_on_shutdown,
                        previous_pressure_since_ms: previous_pressure.map(|streak| streak.since_ms),
                        grant: grant.as_ref(),
                    },
                )
                .await?
                {
                    crate::setup_jobs::SetupOutcome::Complete => Ok(DurableToolOutcome::Complete {
                        result_ref: format!("setup:{}", lease.task.job_id),
                    }),
                    crate::setup_jobs::SetupOutcome::Interrupted => {
                        Ok(DurableToolOutcome::Failed {
                            reason: "setup_interrupted",
                        })
                    }
                    crate::setup_jobs::SetupOutcome::Pressure { reason, event } => {
                        pressure_event = Some(event);
                        Ok(DurableToolOutcome::Failed { reason })
                    }
                }
            }
        };
        tokio::pin!(operation);
        let mut heartbeat = tokio::time::interval(Duration::from_secs(5));
        heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
        heartbeat.tick().await;
        let mut last_renewed = tokio::time::Instant::now();
        let max_renew_gap = Duration::from_secs((LEASE_SECONDS as u64).saturating_sub(10));
        loop {
            tokio::select! {
                biased;
                _ = wait_stop(stop) => {
                    argos_osint_core::cancellation::cancel_with_notify(&cancel);
                    // Retain bulk work until cancellation is observed so it
                    // cannot outlive the delivery's lease.
                    let result = operation.await;
                    if analysis_delivery && matches!(result, Ok(DurableToolOutcome::Complete { .. })) {
                        break WorkerOutcome::AnalysisCommitted;
                    }
                    break shutdown_outcome();
                }
                _ = heartbeat.tick() => {
                    let queue_live = received.renew().await;
                    let job_live =
                        job_dispatch::renew_delivery(repo.db(), &lease, LEASE_SECONDS, Utc::now())
                            .await;
                    let lost = matches!(queue_live, Ok(false)) || matches!(job_live, Ok(false));
                    let renewed = matches!(queue_live, Ok(true)) && matches!(job_live, Ok(true));
                    if renewed {
                        last_renewed = tokio::time::Instant::now();
                    } else if lost || last_renewed.elapsed() >= max_renew_gap {
                        argos_osint_core::cancellation::cancel_with_notify(&cancel);
                        let result = operation.await;
                        if analysis_delivery && matches!(result, Ok(DurableToolOutcome::Complete { .. })) {
                            break WorkerOutcome::AnalysisCommitted;
                        }
                        break WorkerOutcome::Stale;
                    }
                }
                result = &mut operation => {
                    let durable = match result {
                        Ok(outcome) => outcome,
                        Err(_) if analysis_delivery => break WorkerOutcome::RetryAnalysisStorage,
                        Err(error) => DurableToolOutcome::Failed {
                            reason: crate::setup_jobs::safe_failure_reason(&error),
                        },
                    };
                    break match durable {
                        DurableToolOutcome::Complete { .. } if analysis_delivery => {
                            WorkerOutcome::AnalysisCommitted
                        }
                        DurableToolOutcome::Complete { result_ref } => {
                            WorkerOutcome::Complete { result_ref }
                        }
                        DurableToolOutcome::Failed { reason }
                            if shutdown_reason.is_some()
                                && (*stop.borrow()
                                    || matches!(
                                        reason,
                                        "setup_interrupted" | "actor_reindex_interrupted" | "analysis_interrupted"
                                    )) =>
                        {
                            shutdown_outcome()
                        }
                        DurableToolOutcome::Failed { reason }
                            if embedded_seed
                                && crate::setup_jobs::is_worker_pressure_failure(reason) =>
                        {
                            WorkerOutcome::RetrySeedPressure { reason }
                        }
                        DurableToolOutcome::Failed { reason } => WorkerOutcome::Failed { reason },
                        DurableToolOutcome::Stale => WorkerOutcome::Stale,
                        _ => return Err(anyhow::anyhow!("native_domain_outcome_unsupported")),
                    };
                }
            }
        }
    };
    let finish = match &outcome {
        // The final analysis receipt, findings and Jobs terminal state commit
        // together. No second close of the same lease is required.
        WorkerOutcome::AnalysisCommitted => DeliveryFinish::Completed,
        WorkerOutcome::RetryAnalysisStorage => {
            let finish = job_dispatch::finish_delivery(
                repo.db(),
                &lease,
                DeliveryOutcome::Retry {
                    reason: "analysis_storage_unavailable",
                    delay_secs: 5,
                },
                Utc::now(),
            )
            .await?;
            if matches!(finish, DeliveryFinish::Requeued | DeliveryFinish::Failed) {
                crate::setup_jobs::record_job_event(
                    repo,
                    &lease.task,
                    Severity::Warn,
                    "analysis.storage_unavailable",
                    if finish == DeliveryFinish::Requeued {
                        "Analysis storage was unavailable. The job will retry from its saved stages."
                    } else {
                        "Analysis storage was unavailable when the job exhausted its retries."
                    },
                )
                .await;
            }
            finish
        }
        WorkerOutcome::Complete { result_ref } => {
            let finish = job_dispatch::finish_delivery(
                repo.db(),
                &lease,
                DeliveryOutcome::Complete { result_ref },
                Utc::now(),
            )
            .await?;
            if finish == DeliveryFinish::Completed {
                crate::setup_jobs::record_job_event(
                    repo,
                    &lease.task,
                    Severity::Info,
                    "task.completed",
                    format!("Completed {}", jobs::job_title(&lease.task.operation)),
                )
                .await;
            }
            finish
        }
        WorkerOutcome::Failed { reason } => {
            let finish = job_dispatch::finish_delivery(
                repo.db(),
                &lease,
                DeliveryOutcome::Failed { reason },
                Utc::now(),
            )
            .await?;
            if finish == DeliveryFinish::Failed {
                crate::setup_jobs::record_job_event(
                    repo,
                    &lease.task,
                    Severity::Error,
                    "task.failed",
                    format!(
                        "Failed {}: {}",
                        jobs::job_title(&lease.task.operation),
                        reason
                    ),
                )
                .await;
            }
            finish
        }
        WorkerOutcome::RetrySeedPressure { reason } => {
            let now = Utc::now();
            let event = pressure_event.unwrap_or(crate::setup_jobs::PressureEvent {
                observed_at_ms: now.timestamp_millis(),
                committed_new_rows: false,
            });
            let outcome = match pressure_retry(previous_pressure, event, now.timestamp_millis()) {
                PressureRetry::After { delay_secs, streak } => DeliveryOutcome::PressureRetry {
                    reason,
                    delay_secs,
                    streak,
                },
                PressureRetry::TimedOut => DeliveryOutcome::Failed {
                    reason: "setup_worker_pressure_timeout",
                },
            };
            let finish = job_dispatch::finish_delivery(repo.db(), &lease, outcome, now).await?;
            if finish == DeliveryFinish::Failed {
                crate::setup_jobs::record_job_event(
                    repo,
                    &lease.task,
                    Severity::Error,
                    "task.failed",
                    format!(
                        "Failed {}: setup_worker_pressure_timeout",
                        jobs::job_title(&lease.task.operation)
                    ),
                )
                .await;
            }
            finish
        }
        WorkerOutcome::Relinquish { reason } => {
            let finish = job_dispatch::finish_delivery(
                repo.db(),
                &lease,
                DeliveryOutcome::Relinquish { reason },
                Utc::now(),
            )
            .await?;
            if finish == DeliveryFinish::Relinquished {
                relinquished.fetch_add(1, Ordering::AcqRel);
                crate::setup_jobs::record_job_event(
                    repo,
                    &lease.task,
                    Severity::Info,
                    "task.relinquished",
                    format!(
                        "Relinquished {} on worker shutdown",
                        jobs::job_title(&lease.task.operation)
                    ),
                )
                .await;
            }
            finish
        }
        WorkerOutcome::Stale => {
            if lease.task.pool != setup_jobs::SEED_POOL {
                crate::setup_jobs::record_job_event(
                    repo,
                    &lease.task,
                    Severity::Warn,
                    "task.lease_lost",
                    format!(
                        "Stopped {}: worker lease expired or job cancelled",
                        jobs::job_title(&lease.task.operation)
                    ),
                )
                .await;
            }
            received.settle(Disposition::Ack).await?;
            return Ok(());
        }
    };
    received
        .settle(match finish {
            DeliveryFinish::Failed => Disposition::DeadLetter,
            DeliveryFinish::Relinquished => Disposition::Requeue,
            _ => Disposition::Ack,
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod pressure_retry_tests {
    use super::*;
    use crate::setup_jobs::PressureEvent;

    fn event(secs: i64, committed_new_rows: bool) -> PressureEvent {
        PressureEvent {
            observed_at_ms: secs * 1000,
            committed_new_rows,
        }
    }

    fn attempt(outcome: &str, age_secs: i64, ran_secs: i64) -> job_dispatch::AttemptSummary {
        job_dispatch::AttemptSummary {
            number: 0,
            outcome: outcome.into(),
            error_message: "setup_worker_memory_pressure".into(),
            age_ms: age_secs * 1000,
            duration_ms: ran_secs * 1000,
            finished_age_ms: (!outcome.is_empty()).then_some((age_secs - ran_secs) * 1000),
            pressure_since_ms: None,
            pressure_retry_count: None,
        }
    }

    fn scheduled(outcome: PressureRetry, expected_delay: i64) -> PressureStreak {
        let PressureRetry::After { delay_secs, streak } = outcome else {
            panic!("expected a pressure retry");
        };
        assert_eq!(delay_secs, expected_delay);
        streak
    }

    #[test]
    fn late_first_pressure_still_allows_the_normal_second_retry() {
        let first = 29 * 60;
        let second = first + 60 + 5;
        let streak = scheduled(pressure_retry(None, event(first, true), first * 1000), 60);
        assert_eq!(streak.since_ms, first * 1000);
        let stored = job_dispatch::AttemptSummary {
            pressure_since_ms: Some(streak.since_ms),
            pressure_retry_count: Some(streak.retries),
            ..attempt("retry_scheduled", second, first)
        };
        let prior = previous_pressure_streak(&[attempt("", 5, 0), stored], second * 1000);
        assert_eq!(prior, Some(streak));
        let streak = scheduled(
            pressure_retry(prior, event(second, false), second * 1000),
            120,
        );
        assert_eq!(streak.since_ms, first * 1000);
        assert_eq!(streak.retries, 2);
    }

    #[test]
    fn pressure_retries_back_off_to_five_minutes_and_stop_after_thirty() {
        let mut streak = None;
        let mut now = 0;
        for delay in [60, 120, 240, 300, 300, 300] {
            streak = Some(scheduled(
                pressure_retry(streak, event(now, false), now * 1000),
                delay,
            ));
            now += delay;
        }
        let last_second = 30 * 60 - 1;
        scheduled(
            pressure_retry(streak, event(last_second, false), last_second * 1000),
            1,
        );
        assert_eq!(
            pressure_retry(streak, event(30 * 60, false), 30 * 60 * 1000),
            PressureRetry::TimedOut,
        );
    }

    #[test]
    fn committed_rows_restart_the_pressure_streak_even_during_a_short_attempt() {
        let now = 40 * 60;
        let prior = Some(PressureStreak {
            since_ms: 0,
            retries: 5,
        });
        assert_eq!(
            pressure_retry(prior, event(now, false), now * 1000),
            PressureRetry::TimedOut,
        );
        let streak = scheduled(pressure_retry(prior, event(now, true), now * 1000), 60);
        assert_eq!(streak.since_ms, now * 1000);
        assert_eq!(streak.retries, 1);
    }

    #[test]
    fn legacy_pressure_history_counts_finishes_and_stops_at_interruptions() {
        let now = 29 * 60 + 65;
        let legacy = attempt("retry_scheduled", now, 29 * 60);
        let current = attempt("", 5, 0);
        let non_pressure = job_dispatch::AttemptSummary {
            error_message: "native_domain_operation_failed".into(),
            ..attempt("retry_scheduled", 45 * 60, 60)
        };
        for boundary in [
            attempt("lease_expired", 45 * 60, 60),
            attempt("relinquished", 45 * 60, 60),
            attempt("cancelled", 45 * 60, 60),
            non_pressure,
        ] {
            let attempts = [current.clone(), legacy.clone(), boundary, legacy.clone()];
            let prior = previous_pressure_streak(&attempts, now * 1000);
            let streak = scheduled(pressure_retry(prior, event(now, false), now * 1000), 120);
            assert_eq!(streak.since_ms, 29 * 60 * 1000);
            assert_eq!(streak.retries, 2);
        }
        assert_eq!(
            previous_pressure_streak(
                &[current, attempt("lease_expired", 60, 30), legacy],
                now * 1000
            ),
            None,
        );
    }
}

#[cfg(test)]
mod adaptive_backoff_tests {
    use super::*;

    #[test]
    fn embedded_index_backoff_scales_to_3s_cap_and_resets_immediately_on_work() {
        let mut backoff = AdaptiveBackoff::new(INDEX_ACTIVE_EMBEDDED, INDEX_IDLE_MAX);
        assert_eq!(backoff.delay(), Duration::from_millis(250));
        assert_eq!(backoff.record(true), Duration::from_millis(250));
        assert_eq!(backoff.record(false), Duration::from_millis(500));
        assert_eq!(backoff.record(false), Duration::from_secs(1));
        assert_eq!(backoff.record(false), Duration::from_secs(2));
        assert_eq!(backoff.record(false), Duration::from_secs(3));
        assert_eq!(backoff.record(false), Duration::from_secs(3));
        assert_eq!(backoff.record(true), Duration::from_millis(250));
        assert_eq!(backoff.delay(), Duration::from_millis(250));
    }

    #[test]
    fn distributed_index_and_relay_backoffs_respect_active_and_max_bounds() {
        let mut distributed = AdaptiveBackoff::new(INDEX_ACTIVE_DISTRIBUTED, INDEX_IDLE_MAX);
        assert_eq!(distributed.delay(), Duration::from_secs(1));
        assert_eq!(distributed.record(false), Duration::from_secs(2));
        assert_eq!(distributed.record(false), Duration::from_secs(3));
        assert_eq!(distributed.record(false), Duration::from_secs(3));
        assert_eq!(distributed.record(true), Duration::from_secs(1));

        let mut relay = AdaptiveBackoff::new(RELAY_ACTIVE_DELAY, RELAY_IDLE_MAX);
        assert_eq!(relay.delay(), Duration::from_millis(500));
        assert_eq!(relay.record(false), Duration::from_secs(1));
        assert_eq!(relay.record(false), Duration::from_secs(1));
        assert_eq!(relay.record(true), Duration::from_millis(500));
    }
}

#[cfg(all(test, feature = "embedded"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn index_work_pending_tracks_outbox_rebuild_seed_and_cooldown_state() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = Repository::connect(
            &argos_osint_core::storage::open::Target::Embedded {
                path: dir.path().join("store"),
            },
            "native_worker",
            "index_pending",
        )
        .await
        .expect("embedded repo");

        repo.db()
            .query(
                "UPSERT actor_search_control:catalog SET next_sequence=0, acknowledged_sequence=0,
                 pending_json='', backfill_complete=true, blocked=false,
                 retry_at=<datetime>'1970-01-01T00:00:00Z' RETURN NONE;",
            )
            .await
            .expect("init control")
            .check()
            .expect("check init control");
        assert!(!index_work_pending(&repo).await);

        // Pending outbox events keep fast 250ms cadence unless blocked or cooling down.
        repo.db()
            .query("UPDATE actor_search_control:catalog SET next_sequence=3 RETURN NONE;")
            .await
            .unwrap()
            .check()
            .unwrap();
        assert!(index_work_pending(&repo).await);

        repo.db()
            .query("UPDATE actor_search_control:catalog SET blocked=true RETURN NONE;")
            .await
            .unwrap()
            .check()
            .unwrap();
        assert!(!index_work_pending(&repo).await);

        repo.db()
            .query(
                "UPDATE actor_search_control:catalog SET blocked=false, next_sequence=0 RETURN NONE;",
            )
            .await
            .unwrap()
            .check()
            .unwrap();
        assert!(!index_work_pending(&repo).await);

        // Active rebuild keeps 250ms cadence until inactive or completed.
        repo.db()
            .query(
                "UPSERT actor_search_rebuild:catalog SET job_id='j1', original_job_id='j1',
                 request_id='r1', phase='scanning', reason_code='' RETURN NONE;",
            )
            .await
            .unwrap()
            .check()
            .unwrap();
        assert!(index_work_pending(&repo).await);

        repo.db()
            .query("UPDATE actor_search_rebuild:catalog SET reason_code='reindex_job_not_active' RETURN NONE;")
            .await
            .unwrap()
            .check()
            .unwrap();
        assert!(!index_work_pending(&repo).await);

        repo.db()
            .query("UPDATE actor_search_rebuild:catalog SET phase='completed', reason_code='' RETURN NONE;")
            .await
            .unwrap()
            .check()
            .unwrap();
        assert!(!index_work_pending(&repo).await);

        // Active running seed keeps 250ms cadence; completed seed returns to idle backoff.
        repo.db()
            .query(
                "UPSERT brain_actor_seed:catalog SET status='running', fingerprint='fp',
                 processed=1, total=10, owner='seed', lease_until='2099-01-01T00:00:00Z',
                 updated_at='2026-01-01T00:00:00Z' RETURN NONE;",
            )
            .await
            .unwrap()
            .check()
            .unwrap();
        assert!(index_work_pending(&repo).await);

        repo.db()
            .query("UPDATE brain_actor_seed:catalog SET status='complete' RETURN NONE;")
            .await
            .unwrap()
            .check()
            .unwrap();
        assert!(!index_work_pending(&repo).await);
    }

    #[tokio::test]
    async fn embedded_index_tick_yields_to_shutdown_before_the_write_returns() {
        let (stop, mut stopping) = watch::channel(false);
        let (started, writing) = tokio::sync::oneshot::channel();
        let write = async {
            started.send(()).expect("report that the write started");
            std::future::pending::<()>().await;
        };
        let signal = async {
            writing.await.expect("wait for the in-flight write");
            stop.send(true).expect("signal shutdown");
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(index_tick_until_stop(&mut stopping, write), signal)
        })
        .await
        .expect("an in-flight index tick must yield to Embedded shutdown");
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn relinquish_on_shutdown_preserves_retry_budget_and_resumes_same_job_id() {
        check_reindex_worker_shutdown(true).await;
    }

    #[tokio::test]
    async fn distributed_shutdown_requeues_reindex_under_the_same_job_id() {
        check_reindex_worker_shutdown(false).await;
    }

    // Exercise the worker's transport-specific shutdown policy using isolated
    // local storage and queue; the public HTTP contract is tested separately.
    async fn check_reindex_worker_shutdown(embedded: bool) {
        let _lifecycle_guard = crate::tests::EMBEDDED_LIFECYCLE_TEST_LOCK.lock().await;
        use argos_osint_core::storage::bootstrap;
        use argos_osint_core::storage::connect_registry;
        use argos_osint_core::storage::connect_registry::RegistryAuthority;
        use argos_osint_core::storage::open::Target;
        use argos_osint_core::storage::server;
        use argos_osint_core::storage::tx;
        use fleetworks_contracts::actor_index::ActorIndexLimits;
        use fleetworks_contracts::connect::RegistrationEnsureRequest;
        use fleetworks_contracts::context::JobOrigin;
        use fleetworks_contracts::context::MutationContext;
        use fleetworks_contracts::context::OriginSource;
        use fleetworks_contracts::readiness::MaintenanceRequest;
        use fleetworks_jobs::queue::Queue;
        use fleetworks_search_index::config::LocalEngineConfig;
        use fleetworks_search_index::engine::Engine;
        use fleetworks_search_index::pressure::Meter;
        use fleetworks_search_index::service::EngineSlot;
        use fleetworks_search_index::service::SearchService;

        let dir = tempfile::tempdir().expect("tempdir");
        let base = dir.path().canonicalize().expect("canonical tempdir");
        let repo = Repository::connect(
            &Target::Embedded {
                path: base.join("surreal"),
            },
            server::NS,
            server::DB,
        )
        .await
        .expect("embedded repo");
        bootstrap::ensure_network_identity(repo.db())
            .await
            .expect("network identity");
        connect_registry::initialize_control(repo.db())
            .await
            .expect("control init");

        let deployment = connect_registry::deployment_state(&repo)
            .await
            .expect("deployment state");
        let queue_handle = Arc::new(Queue::open(base.join("jobs")).await.expect("open queue"));
        let store = DatasetStore::open(base.join("staged-datasets")).expect("dataset store");

        for pool in [
            job_dispatch::ATLAS_POOL,
            manual::TOOLS_POOL,
            setup_jobs::SEED_POOL,
            setup_jobs::TRAIN_POOL,
            setup_jobs::REINDEX_POOL,
            classifier_activation::POOL,
        ] {
            job_dispatch::ensure_queue_transport(repo.db(), pool)
                .await
                .expect("transport");
            job_dispatch::enable_pool(repo.db(), pool)
                .await
                .expect("enable pool");
        }
        setup_jobs::enable_operation(repo.db(), MaintenanceOperation::ReindexActors, true)
            .await
            .expect("enable reindex");

        let authority = RegistryAuthority::new("local-ipc-test", "cred-1", "epoch-1")
            .expect("registry authority");
        let ensured = connect_registry::ensure(
            &repo,
            &authority,
            &RegistrationEnsureRequest::new(
                "reg-relinquish-1".into(),
                None,
                "install-relinquish-1".into(),
            ),
        )
        .await
        .expect("registration");
        let context = connect_registry::registration_context(
            &repo,
            &authority,
            &ensured.receipt.registration_id,
            ensured.receipt.revision,
        )
        .await
        .expect("context");
        let request =
            MaintenanceRequest::for_reindex("reindex-req-1".into(), MutationContext::new(&context))
                .expect("reindex request");
        let origin = JobOrigin::new(
            &context,
            OriginSource::Native,
            "reindex-req-1".into(),
            Utc::now().to_rfc3339(),
            ensured.receipt.revision,
            Vec::new(),
        );
        let receipt = tx::run_tx(repo.db(), tx::RetryPolicy::default(), |transaction| {
            let (authority, context, origin, request) = (&authority, &context, &origin, &request);
            async move {
                setup_jobs::admit_in(
                    &transaction,
                    authority,
                    context,
                    origin,
                    MaintenanceOperation::ReindexActors,
                    request,
                )
                .await
            }
        })
        .await
        .expect("admit reindex")
        .value;

        let search_dir = base.join("search");
        std::fs::create_dir_all(&search_dir).expect("search dir");
        // Other unit tests in the shared `argos-api-host` binary keep embedded RocksDB/Tantivy/model
        // allocations resident; give this lease-relinquishment test headroom above harness RSS.
        let limits = ActorIndexLimits {
            memory_resume_bytes: 2 * 1024 * 1024 * 1024,
            memory_pause_bytes: 4 * 1024 * 1024 * 1024,
            ..Default::default()
        };
        let engine_config = LocalEngineConfig::for_identity(
            search_dir,
            deployment.deployment_id.clone(),
            "source-epoch-1".into(),
            limits.clone(),
        )
        .expect("engine config");

        // Run 1: SearchService runs with a pressure-paused Meter so ReindexActors claims and
        // waits cleanly until shutdown arrives, exercising clean lease relinquishment without
        // triggering error deferral.
        let engine1 = Engine::open(engine_config.engine.clone()).expect("open tantivy engine 1");
        let paused_meter = Arc::new(
            Meter::new(engine_config.engine.directory.clone(), limits).expect("paused meter"),
        );
        paused_meter
            .record_query(Duration::from_secs(10))
            .expect("record slow query pressure");
        let unready_search = Arc::new(
            SearchService::new(
                engine_config.clone(),
                Arc::new(EngineSlot::new(Some(Arc::new(engine1)))),
                "index_recovering",
            )
            .expect("unready search service")
            .with_meter(paused_meter),
        );
        let (stop1_tx, stop1_rx) = tokio::sync::oneshot::channel::<()>();
        let worker1 = tokio::spawn(run_with_config(
            repo.clone(),
            base.clone(),
            LocalWorkerConfig {
                broker: Client::local(Arc::clone(&queue_handle), "fleetworks.native".into()),
                store: store.clone(),
                index: Some(
                    ActorIndexWorker::local(unready_search, "index-owner-1".into())
                        .expect("local index worker"),
                ),
                relinquish_on_shutdown: embedded,
            },
            async move {
                let _ = stop1_rx.await;
            },
        ));

        // Wait until the ReindexActors task is actively running before triggering shutdown.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let initial_max_attempts: i64 = loop {
            let mut resp = repo
                .db()
                .query(
                    "SELECT VALUE state FROM ONLY task WHERE job = type::record('job', $job);
                     SELECT VALUE max_attempts FROM ONLY task WHERE job = type::record('job', $job);",
                )
                .bind(("job", receipt.job_id.clone()))
                .await
                .expect("query task")
                .check()
                .expect("check task");
            let state: Option<String> = resp.take(0).expect("take state");
            let max_attempts: Option<i64> = resp.take(1).expect("take max_attempts");
            if state.as_deref() == Some("running") {
                if let Some(max_attempts) = max_attempts {
                    break max_attempts;
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for task to start running"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        };

        let _ = stop1_tx.send(());
        let relinquished_count = worker1.await.expect("join worker1").expect("worker1 ok");
        assert_eq!(relinquished_count, 1);

        let mut check_resp = repo
            .db()
            .query(
                "SELECT VALUE state FROM ONLY task WHERE job = type::record('job', $job);
                 SELECT VALUE max_attempts FROM ONLY task WHERE job = type::record('job', $job);
                 SELECT VALUE outcome FROM attempt WHERE root = type::record('job', $job);",
            )
            .bind(("job", receipt.job_id.clone()))
            .await
            .expect("inspect relinquished task")
            .check()
            .expect("check relinquished");
        assert_eq!(
            check_resp
                .take::<Option<String>>(0)
                .expect("state")
                .as_deref(),
            Some("queued")
        );
        assert_eq!(
            check_resp.take::<Option<i64>>(1).expect("max_attempts"),
            Some(initial_max_attempts + 1)
        );
        let outcomes: Vec<String> = check_resp.take(2).expect("outcomes");
        assert_eq!(outcomes, vec!["relinquished".to_owned()]);

        // Run 2: restart with a live Tantivy Engine against the exact same stores and finish.
        let engine = Engine::open(engine_config.engine.clone()).expect("open tantivy engine");
        let ready_search = Arc::new(
            SearchService::new(
                engine_config,
                Arc::new(EngineSlot::new(Some(Arc::new(engine)))),
                "index_recovering",
            )
            .expect("ready search service"),
        );
        let (stop2_tx, stop2_rx) = tokio::sync::oneshot::channel::<()>();
        let worker2 = tokio::spawn(run_with_config(
            repo.clone(),
            base,
            LocalWorkerConfig {
                broker: Client::local(queue_handle, "fleetworks.native".into()),
                store,
                index: Some(
                    ActorIndexWorker::local(ready_search, "index-owner-2".into())
                        .expect("local index worker 2"),
                ),
                relinquish_on_shutdown: embedded,
            },
            async move {
                let _ = stop2_rx.await;
            },
        ));

        let complete_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let mut resp = repo
                .db()
                .query("SELECT VALUE state FROM ONLY type::record('job', $job)")
                .bind(("job", receipt.job_id.clone()))
                .await
                .expect("query job")
                .check()
                .expect("check job");
            if resp.take::<Option<String>>(0).expect("state").as_deref() == Some("completed") {
                break;
            }
            assert!(
                tokio::time::Instant::now() < complete_deadline,
                "timed out waiting for resumed job to complete"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let _ = stop2_tx.send(());
        let _ = worker2.await.expect("join worker2").expect("worker2 ok");

        let mut count_resp = repo
            .db()
            .query("RETURN count(SELECT VALUE id FROM job);")
            .await
            .expect("count jobs")
            .check()
            .expect("check count");
        assert_eq!(count_resp.take::<Option<i64>>(0).expect("count"), Some(1));
    }
}
