//! Dedicated durable Jobs consumer for the Embedded Assistant.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::future::poll_fn;
use std::future::Future;
use std::time::Duration;

use anyhow::{anyhow, Result};
use argos_osint_api::inbox_qa::decision;
use argos_osint_api::inbox_qa::validated_summary_finding;
use argos_osint_api::inbox_qa::CancellationToken;
use argos_osint_api::inbox_qa::QaRuntimeAvailability;
use argos_osint_core::storage::inbox_qa::StartedTurn;
use argos_osint_core::storage::inbox_qa::{self as store, FrozenEvidence, POOL};
use argos_osint_core::storage::job_dispatch::{
    self, DeliveryClaim, DeliveryFinish, DeliveryLease, DeliveryOutcome, Envelope,
};
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::tx::TxError;
use chrono::Utc;
use fleetworks_contracts::chat::QaEvidenceProvenance;
use fleetworks_contracts::chat::QaGeneratorPreference;
use fleetworks_contracts::chat::QaInferenceIdentity;
use fleetworks_contracts::chat::QaModelTarget;
use fleetworks_contracts::chat::QaReplyProducer;
use fleetworks_contracts::chat::QaThreadScope;
use fleetworks_contracts::chat::QaTurnModelReceipt;
use fleetworks_contracts::chat::{
    QaAvailabilityReason, QaFinding, QaStartupStage, QaTurnLimitation, QaTurnState,
};
use fleetworks_contracts::qa_worker::{
    valid_uncited_reply, verified_operational_sources, QaContextUsage, QaDialogueKind,
    QaWorkerEvent, QaWorkerOutcome, QaWorkerSequence,
};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio::time::{timeout, timeout_at, Instant};

use crate::qa_worker::{QaWorkerSupervisor, TURN_LIMIT as WORKER_TURN_LIMIT};
use crate::queue_client::{Client, Disposition, Received};

const DELIVERY_SECS: i64 = 12;
const POLL: Duration = Duration::from_millis(250);
const CHECK: Duration = Duration::from_secs(2);
const AUTH_TIMEOUT: Duration = Duration::from_secs(2);
// The supervisor separately bounds pack verification and the model readiness handshake.
const WARM_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const STOP_TIMEOUT: Duration = Duration::from_secs(8);
const TURN_TIMEOUT: Duration = Duration::from_secs(30);
const OPERATIONAL_COMMIT_RESERVE_MS: i64 = 500;
// A timer can become ready during hosted-runner scheduling jitter before the IPC
// reader publishes a frame. Keep this bounded well inside the independent reserve.
const WORKER_CUTOFF_GRACE: Duration = Duration::from_millis(50);
const WORKER_EVENT_BUFFER: usize = 4;
const WARM_RETRY: Duration = Duration::from_secs(10);

struct Executor {
    repo: Repository,
    broker: Client,
    /// Shared with BBK Auto pilot, which only uses the isolated choice command.
    model: std::sync::Arc<QaWorkerSupervisor>,
    owner: String,
    placement: String,
    availability: Option<QaRuntimeAvailability>,
    history_available: bool,
    replica_lease: ReplicaLease,
    resident_generation: Option<i64>,
}

#[derive(Default)]
enum ReplicaLease {
    #[default]
    Unclaimed,
    Claimed,
    Reaped,
}

enum ReplicaRenewal {
    Confirmed(Instant),
    Denied,
    Unconfirmed,
}

#[derive(Debug, Eq, PartialEq)]
enum IdleHeartbeat {
    Ready,
    Retry,
    Reap,
}

struct ResidentPermit {
    generation: i64,
    confirmed_until: Instant,
    next_check: Instant,
}

impl ResidentPermit {
    fn new(generation: i64, confirmed_until: Instant) -> Self {
        Self {
            generation,
            confirmed_until,
            next_check: Instant::now(),
        }
    }

    fn require_renewal(&mut self) {
        self.next_check = Instant::now();
    }

    fn idle_renewal(&mut self, renewal: ReplicaRenewal) -> IdleHeartbeat {
        let now = Instant::now();
        if now >= self.confirmed_until {
            return IdleHeartbeat::Reap;
        }
        match renewal {
            ReplicaRenewal::Confirmed(until) => {
                self.confirmed_until = until;
                self.next_check = now + CHECK;
                IdleHeartbeat::Ready
            }
            ReplicaRenewal::Unconfirmed => {
                self.require_renewal();
                IdleHeartbeat::Retry
            }
            ReplicaRenewal::Denied => IdleHeartbeat::Reap,
        }
    }
}

fn operation_deadline(permit: Option<&ResidentPermit>, limit: Duration) -> Instant {
    let until = Instant::now() + limit;
    permit.map_or(until, |permit| until.min(permit.confirmed_until))
}

impl ReplicaLease {
    async fn release(
        &mut self,
        shutdown: impl Future<Output = Result<()>>,
        forget: impl Future<Output = Result<(), TxError>>,
    ) {
        if matches!(self, Self::Claimed) {
            if !matches!(timeout(STOP_TIMEOUT, shutdown).await, Ok(Ok(()))) {
                tracing::warn!(
                    qa_replica_stage = "reap_confirmation",
                    "Inbox QA model reap is unconfirmed"
                );
                return;
            }
            *self = Self::Reaped;
        }
        if matches!(self, Self::Reaped) {
            if matches!(timeout(AUTH_TIMEOUT, forget).await, Ok(Ok(()))) {
                *self = Self::Unclaimed;
            } else {
                tracing::warn!(
                    qa_replica_stage = "reap_record",
                    "Inbox QA reap confirmation could not be recorded"
                );
            }
        }
    }
}

pub(crate) async fn run(
    repo: Repository,
    broker: Client,
    model: std::sync::Arc<QaWorkerSupervisor>,
    placement: String,
    availability: Option<QaRuntimeAvailability>,
    history_available: bool,
    signal: impl Future<Output = ()>,
) -> Result<()> {
    let mut executor = Executor {
        repo,
        broker,
        model,
        owner: format!("assistant-qa-{}", argos_osint_core::store::new_id()),
        placement,
        availability,
        history_available,
        replica_lease: ReplicaLease::default(),
        resident_generation: None,
    };
    let stop = CancellationToken::new();
    let result = {
        let session = executor.serve(&stop);
        tokio::pin!(session, signal);
        tokio::select! {
            result = &mut session => result,
            () = &mut signal => {
                stop.cancel();
                session.await
            }
        }
    };
    executor.unload().await;
    result
}

impl Executor {
    async fn serve(&mut self, stop: &CancellationToken) -> Result<()> {
        let mut loaded: Option<ResidentPermit> = None;
        let mut observed_generation = None;
        let mut next_warm = Instant::now();
        let mut next_recovery = Instant::now();
        let mut next_cleanup = Instant::now();
        let mut initialized = false;
        let mut next_store_notice = Instant::now();
        let mut next_queue_notice = Instant::now();
        while !stop.is_cancelled() {
            if loaded
                .as_ref()
                .is_some_and(|permit| Instant::now() >= permit.confirmed_until)
            {
                tracing::info!(
                    qa_replica_stage = "heartbeat_lease_expired",
                    "Inbox QA replica's last confirmed permit expired"
                );
                self.unload().await;
                loaded = None;
                next_warm = Instant::now() + WARM_RETRY;
                continue;
            }
            if loaded.is_none() && !matches!(self.replica_lease, ReplicaLease::Unclaimed) {
                // Retry unfinished shutdown or record removal before warming another worker.
                self.unload().await;
                if !matches!(self.replica_lease, ReplicaLease::Unclaimed) {
                    self.pause(stop, None).await;
                    continue;
                }
            }
            let setting_deadline = operation_deadline(loaded.as_ref(), AUTH_TIMEOUT);
            let setting = match timeout_at(setting_deadline, store::setting(&self.repo)).await {
                Ok(Ok(setting)) => setting,
                _ => {
                    if Instant::now() >= next_store_notice {
                        next_store_notice = Instant::now() + WARM_RETRY;
                        tracing::warn!(
                            qa_replica_stage = "settings_read",
                            "Inbox QA settings unavailable"
                        );
                    }
                    if let Some(permit) = &mut loaded {
                        // Park the resident model. Dispatch resumes only after settings and a beat.
                        permit.require_renewal();
                    }
                    self.pause(stop, loaded.as_ref()).await;
                    continue;
                }
            };
            if observed_generation != Some(setting.generation) {
                observed_generation = Some(setting.generation);
                next_warm = Instant::now();
            }
            if loaded
                .as_ref()
                .is_some_and(|permit| !setting.enabled || setting.generation != permit.generation)
            {
                self.unload().await;
                loaded = None;
                next_warm = Instant::now();
            }
            if Instant::now() >= next_cleanup {
                next_cleanup = Instant::now() + Duration::from_secs(15);
                let deadline = operation_deadline(loaded.as_ref(), AUTH_TIMEOUT);
                let _ = timeout_at(deadline, store::cleanup(&self.repo)).await;
            }
            if setting.enabled && !initialized {
                let initialize = async {
                    job_dispatch::ensure_queue_transport(self.repo.db(), POOL)
                        .await
                        .map_err(|_| "queue_transport")?;
                    job_dispatch::enable_pool(self.repo.db(), POOL)
                        .await
                        .map_err(|_| "queue_pool")
                };
                let failure = match timeout(AUTH_TIMEOUT, initialize).await {
                    Ok(Ok(())) => None,
                    Ok(Err(stage)) => Some(stage),
                    Err(_) => Some("queue_setup_timeout"),
                };
                if let Some(stage) = failure {
                    if Instant::now() >= next_queue_notice {
                        next_queue_notice = Instant::now() + WARM_RETRY;
                        tracing::warn!(
                            qa_queue_stage = stage,
                            "Inbox QA queue initialization failed"
                        );
                    }
                    self.pause(stop, None).await;
                    continue;
                }
                initialized = true;
            }
            if setting.enabled
                && loaded.is_none()
                && matches!(self.replica_lease, ReplicaLease::Unclaimed)
                && Instant::now() >= next_warm
            {
                next_warm = Instant::now() + WARM_RETRY;
                let claim = timeout(
                    AUTH_TIMEOUT,
                    store::claim_replica(
                        &self.repo,
                        &self.placement,
                        &self.owner,
                        setting.generation,
                    ),
                )
                .await;
                match claim {
                    Ok(Ok(store::ReplicaClaim::Warm)) => {
                        self.replica_lease = ReplicaLease::Claimed;
                        if let Some(confirmed_until) = self
                            .warm(setting.generation, setting.generator_preference, stop)
                            .await
                        {
                            loaded = Some(ResidentPermit::new(setting.generation, confirmed_until));
                            self.resident_generation = Some(setting.generation);
                            self.record_availability(setting.generation, None);
                            if let Some(availability) = &self.availability {
                                availability.record_resident(setting.generation);
                            }
                            tracing::info!(qa_replica_stage = "ready", "Inbox QA replica ready");
                        } else {
                            if let Some(availability) = &self.availability {
                                availability.clear_stage(setting.generation);
                            }
                            self.unload().await;
                        }
                    }
                    Ok(Ok(store::ReplicaClaim::ConfirmReap)) => {
                        self.replica_lease = ReplicaLease::Claimed;
                        self.unload().await;
                    }
                    Ok(Ok(store::ReplicaClaim::Wait)) => {}
                    _ => {
                        // The claim may have committed before the reply was lost. No model
                        // was opened, so only the owner-fenced record needs cleanup.
                        self.replica_lease = ReplicaLease::Reaped;
                        tracing::warn!(
                            qa_replica_stage = "replica_claim",
                            "Inbox QA replica could not claim startup"
                        );
                    }
                }
            }
            let Some(permit) = &mut loaded else {
                self.pause(stop, None).await;
                continue;
            };
            if stop.is_cancelled() || Instant::now() >= permit.confirmed_until {
                continue;
            }
            if Instant::now() >= permit.next_check {
                match self.heartbeat(permit).await {
                    IdleHeartbeat::Ready => {}
                    IdleHeartbeat::Retry => {
                        self.pause(stop, Some(permit)).await;
                        continue;
                    }
                    IdleHeartbeat::Reap => {
                        self.unload().await;
                        loaded = None;
                        next_warm = Instant::now() + WARM_RETRY;
                        continue;
                    }
                }
            }
            if stop.is_cancelled() {
                continue;
            }
            self.relay_pass(&mut next_recovery, permit).await;
            if Instant::now() >= permit.confirmed_until || stop.is_cancelled() {
                continue;
            }
            let deadline = operation_deadline(Some(permit), AUTH_TIMEOUT);
            match timeout_at(deadline, self.broker.claim(&self.owner)).await {
                Ok(Ok(Some(delivery))) => {
                    let warmth = match self.handle(delivery, permit, stop).await {
                        Ok(warmth) => warmth,
                        Err(_) => {
                            // Claim and start errors happened before the generator was used.
                            permit.require_renewal();
                            tracing::warn!(
                                qa_queue_stage = "delivery_start",
                                "Inbox QA could not start the delivery"
                            );
                            DeliveryWarmth::KeepWarm
                        }
                    };
                    if let DeliveryWarmth::Unload(reason) = warmth {
                        if let Some(reason) = reason {
                            self.record_availability(permit.generation, Some(reason));
                        } else {
                            // The worker had already started; unloading for a post-turn restart is not
                            // a startup failure. Replacement startup failures are recorded in warm().
                            record_post_turn_restart(self.availability.as_ref(), permit.generation);
                        }
                        self.unload().await;
                        loaded = None;
                        next_warm = Instant::now() + WARM_RETRY;
                    }
                }
                Ok(Ok(None)) => {}
                _ => {
                    // The replica and worker heartbeat still governs the resident model.
                    if Instant::now() >= next_queue_notice {
                        next_queue_notice = Instant::now() + WARM_RETRY;
                        tracing::warn!(
                            qa_queue_stage = "claim",
                            "Inbox QA queue claim unavailable"
                        );
                    }
                }
            }
            self.pause(stop, loaded.as_ref()).await;
        }
        Ok(())
    }

    async fn pause(&self, stop: &CancellationToken, permit: Option<&ResidentPermit>) {
        tokio::select! {
            () = stop.cancelled() => {}
            () = tokio::time::sleep_until(operation_deadline(permit, POLL)) => {}
        }
    }

    async fn warm(
        &self,
        generation: i64,
        preference: QaGeneratorPreference,
        stop: &CancellationToken,
    ) -> Option<Instant> {
        if !matches!(
            self.renew_replica(generation, false, "warm_lease", None)
                .await,
            ReplicaRenewal::Confirmed(_)
        ) {
            return None;
        }
        let selected_model = |model| {
            if let Some(availability) = &self.availability {
                availability.record_model(generation, model);
            }
        };
        let progress = |stage| {
            if let Some(availability) = &self.availability {
                availability.record_stage(generation, stage);
            }
        };
        let warm = timeout(
            WARM_TIMEOUT,
            self.model
                .warm_with_progress(preference, &selected_model, &progress),
        );
        tokio::pin!(warm);
        let mut next = Instant::now() + CHECK;
        loop {
            tokio::select! {
                () = stop.cancelled() => return None,
                result = &mut warm => {
                    match result {
                        Ok(Ok(())) => {
                            progress(QaStartupStage::Activating);
                            return match self.renew_replica(generation, true, "ready_lease", None).await {
                                ReplicaRenewal::Confirmed(until) => Some(until),
                                _ => None,
                            };
                        }
                        Ok(Err(error)) => {
                            self.record_availability(generation, Some(crate::qa_worker::availability_reason(&error)));
                            tracing::warn!(qa_replica_stage = "warm_model", "Inbox QA model did not warm");
                        }
                        Err(_) => {
                            self.record_availability(generation, Some(QaAvailabilityReason::WorkerStartFailed));
                            tracing::warn!(qa_replica_stage = "warm_timeout", "Inbox QA model did not warm within its budget");
                        }
                    }
                    return None;
                }
                () = tokio::time::sleep_until(next) => {
                    if !matches!(
                        self.renew_replica(generation, false, "warm_lease", None).await,
                        ReplicaRenewal::Confirmed(_)
                    ) {
                        return None;
                    }
                    next = Instant::now() + CHECK;
                }
            }
        }
    }

    fn record_availability(&self, generation: i64, reason: Option<QaAvailabilityReason>) {
        if let Some(availability) = &self.availability {
            availability.record(generation, reason);
        }
    }

    async fn renew_replica(
        &self,
        generation: i64,
        ready: bool,
        stage: &'static str,
        permit: Option<&ResidentPermit>,
    ) -> ReplicaRenewal {
        // The datastore starts its 12 seconds after this attempt begins. Count
        // from the local start to keep a conservative deadline if its next reply is lost.
        let started = Instant::now();
        let deadline = operation_deadline(permit, AUTH_TIMEOUT);
        if started >= deadline {
            return ReplicaRenewal::Unconfirmed;
        }
        let result = timeout_at(
            deadline,
            store::beat(&self.repo, &self.placement, &self.owner, generation, ready),
        )
        .await;
        match result {
            Ok(Ok(true)) => ReplicaRenewal::Confirmed(started + store::REPLICA_LEASE),
            Ok(Ok(false)) => {
                tracing::info!(qa_replica_stage = stage, "Inbox QA replica permit ended");
                ReplicaRenewal::Denied
            }
            _ => {
                tracing::warn!(
                    qa_replica_stage = stage,
                    "Inbox QA replica permit could not be renewed"
                );
                ReplicaRenewal::Unconfirmed
            }
        }
    }

    async fn heartbeat(&self, permit: &mut ResidentPermit) -> IdleHeartbeat {
        // Refresh the datastore permit before touching the independently supervised model.
        let renewal = self
            .renew_replica(permit.generation, true, "heartbeat_lease", Some(permit))
            .await;
        let authority = permit.idle_renewal(renewal);
        if authority != IdleHeartbeat::Ready {
            return authority;
        }
        let reason = match timeout(AUTH_TIMEOUT, self.model.check_ready()).await {
            Ok(Ok(())) => return IdleHeartbeat::Ready,
            Ok(Err(error)) => crate::qa_worker::availability_reason(&error),
            Err(_) => QaAvailabilityReason::WorkerStartFailed,
        };
        self.record_availability(permit.generation, Some(reason));
        tracing::warn!(
            qa_replica_stage = "heartbeat_model",
            "Inbox QA model heartbeat failed"
        );
        IdleHeartbeat::Reap
    }

    async fn unload(&mut self) {
        self.replica_lease
            .release(
                self.model.shutdown(),
                store::forget_replica(&self.repo, &self.placement, &self.owner),
            )
            .await;
        if matches!(self.replica_lease, ReplicaLease::Claimed) {
            return;
        }
        if let Some((generation, availability)) = self
            .resident_generation
            .take()
            .zip(self.availability.as_ref())
        {
            availability.record_unloaded(generation);
        }
    }

    /// Publish on every idle pass so the next claim takes a turn admitted during
    /// the last pause. Its evidence budget then loses at most one POLL to
    /// queueing. Lease recovery and the warning keep the CHECK cadence.
    async fn relay_pass(&self, next_recovery: &mut Instant, permit: &ResidentPermit) {
        let recover = Instant::now() >= *next_recovery;
        if recover {
            *next_recovery = Instant::now() + CHECK;
        }
        let deadline = operation_deadline(Some(permit), AUTH_TIMEOUT);
        let relayed = timeout_at(deadline, self.relay(recover)).await;
        if recover && !matches!(relayed, Ok(Ok(()))) {
            tracing::warn!(
                qa_queue_stage = "relay",
                "Inbox QA wake-up relay unavailable"
            );
        }
    }

    async fn relay(&self, recover: bool) -> Result<()> {
        let now = Utc::now();
        if recover {
            job_dispatch::recover_expired(self.repo.db(), POOL, now).await?;
        }
        if let Some(claim) =
            job_dispatch::claim_ready(self.repo.db(), POOL, &self.owner, now).await?
        {
            let envelope = &claim.envelope;
            let identity = serde_json::to_vec(&(
                &envelope.workspace_generation,
                &envelope.task_id,
                envelope.revision,
            ))?;
            let message_id = format!("{:x}", Sha256::digest(identity));
            self.broker
                .publish(message_id, serde_json::to_vec(envelope)?)
                .await?;
            job_dispatch::mark_published(self.repo.db(), &claim, Utc::now()).await?;
        }
        Ok(())
    }

    async fn handle(
        &self,
        delivery: Received,
        permit: &mut ResidentPermit,
        stop: &CancellationToken,
    ) -> Result<DeliveryWarmth> {
        let envelope = match Envelope::decode(delivery.payload()) {
            Ok(envelope) if envelope.pool == POOL => envelope,
            _ => {
                delivery.settle(Disposition::DeadLetter).await?;
                return Ok(DeliveryWarmth::KeepWarm);
            }
        };
        let op_key = argos_osint_core::store::new_id();
        let claim = timeout(
            AUTH_TIMEOUT,
            job_dispatch::claim_delivery(
                self.repo.db(),
                &envelope,
                &self.owner,
                DELIVERY_SECS,
                Utc::now(),
                &op_key,
            ),
        )
        .await??;
        let lease = match claim {
            DeliveryClaim::Stale => {
                delivery.settle(Disposition::Ack).await?;
                return Ok(DeliveryWarmth::KeepWarm);
            }
            DeliveryClaim::Deferred => {
                delivery.settle(Disposition::Requeue).await?;
                return Ok(DeliveryWarmth::KeepWarm);
            }
            DeliveryClaim::Claimed(lease) => lease,
        };
        let mut turn = match timeout(AUTH_TIMEOUT, store::start(&self.repo, &lease)).await {
            Ok(Ok(Some(turn))) => turn,
            Ok(Ok(None)) => {
                tracing::debug!(
                    qa_turn_stage = "start_fenced",
                    "Inbox QA turn could not start"
                );
                self.finish(
                    delivery,
                    &lease,
                    DeliveryOutcome::Failed {
                        reason: "qa_stale_turn",
                    },
                )
                .await?;
                return Ok(DeliveryWarmth::KeepWarm);
            }
            Ok(Err(error)) => {
                tracing::warn!(
                    qa_turn_stage = "start_store_error",
                    "Inbox QA turn could not start"
                );
                return Err(error.into());
            }
            Err(error) => {
                tracing::warn!(
                    qa_turn_stage = "start_store_timeout",
                    "Inbox QA turn could not start"
                );
                return Err(error.into());
            }
        };
        let now_ms = Utc::now().timestamp_millis();
        let budget = inference_budget(&turn.evidence, now_ms);
        tracing::debug!(
            qa_turn_stage = "planning_budget",
            evidence_age_ms = now_ms.saturating_sub(turn.evidence.sampled_at_ms),
            inference_budget_ms = budget.as_millis() as u64,
            "Inbox QA turn has a bounded inference budget"
        );
        let deadline = Instant::now() + budget;
        let prepared = self
            .prepare(
                &mut turn.evidence,
                &lease,
                &delivery,
                permit,
                stop,
                deadline,
            )
            .await;
        let (result, worker_ready) = match prepared {
            RunResult::More => (
                self.infer(&turn, &lease, &delivery, permit, stop, deadline)
                    .await,
                false,
            ),
            mut result => {
                let worker_ready = self.model.active_model().await.is_some();
                if let RunResult::EvidenceExpired { warmth } = &mut result {
                    if !worker_ready && warmth.is_warm() {
                        *warmth = DeliveryWarmth::Unload(None);
                    }
                }
                if matches!(result, RunResult::Error(_) | RunResult::Fenced) {
                    permit.require_renewal();
                }
                (result, worker_ready)
            }
        };
        let (outcome, warmth) = match result {
            RunResult::Completed => (
                DeliveryOutcome::Complete {
                    result_ref: "qa_terminal",
                },
                DeliveryWarmth::KeepWarm,
            ),
            RunResult::EvidenceExpired { warmth } => (
                DeliveryOutcome::Complete {
                    result_ref: "qa_terminal",
                },
                warmth,
            ),
            RunResult::FailedTerminal { warmth } => (
                DeliveryOutcome::Failed {
                    reason: "qa_inference_failed",
                },
                warmth,
            ),
            RunResult::Stopped => (
                DeliveryOutcome::Relinquish {
                    reason: "qa_worker_shutdown",
                },
                DeliveryWarmth::Unload(None),
            ),
            RunResult::Fenced => (
                DeliveryOutcome::Failed {
                    reason: "qa_fenced",
                },
                if worker_ready {
                    DeliveryWarmth::KeepWarm
                } else {
                    DeliveryWarmth::Unload(None)
                },
            ),
            RunResult::More | RunResult::Error(_) => {
                let reason = match result {
                    RunResult::Error(reason) => reason,
                    _ => None,
                };
                let terminal = timeout(
                    AUTH_TIMEOUT,
                    store::publish(&self.repo, &lease, QaTurnState::Failed, None),
                )
                .await;
                let stage = match terminal {
                    Ok(Ok(true)) => None,
                    Ok(Ok(false)) => Some("failure_terminal_fenced"),
                    Ok(Err(_)) => Some("failure_terminal_store_error"),
                    Err(_) => Some("failure_terminal_store_timeout"),
                };
                if let Some(stage) = stage {
                    tracing::warn!(
                        qa_turn_stage = stage,
                        "Inbox QA failure could not be recorded"
                    );
                }
                (
                    DeliveryOutcome::Failed {
                        reason: "qa_inference_failed",
                    },
                    if worker_ready {
                        DeliveryWarmth::KeepWarm
                    } else {
                        DeliveryWarmth::Unload(reason)
                    },
                )
            }
        };
        if self.finish(delivery, &lease, outcome).await.is_err() {
            permit.require_renewal();
            tracing::warn!(
                qa_queue_stage = "delivery_finish",
                "Inbox QA delivery did not settle"
            );
        }
        Ok(warmth)
    }

    async fn finish(
        &self,
        delivery: Received,
        lease: &DeliveryLease,
        outcome: DeliveryOutcome<'_>,
    ) -> Result<()> {
        let finish = timeout(
            AUTH_TIMEOUT,
            job_dispatch::finish_delivery(self.repo.db(), lease, outcome, Utc::now()),
        )
        .await??;
        let disposition = match finish {
            DeliveryFinish::Completed | DeliveryFinish::Requeued | DeliveryFinish::Stale => {
                Disposition::Ack
            }
            DeliveryFinish::Relinquished => Disposition::Requeue,
            DeliveryFinish::Failed => Disposition::DeadLetter,
        };
        timeout(AUTH_TIMEOUT, delivery.settle(disposition)).await??;
        Ok(())
    }

    async fn infer(
        &self,
        turn: &StartedTurn,
        lease: &DeliveryLease,
        delivery: &Received,
        permit: &mut ResidentPermit,
        stop: &CancellationToken,
        deadline: Instant,
    ) -> RunResult {
        let evidence = &turn.evidence;
        // Only this executor can replace the generator while it owns the delivery lease.
        if stop.is_cancelled() {
            return RunResult::Stopped;
        }
        let Some(identity) = self.model.active_identity().await else {
            return RunResult::Error(None);
        };
        if Instant::now() >= deadline {
            return self.finish_inference_deadline(evidence, lease).await;
        }
        if evidence.request.dialogue.is_none() {
            return RunResult::Error(None);
        }
        let mut publication = Publication::new(identity.target, Some(identity.clone()));
        publication.history_available = self.history_available;
        publication.thread.clone_from(&turn.thread);
        let started = Instant::now();
        let writing_budget = deadline.saturating_duration_since(started);
        let evidence_age_at_writing = chrono::Utc::now()
            .timestamp_millis()
            .saturating_sub(evidence.sampled_at_ms);
        let (sender, mut receiver) = mpsc::channel(WORKER_EVENT_BUFFER);
        let cancel = CancellationToken::new();
        let inference = self
            .model
            .ask(evidence.request.clone(), &identity, sender, cancel.clone());
        tokio::pin!(inference);
        let mut next_check = Instant::now() + CHECK;
        let mut model_finished = false;
        let mut model_polled = false;
        let mut received_event = false;
        let mut result = 'inference: loop {
            tokio::select! {
                biased;
                () = stop.cancelled() => break RunResult::Stopped,
                result = poll_fn(|context| {
                    model_polled = true;
                    inference.as_mut().poll(context)
                }), if !model_finished => {
                    model_finished = true;
                    if let Err(error) = result {
                        let stage = if received_event { "worker_inference_error" } else { "worker_error_before_event" };
                        tracing::warn!(qa_turn_stage = stage, "Inbox QA worker inference failed");
                        break RunResult::Error(Some(crate::qa_worker::availability_reason(&error)));
                    }
                }
                event = receiver.recv() => {
                    let Some(event) = event else {
                        let stage = if received_event { "event_stream_incomplete" } else { "event_stream_empty" };
                        tracing::warn!(qa_turn_stage = stage, "Inbox QA worker event stream ended");
                        break RunResult::Error(None);
                    };
                    received_event = true;
                    // The operational worker can deliver its complete approved reply and
                    // evidence together. A waiting terminal frame can use one writer
                    // transaction. Frames that are still streaming publish normally.
                    let mut events = vec![event];
                    if is_operational(evidence) {
                        for _ in 0..WORKER_EVENT_BUFFER {
                            let Ok(event) = receiver.try_recv() else { break };
                            events.push(event);
                        }
                    }
                    let terminal_buffered = matches!(events.last(), Some(QaWorkerEvent::Complete { .. }));
                    for event in events {
                        match timeout(
                            AUTH_TIMEOUT,
                            publication.publish(&self.repo, lease, evidence, event, terminal_buffered),
                        ).await {
                            Ok(Ok(RunResult::More)) => {}
                            Ok(Ok(other)) => {
                                if matches!(other, RunResult::Fenced) {
                                    tracing::warn!(qa_turn_stage = "publication_fenced", "Inbox QA event publication was fenced");
                                }
                                break 'inference other;
                            }
                            Ok(Err(_)) => {
                                tracing::warn!(qa_turn_stage = "publication_error", "Inbox QA event publication failed");
                                break 'inference RunResult::Error(None);
                            }
                            Err(_) => {
                                tracing::warn!(qa_turn_stage = "publication_timeout", "Inbox QA event publication exceeded its budget");
                                break 'inference RunResult::Error(None);
                            }
                        }
                    }
                }
                // A frame or completed worker result that is already ready at the
                // cutoff still owns the separate commit reserve. Consume it before
                // expiring the turn so scheduler jitter cannot discard valid work.
                () = tokio::time::sleep_until(deadline + WORKER_CUTOFF_GRACE) => {
                    if uses_fresh_evidence(evidence) {
                        tracing::info!(
                            qa_turn_stage = "writing_deadline",
                            writing_elapsed_ms = started.elapsed().as_millis() as u64,
                            writing_budget_ms = writing_budget.as_millis() as u64,
                            evidence_age_at_writing_ms = evidence_age_at_writing,
                            "Inbox QA Writing used the remaining evidence budget"
                        );
                        break self.finish_expired_evidence(lease).await;
                    }
                    tracing::warn!(qa_turn_stage = "turn_deadline", "Inbox QA turn exceeded its budget");
                    break RunResult::Error(None);
                }
                () = tokio::time::sleep_until(next_check) => {
                    next_check = Instant::now() + CHECK;
                    let authority_deadline = operation_deadline(Some(permit), AUTH_TIMEOUT);
                    if let Some(stage) = renewal_fenced(
                        self.renew(lease, delivery, permit),
                        authority_deadline,
                        deadline,
                    )
                    .await
                    {
                        tracing::warn!(qa_turn_stage = stage, "Inbox QA turn lease ended");
                        break RunResult::Fenced;
                    }
                }
            }
        };
        if model_polled && !model_finished {
            match &mut result {
                RunResult::EvidenceExpired { warmth } | RunResult::FailedTerminal { warmth } => {
                    // The turn has settled. Keep the model only after its validated terminal frame.
                    *warmth = drain_worker_terminal(
                        inference.as_mut(),
                        &mut receiver,
                        stop,
                        started + WORKER_TURN_LIMIT,
                        self.wait_for_drain_fence(lease, delivery, permit),
                    )
                    .await;
                    if !warmth.is_warm() {
                        tracing::warn!(
                            qa_turn_stage = "worker_terminal_drain",
                            "Inbox QA worker did not settle after the turn ended"
                        );
                    }
                }
                other => {
                    if !matches!(other, RunResult::Completed) {
                        cancel.cancel();
                    }
                    let _ = timeout(STOP_TIMEOUT, inference).await;
                }
            }
        }
        result
    }

    async fn finish_inference_deadline(
        &self,
        evidence: &FrozenEvidence,
        lease: &DeliveryLease,
    ) -> RunResult {
        if !uses_fresh_evidence(evidence) {
            return RunResult::Error(None);
        }
        self.finish_expired_evidence(lease).await
    }

    async fn finish_expired_evidence(&self, lease: &DeliveryLease) -> RunResult {
        match timeout(
            AUTH_TIMEOUT,
            store::publish_expired_evidence(&self.repo, lease),
        )
        .await
        {
            Ok(Ok(true)) => {
                tracing::info!(
                    qa_turn_stage = "evidence_expired",
                    "Inbox QA evidence expired"
                );
                RunResult::EvidenceExpired {
                    warmth: DeliveryWarmth::KeepWarm,
                }
            }
            Ok(Ok(false)) => RunResult::Fenced,
            _ => {
                tracing::warn!(
                    qa_turn_stage = "evidence_expired_publication",
                    "Inbox QA evidence expiry could not be recorded"
                );
                RunResult::Error(None)
            }
        }
    }

    async fn prepare(
        &self,
        evidence: &mut FrozenEvidence,
        lease: &DeliveryLease,
        delivery: &Received,
        permit: &mut ResidentPermit,
        stop: &CancellationToken,
        deadline: Instant,
    ) -> RunResult {
        if Instant::now() >= deadline {
            return self.finish_inference_deadline(evidence, lease).await;
        }
        let admission_deadline = operation_deadline(Some(permit), AUTH_TIMEOUT).min(deadline);
        let context = tokio::select! {
            biased;
            () = stop.cancelled() => return RunResult::Stopped,
            result = timeout_at(admission_deadline, store::begin_planning(&self.repo, lease)) => {
                match result {
                    Ok(Ok(Some(context))) => context,
                    Ok(Ok(None)) => return RunResult::Fenced,
                    _ if Instant::now() >= deadline && uses_fresh_evidence(evidence) => {
                        return self.finish_expired_evidence(lease).await;
                    }
                    _ => {
                        tracing::warn!(qa_turn_stage = "plan_admission", "Inbox QA planning could not start");
                        return RunResult::Error(None);
                    }
                }
            }
        };
        let mut plan = decision::response_plan(evidence, &context);
        plan.negotiated = true;
        let Some(request) = plan.request(evidence) else {
            return RunResult::Error(None);
        };
        let started = Instant::now();
        if started >= deadline {
            return self.finish_inference_deadline(evidence, lease).await;
        }

        let cancel = CancellationToken::new();
        let inference = self.model.think(request, cancel.clone());
        tokio::pin!(inference);
        let mut next_check = started + CHECK;
        let mut polled = false;
        let result = loop {
            tokio::select! {
                biased;
                () = stop.cancelled() => break Err(RunResult::Stopped),
                () = tokio::time::sleep_until(deadline) => {
                    tracing::info!(
                        qa_turn_stage = "thinking_deadline",
                        thinking_elapsed_ms = started.elapsed().as_millis() as u64,
                        "Inbox QA Thinking used the remaining inference budget"
                    );
                    break Err(if uses_fresh_evidence(evidence) {
                        self.finish_expired_evidence(lease).await
                    } else {
                        RunResult::Error(None)
                    });
                }
                () = tokio::time::sleep_until(next_check) => {
                    next_check = Instant::now() + CHECK;
                    let authority_deadline = operation_deadline(Some(permit), AUTH_TIMEOUT);
                    if renewal_fenced(
                        self.renew(lease, delivery, permit),
                        authority_deadline,
                        deadline,
                    )
                    .await
                    .is_some()
                    {
                        tracing::warn!(qa_turn_stage = "thinking_lease_fenced", "Inbox QA Thinking could not renew its turn lease");
                        break Err(RunResult::Fenced);
                    }
                }
                result = poll_fn(|context| {
                    polled = true;
                    inference.as_mut().poll(context)
                }) => break Ok(result),
            }
        };
        let thinking = match result {
            Ok(Ok(Some(thinking))) => thinking,
            Ok(Ok(None)) => {
                return match timeout(
                    AUTH_TIMEOUT,
                    store::publish_unavailable(
                        &self.repo,
                        lease,
                        QaTurnLimitation::QuestionTooLong,
                    ),
                )
                .await
                {
                    Ok(Ok(true)) => RunResult::Completed,
                    Ok(Ok(false)) => RunResult::Fenced,
                    _ => RunResult::Error(None),
                };
            }
            Ok(Err(_)) if Instant::now() >= deadline && uses_fresh_evidence(evidence) => {
                return self.finish_expired_evidence(lease).await;
            }
            Ok(Err(error)) => {
                tracing::warn!(
                    qa_turn_stage = "thinking_inference",
                    "Inbox QA thinking inference failed"
                );
                return RunResult::Error(Some(crate::qa_worker::availability_reason(&error)));
            }
            Err(mut result) => {
                if polled {
                    if let RunResult::EvidenceExpired { warmth } = &mut result {
                        // The stored turn is terminal. Discard the late Thinking record
                        // after the supervisor validates it and restores the ready pipe.
                        *warmth = drain_worker_result(
                            inference.as_mut(),
                            stop,
                            started + WORKER_TURN_LIMIT,
                            self.wait_for_drain_fence(lease, delivery, permit),
                        )
                        .await;
                        if !warmth.is_warm() {
                            tracing::warn!(
                                qa_turn_stage = "thinking_terminal_drain",
                                "Inbox QA Thinking did not settle after the turn expired"
                            );
                        }
                    } else {
                        cancel.cancel();
                        let _ = timeout(STOP_TIMEOUT, inference).await;
                    }
                }
                return result;
            }
        };
        if Instant::now() >= deadline {
            return self.finish_inference_deadline(evidence, lease).await;
        }
        plan.thinking = Some(thinking);
        let Some(request) = plan.request(evidence) else {
            return RunResult::Error(None);
        };
        let commit_deadline = operation_deadline(Some(permit), AUTH_TIMEOUT).min(deadline);
        match timeout_at(
            commit_deadline,
            store::accept_plan(&self.repo, lease, &plan),
        )
        .await
        {
            Ok(Ok(true)) => {
                evidence.request = request;
                RunResult::More
            }
            Ok(Ok(false)) => RunResult::Fenced,
            _ if Instant::now() >= deadline && uses_fresh_evidence(evidence) => {
                self.finish_expired_evidence(lease).await
            }
            _ => {
                tracing::warn!(
                    qa_turn_stage = "plan_commit",
                    "Inbox QA plan could not be accepted"
                );
                RunResult::Error(None)
            }
        }
    }

    async fn renew(
        &self,
        lease: &DeliveryLease,
        delivery: &Received,
        permit: &mut ResidentPermit,
    ) -> Result<bool> {
        let started = Instant::now();
        let (permitted, live, delivery_live) = tokio::join!(
            store::beat(
                &self.repo,
                &self.placement,
                &self.owner,
                permit.generation,
                true
            ),
            store::is_live(&self.repo, lease),
            self.renew_delivery(lease, delivery),
        );
        let authorized = permitted? && live? && delivery_live?;
        if authorized {
            // Active turns can outlast an idle heartbeat interval.
            permit.confirmed_until = started + store::REPLICA_LEASE;
        }
        Ok(authorized)
    }

    async fn renew_delivery(&self, lease: &DeliveryLease, delivery: &Received) -> Result<bool> {
        let (dispatch, queue) = tokio::join!(
            job_dispatch::renew_delivery(self.repo.db(), lease, DELIVERY_SECS, Utc::now()),
            delivery.renew(),
        );
        Ok(dispatch? && queue?)
    }

    async fn wait_for_drain_fence(
        &self,
        lease: &DeliveryLease,
        delivery: &Received,
        permit: &mut ResidentPermit,
    ) {
        permit.require_renewal();
        loop {
            tokio::time::sleep_until(permit.next_check.min(permit.confirmed_until)).await;
            if Instant::now() >= permit.confirmed_until {
                return;
            }
            let deadline = operation_deadline(Some(permit), AUTH_TIMEOUT);
            // The exchange is terminal. Only replica ownership and the delivery still need renewal.
            let (replica, _) = tokio::join!(
                self.renew_replica(permit.generation, true, "drain_lease", Some(permit)),
                timeout_at(deadline, self.renew_delivery(lease, delivery)),
            );
            match permit.idle_renewal(replica) {
                IdleHeartbeat::Ready => {}
                IdleHeartbeat::Retry => permit.next_check = Instant::now() + POLL,
                IdleHeartbeat::Reap => return,
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DeliveryWarmth {
    KeepWarm,
    Unload(Option<QaAvailabilityReason>),
}

impl DeliveryWarmth {
    fn is_warm(self) -> bool {
        matches!(self, Self::KeepWarm)
    }
}

enum RunResult {
    More,
    Completed,
    EvidenceExpired { warmth: DeliveryWarmth },
    FailedTerminal { warmth: DeliveryWarmth },
    Stopped,
    Fenced,
    Error(Option<QaAvailabilityReason>),
}

async fn renewal_fenced(
    renewal: impl Future<Output = Result<bool>>,
    authority_deadline: Instant,
    inference_deadline: Instant,
) -> Option<&'static str> {
    match timeout_at(authority_deadline.min(inference_deadline), renewal).await {
        Ok(Ok(true)) => None,
        Ok(Ok(false)) => Some("lease_fenced"),
        Ok(Err(_)) => Some("lease_error"),
        // Return to the biased select so the earlier inference cutoff can seal the turn
        // under the existing datastore lease and registration checks.
        Err(_) if inference_deadline < authority_deadline => None,
        Err(_) => Some("lease_timeout"),
    }
}

async fn drain_worker_terminal(
    inference: impl Future<Output = Result<()>>,
    receiver: &mut mpsc::Receiver<QaWorkerEvent>,
    stop: &CancellationToken,
    deadline: Instant,
    authority_lost: impl Future<Output = ()>,
) -> DeliveryWarmth {
    let drain = async {
        tokio::pin!(inference);
        loop {
            tokio::select! {
                biased;
                result = &mut inference => return result,
                Some(_) = receiver.recv() => {}
            }
        }
    };
    drain_worker_result(drain, stop, deadline, authority_lost).await
}

async fn drain_worker_result<T>(
    inference: impl Future<Output = Result<T>>,
    stop: &CancellationToken,
    deadline: Instant,
    authority_lost: impl Future<Output = ()>,
) -> DeliveryWarmth {
    tokio::select! {
        biased;
        () = stop.cancelled() => DeliveryWarmth::Unload(None),
        () = tokio::time::sleep_until(deadline) => DeliveryWarmth::Unload(None),
        () = authority_lost => DeliveryWarmth::Unload(None),
        result = inference => match result {
            Ok(_) => DeliveryWarmth::KeepWarm,
            Err(error) => DeliveryWarmth::Unload(Some(crate::qa_worker::availability_reason(&error))),
        },
    }
}

fn record_post_turn_restart(availability: Option<&QaRuntimeAvailability>, generation: i64) {
    if let Some(availability) = availability {
        availability.record(generation, None);
    }
}

fn cited_finding(
    evidence: &FrozenEvidence,
    source_id: &str,
    start: u32,
    end: u32,
    text: String,
    now_ms: i64,
) -> Result<Option<QaFinding>> {
    let source = evidence
        .sources
        .iter()
        .find(|source| source.opaque_id == source_id)
        .ok_or_else(|| anyhow!("unknown Inbox QA source"))?;
    if !observation_is_fresh(evidence, now_ms)
        || !source.observation_is_valid(evidence.sampled_at_ms, now_ms)
    {
        return Ok(None);
    }
    if !source.whole_passage || evidence.request.plan.is_some() {
        return Ok(Some(source.finding(text, start, end)));
    }
    let passage = evidence
        .request
        .passages
        .iter()
        .find(|passage| passage.source_id == source_id)
        .ok_or_else(|| anyhow!("unknown Inbox QA passage"))?;
    let Some(complete) = validated_summary_finding(&passage.text, &source.label, start, end, &text)
    else {
        return Ok(None);
    };
    let end = u32::try_from(complete.chars().count())?;
    Ok(Some(source.finding(complete.to_owned(), 0, end)))
}

fn observation_is_fresh(evidence: &FrozenEvidence, now_ms: i64) -> bool {
    !evidence.expired_at(now_ms)
}

fn is_operational(evidence: &FrozenEvidence) -> bool {
    evidence
        .request
        .dialogue
        .as_ref()
        .is_some_and(|dialogue| dialogue.kind == QaDialogueKind::Operational)
}

fn is_contextual(evidence: &FrozenEvidence) -> bool {
    evidence
        .request
        .dialogue
        .as_ref()
        .is_some_and(|dialogue| dialogue.kind == QaDialogueKind::Contextual)
}

fn uses_fresh_evidence(evidence: &FrozenEvidence) -> bool {
    evidence.uses_evidence()
}

fn inference_budget(evidence: &FrozenEvidence, now_ms: i64) -> Duration {
    evidence
        .remaining_freshness_ms(now_ms, OPERATIONAL_COMMIT_RESERVE_MS)
        .map_or(TURN_TIMEOUT, Duration::from_millis)
}

fn requires_complete_snapshot(evidence: &FrozenEvidence) -> bool {
    is_operational(evidence)
        && evidence.request.plan.is_none()
        && evidence.sources.len() > 1
        && evidence.sources.iter().any(|source| !source.whole_passage)
}

fn defer_findings(evidence: &FrozenEvidence) -> bool {
    is_contextual(evidence)
        || requires_complete_snapshot(evidence)
        || evidence
            .request
            .plan
            .as_ref()
            .is_some_and(|plan| plan.required_passages.len() > 1)
        || evidence.sources.iter().any(|source| {
            matches!(
                source.provenance,
                Some(
                    QaEvidenceProvenance::PreviousObservation
                        | QaEvidenceProvenance::Historical { .. }
                )
            )
        })
}

struct Publication {
    model_target: QaModelTarget,
    worker_identity: Option<QaInferenceIdentity>,
    sequence: QaWorkerSequence,
    cited: BTreeMap<String, QaFinding>,
    published_findings: BTreeSet<String>,
    history_available: bool,
    thread: Option<QaThreadScope>,
}

impl Publication {
    fn new(model_target: QaModelTarget, worker_identity: Option<QaInferenceIdentity>) -> Self {
        Self {
            model_target,
            worker_identity,
            sequence: QaWorkerSequence::default(),
            cited: BTreeMap::new(),
            published_findings: BTreeSet::new(),
            history_available: false,
            thread: None,
        }
    }

    fn accepted_reply(
        &self,
        evidence: &FrozenEvidence,
        context: Option<QaContextUsage>,
        reply: Option<String>,
        now_ms: i64,
    ) -> Option<(String, Vec<QaFinding>)> {
        if context.is_none_or(|usage| usage.model_windows == 0) {
            return None;
        }
        let reply = reply?;
        let contextual = is_contextual(evidence);
        if !is_operational(evidence) && !contextual {
            return Some((reply, Vec::new()));
        }
        if !observation_is_fresh(evidence, now_ms) {
            return None;
        }
        let selected = if contextual {
            if !valid_uncited_reply(&evidence.request, &reply) {
                return None;
            }
            evidence.request.passages.iter().collect()
        } else {
            verified_operational_sources(&evidence.request, &reply)?
        };
        let complete = requires_complete_snapshot(evidence);
        if complete && selected.len() != evidence.sources.len() {
            return None;
        }
        let mut findings = Vec::new();
        for passage in selected {
            let finding = self.cited.get(&passage.source_id)?;
            let source = evidence
                .sources
                .iter()
                .find(|source| source.opaque_id == passage.source_id)?;
            if !source.observation_is_valid(evidence.sampled_at_ms, now_ms) {
                return None;
            }
            if !self.published_findings.contains(&passage.source_id) {
                findings.push(finding.clone());
            }
        }
        Some((reply, findings))
    }

    fn calculated_reply(
        evidence: &FrozenEvidence,
        outcome: QaWorkerOutcome,
        context: Option<QaContextUsage>,
    ) -> Option<String> {
        // Older two-pass packs decode arithmetic as free-form prose. Render
        // the accepted calculation once the actual Writing pass has completed.
        if !matches!(
            outcome,
            QaWorkerOutcome::Answered | QaWorkerOutcome::InsufficientContext
        ) || !context.is_some_and(|usage| {
            usage.model_windows > 0
                && usage.writing_duration_ms.is_some()
                && usage.output_tokens.is_some_and(|tokens| tokens > 0)
        }) {
            return None;
        }
        evidence.request.calculated_reply()
    }

    async fn publish(
        &mut self,
        repo: &Repository,
        lease: &DeliveryLease,
        evidence: &FrozenEvidence,
        event: QaWorkerEvent,
        terminal_buffered: bool,
    ) -> Result<RunResult> {
        self.sequence.accept(&evidence.request, &event)?;
        let (state, context, reply, findings, producer) = match event {
            QaWorkerEvent::Delta { text, .. } => {
                if terminal_buffered
                    || evidence.request.calculated_reply().is_some()
                    || (is_operational(evidence) || is_contextual(evidence))
                        && (defer_findings(evidence)
                            || !observation_is_fresh(evidence, Utc::now().timestamp_millis()))
                {
                    return Ok(RunResult::More);
                }
                return Ok(if store::publish_draft(repo, lease, text).await? {
                    RunResult::More
                } else {
                    RunResult::Fenced
                });
            }
            QaWorkerEvent::Finding {
                source_id,
                start,
                end,
                text,
                ..
            } => {
                let Some(finding) = cited_finding(
                    evidence,
                    &source_id,
                    start,
                    end,
                    text,
                    Utc::now().timestamp_millis(),
                )?
                else {
                    return Ok(RunResult::More);
                };
                // Independent current facts can appear while the rest of the reply is pending.
                // Grouped and historical facts stay together under the terminal lease fence.
                if !terminal_buffered && !defer_findings(evidence) {
                    if !store::publish(repo, lease, QaTurnState::Running, Some(finding.clone()))
                        .await?
                    {
                        return Ok(RunResult::Fenced);
                    }
                    self.published_findings.insert(source_id.clone());
                }
                self.cited.insert(source_id, finding);
                return Ok(RunResult::More);
            }
            QaWorkerEvent::Complete {
                outcome,
                context,
                reply,
                ..
            } => {
                let now_ms = Utc::now().timestamp_millis();
                let calculated = Self::calculated_reply(evidence, outcome, context);
                let producer = if calculated.is_some() {
                    QaReplyProducer::DeterministicCalculation
                } else {
                    QaReplyProducer::Worker
                };
                let (state, reply, findings) = if let Some(calculated) = calculated {
                    (QaTurnState::Answered, Some(calculated), Vec::new())
                } else {
                    match outcome {
                        QaWorkerOutcome::Answered
                            if uses_fresh_evidence(evidence)
                                && !observation_is_fresh(evidence, now_ms) =>
                        {
                            return Ok(if store::publish_expired_evidence(repo, lease).await? {
                                RunResult::Completed
                            } else {
                                RunResult::Fenced
                            });
                        }
                        QaWorkerOutcome::Answered => {
                            match self.accepted_reply(evidence, context, reply, now_ms) {
                                Some((reply, findings)) => {
                                    (QaTurnState::Answered, Some(reply), findings)
                                }
                                None => (QaTurnState::Failed, None, Vec::new()),
                            }
                        }
                        QaWorkerOutcome::InsufficientContext => {
                            (QaTurnState::InsufficientContext, None, Vec::new())
                        }
                        QaWorkerOutcome::InputTooLarge => {
                            return Ok(
                                if store::publish_unavailable(
                                    repo,
                                    lease,
                                    QaTurnLimitation::QuestionTooLong,
                                )
                                .await?
                                {
                                    RunResult::Completed
                                } else {
                                    RunResult::Fenced
                                },
                            );
                        }
                        QaWorkerOutcome::Failed => (QaTurnState::Failed, None, Vec::new()),
                        QaWorkerOutcome::Cancelled => (QaTurnState::Canceled, None, Vec::new()),
                        _ => return Err(anyhow!("unsupported Inbox QA outcome")),
                    }
                };
                (state, context, reply, findings, producer)
            }
            _ => return Err(anyhow!("unsupported Inbox QA event")),
        };
        let next_routes = reply.as_deref().and_then(|reply| {
            decision::next_routes(
                evidence,
                reply,
                self.history_available,
                self.thread.as_ref(),
            )
        });
        let receipt = self
            .worker_identity
            .as_ref()
            .filter(|_| context.is_some_and(|usage| usage.model_windows > 0))
            .map(|worker| {
                QaTurnModelReceipt::new(worker.clone(), reply.as_ref().map(|_| producer))
            });
        let result = store::ModelResult {
            context,
            reply,
            model_target: Some(self.model_target),
            next_routes,
        };
        if !store::publish_findings_and_complete_with_receipt(
            repo, lease, state, &findings, result, receipt,
        )
        .await?
        {
            return Ok(RunResult::Fenced);
        }
        Ok(if state == QaTurnState::Failed {
            RunResult::FailedTerminal {
                warmth: DeliveryWarmth::KeepWarm,
            }
        } else {
            RunResult::Completed
        })
    }
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use fleetworks_contracts::chat::ChatSourceKind;
    use fleetworks_contracts::chat::ChatSourceReference;
    use fleetworks_contracts::chat::QaMeasurement;
    use fleetworks_contracts::chat::QaMeasurementUnit;
    use fleetworks_contracts::qa_worker::QaGuidance;
    use fleetworks_contracts::qa_worker::QaPassage;
    use fleetworks_contracts::qa_worker::QaWorkerDialogue;
    use fleetworks_contracts::qa_worker::QaWorkerPlan;
    use fleetworks_contracts::qa_worker::QaWorkerRequest;
    use tokio::time::{advance, sleep};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn transient_idle_authority_requires_a_new_beat_before_dispatch() {
        let mut permit = ResidentPermit::new(7, Instant::now() + store::REPLICA_LEASE);
        let first_deadline = permit.confirmed_until;
        assert_eq!(
            permit.idle_renewal(ReplicaRenewal::Confirmed(first_deadline)),
            IdleHeartbeat::Ready
        );
        assert!(permit.next_check > Instant::now());

        // A settings failure makes the next successful settings read check the lease immediately.
        permit.require_renewal();
        assert_eq!(permit.next_check, Instant::now());
        advance(CHECK).await;
        assert_eq!(
            permit.idle_renewal(ReplicaRenewal::Unconfirmed),
            IdleHeartbeat::Retry
        );
        assert_eq!(permit.next_check, Instant::now());
        assert_eq!(permit.confirmed_until, first_deadline);

        let new_deadline = Instant::now() + store::REPLICA_LEASE;
        assert_eq!(
            permit.idle_renewal(ReplicaRenewal::Confirmed(new_deadline)),
            IdleHeartbeat::Ready
        );
        assert_eq!(permit.confirmed_until, new_deadline);
        assert_eq!(permit.next_check, Instant::now() + CHECK);
    }

    #[tokio::test]
    async fn idle_pass_publishes_a_turn_admitted_before_lease_recovery_is_due() {
        use argos_osint_core::storage::bootstrap;
        use argos_osint_core::storage::jobs::{NewJob, NewTask};
        use argos_osint_core::storage::open::Target;
        use fleetworks_jobs::queue::Queue;

        let dir = tempfile::tempdir().expect("tempdir");
        let repo = Repository::connect(
            &Target::Embedded {
                path: dir.path().join("db"),
            },
            "fixture",
            "fixture",
        )
        .await
        .expect("embedded repo");
        bootstrap::ensure_network_identity(repo.db())
            .await
            .expect("network identity");
        job_dispatch::enable_pool(repo.db(), POOL)
            .await
            .expect("Assistant pool");
        let queue = std::sync::Arc::new(Queue::open(dir.path().join("jobs")).await.expect("queue"));
        let executor = Executor {
            repo: repo.clone(),
            broker: Client::local(queue, crate::queue_client::QA_QUEUE.to_owned()),
            model: std::sync::Arc::new(QaWorkerSupervisor::embedded_for_state(
                dir.path().join("qa"),
            )),
            owner: "assistant-qa-relay-test".to_owned(),
            placement: "relay-test".to_owned(),
            availability: None,
            history_available: false,
            replica_lease: ReplicaLease::default(),
            resident_generation: None,
        };
        let permit = ResidentPermit::new(1, Instant::now() + store::REPLICA_LEASE);
        let mut next_recovery = Instant::now();
        executor.relay_pass(&mut next_recovery, &permit).await;
        let recovery_due = next_recovery;
        assert!(executor
            .broker
            .claim(&executor.owner)
            .await
            .expect("empty claim")
            .is_none());

        // The next question arrives right after the previous reply's idle pass.
        let now = Utc::now();
        let job = NewJob {
            id: "qa-turn",
            kind: POOL,
            operation: POOL,
            parent: None,
            created_at: now,
        };
        let task = NewTask {
            id: "qa-turn",
            job: job.id,
            pool: POOL,
            operation: POOL,
            priority: 0,
            deps: Vec::new(),
            input_hash: "qa-turn",
            created_at: now,
        };
        assert!(job_dispatch::submit(repo.db(), &job, &task)
            .await
            .expect("admitted turn"));
        executor.relay_pass(&mut next_recovery, &permit).await;
        assert_eq!(next_recovery, recovery_due);
        assert!(
            Instant::now() < recovery_due,
            "lease recovery is still waiting"
        );
        let delivery = executor
            .broker
            .claim(&executor.owner)
            .await
            .expect("claim")
            .expect("the next idle pass published the admitted turn");
        let envelope = Envelope::decode(delivery.payload()).expect("dispatch envelope");
        assert_eq!(
            (envelope.pool.as_str(), envelope.task_id.as_str()),
            (POOL, "qa-turn")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn idle_authority_does_not_survive_denial_or_its_last_confirmed_deadline() {
        let initial_deadline = Instant::now() + store::REPLICA_LEASE;
        let mut permit = ResidentPermit::new(7, initial_deadline);
        assert_eq!(
            permit.idle_renewal(ReplicaRenewal::Denied),
            IdleHeartbeat::Reap
        );

        advance(store::REPLICA_LEASE - POLL).await;
        assert_eq!(
            permit.idle_renewal(ReplicaRenewal::Unconfirmed),
            IdleHeartbeat::Retry
        );
        assert_eq!(
            operation_deadline(Some(&permit), AUTH_TIMEOUT),
            initial_deadline
        );
        advance(POLL).await;
        assert_eq!(
            permit.idle_renewal(ReplicaRenewal::Unconfirmed),
            IdleHeartbeat::Reap
        );
        let late_deadline = Instant::now() + store::REPLICA_LEASE;
        assert_eq!(
            permit.idle_renewal(ReplicaRenewal::Confirmed(late_deadline)),
            IdleHeartbeat::Reap
        );
    }

    #[tokio::test(start_paused = true)]
    async fn thinking_cutoff_does_not_fence_a_pending_renewal() {
        let started = Instant::now();
        let inference_deadline = started + POLL;
        let authority_deadline = started + AUTH_TIMEOUT;
        assert_eq!(
            renewal_fenced(
                std::future::ready(Ok(false)),
                authority_deadline,
                inference_deadline,
            )
            .await,
            Some("lease_fenced"),
            "An explicit denial must still fence the turn"
        );

        assert_eq!(
            renewal_fenced(
                std::future::pending(),
                authority_deadline,
                inference_deadline
            )
            .await,
            None,
            "The earlier inference cutoff must return control to the expiry timer"
        );
        assert!(Instant::now() >= inference_deadline && Instant::now() < authority_deadline);

        assert_eq!(
            renewal_fenced(
                std::future::pending(),
                authority_deadline,
                authority_deadline
            )
            .await,
            Some("lease_timeout"),
            "An unconfirmed authority deadline must still fence the turn"
        );
        assert!(Instant::now() >= authority_deadline);
    }

    #[tokio::test(start_paused = true)]
    async fn writing_cutoff_does_not_fence_a_pending_renewal() {
        let started = Instant::now();
        let permit = ResidentPermit::new(1, started + store::REPLICA_LEASE);
        let authority_deadline = operation_deadline(Some(&permit), AUTH_TIMEOUT);
        let writing_deadline = started + POLL;
        assert!(writing_deadline < authority_deadline);

        assert_eq!(
            renewal_fenced(
                std::future::ready(Ok(true)),
                authority_deadline,
                writing_deadline,
            )
            .await,
            None,
            "A confirmed renewal before the writing cutoff must not fence"
        );
        assert_eq!(
            renewal_fenced(
                std::future::ready(Err(anyhow!("datastore unavailable"))),
                authority_deadline,
                writing_deadline,
            )
            .await,
            Some("lease_error"),
            "A renewal error before the writing cutoff must still fence"
        );
        assert_eq!(
            renewal_fenced(std::future::pending(), authority_deadline, writing_deadline).await,
            None,
            "A slow renewal during Writing must yield to the earlier evidence cutoff"
        );
        assert!(Instant::now() >= writing_deadline && Instant::now() < authority_deadline);
    }

    #[tokio::test(start_paused = true)]
    async fn evidence_expiry_does_not_cancel_a_late_thinking_result() {
        let started = Instant::now();
        let expiry = started + Duration::from_millis(store::MAX_EVIDENCE_AGE_MS as u64);
        let terminal = expiry + CHECK;
        let inference = async {
            tokio::time::sleep_until(terminal).await;
            Ok(Some("Validated Thinking record."))
        };
        tokio::pin!(inference);
        tokio::select! {
            () = tokio::time::sleep_until(expiry) => {}
            _ = inference.as_mut() => panic!("Thinking must still be running at expiry"),
        }

        assert!(drain_worker_result(
            inference.as_mut(),
            &CancellationToken::new(),
            started + WORKER_TURN_LIMIT,
            std::future::pending(),
        )
        .await
        .is_warm());
        assert_eq!(Instant::now(), terminal);
    }

    #[tokio::test(start_paused = true)]
    async fn expired_turn_drain_consumes_late_frames_to_keep_the_worker() {
        let (sender, mut receiver) = mpsc::channel(1);
        let stop = CancellationToken::new();
        let inference = async move {
            sleep(store::REPLICA_LEASE + CHECK).await;
            sender
                .send(QaWorkerEvent::Delta {
                    turn_id: "expired-turn".into(),
                    sequence: 1,
                    text: "Late response".into(),
                })
                .await
                .unwrap();
            sender
                .send(QaWorkerEvent::Complete {
                    turn_id: "expired-turn".into(),
                    sequence: 2,
                    outcome: QaWorkerOutcome::InsufficientContext,
                    context: None,
                    reply: None,
                })
                .await
                .unwrap();
            Ok(())
        };

        assert!(drain_worker_terminal(
            inference,
            &mut receiver,
            &stop,
            Instant::now() + WORKER_TURN_LIMIT,
            std::future::pending(),
        )
        .await
        .is_warm());
    }

    #[tokio::test(start_paused = true)]
    async fn expired_turn_requires_reap_if_drain_fails_times_out_or_stops() {
        let (_sender, mut receiver) = mpsc::channel(1);
        let stop = CancellationToken::new();
        assert!(!drain_worker_terminal(
            std::future::ready(Err(anyhow!("invalid worker terminal"))),
            &mut receiver,
            &stop,
            Instant::now() + WORKER_TURN_LIMIT,
            std::future::pending(),
        )
        .await
        .is_warm());

        let started = Instant::now();
        let deadline = started + CHECK;
        assert!(!drain_worker_terminal(
            std::future::pending(),
            &mut receiver,
            &stop,
            deadline,
            std::future::pending(),
        )
        .await
        .is_warm());
        assert_eq!(Instant::now(), deadline);

        assert!(!drain_worker_terminal(
            std::future::pending(),
            &mut receiver,
            &stop,
            Instant::now() + WORKER_TURN_LIMIT,
            sleep(CHECK),
        )
        .await
        .is_warm());
        assert_eq!(Instant::now(), deadline + CHECK);

        stop.cancel();
        assert!(!drain_worker_terminal(
            async { panic!("a stopped service must not resume the worker") },
            &mut receiver,
            &stop,
            Instant::now() + WORKER_TURN_LIMIT,
            std::future::pending(),
        )
        .await
        .is_warm());
    }

    #[tokio::test(start_paused = true)]
    async fn retries_recording_confirmed_reap_without_repeating_shutdown() {
        let mut lease = ReplicaLease::Claimed;
        lease
            .release(std::future::ready(Ok(())), std::future::pending())
            .await;
        assert!(matches!(lease, ReplicaLease::Reaped));

        lease
            .release(
                async { panic!("confirmed reap must not shut down the worker again") },
                std::future::ready(Ok(())),
            )
            .await;
        assert!(matches!(lease, ReplicaLease::Unclaimed));
    }

    #[tokio::test(start_paused = true)]
    async fn retries_shutdown_after_an_error_and_timeout() {
        let mut lease = ReplicaLease::Claimed;
        lease
            .release(
                std::future::ready(Err(anyhow!("worker reap failed"))),
                async { panic!("an unconfirmed reap must not release the durable permit") },
            )
            .await;
        assert!(matches!(lease, ReplicaLease::Claimed));
        lease
            .release(std::future::pending(), async {
                panic!("a timed-out reap must not release the durable permit")
            })
            .await;
        assert!(matches!(lease, ReplicaLease::Claimed));

        lease
            .release(std::future::ready(Ok(())), std::future::ready(Ok(())))
            .await;
        assert!(matches!(lease, ReplicaLease::Unclaimed));
    }

    #[test]
    fn generated_comparison_requires_usage_freshness_and_both_verified_citations() {
        let now = 10_000;
        let source = |id: &str, label: &str, observed_at, value| store::Source {
            opaque_id: id.into(),
            reference: ChatSourceReference::new(ChatSourceKind::HostMetric, "memory".into())
                .unwrap(),
            label: label.into(),
            observed_at: DateTime::from_timestamp_millis(observed_at)
                .unwrap()
                .to_rfc3339(),
            provenance: (id == "prior").then_some(QaEvidenceProvenance::PreviousObservation),
            measurement: Some(QaMeasurement::new(
                value,
                QaMeasurementUnit::PercentTenths,
                "API host memory usage".into(),
            )),
            whole_passage: false,
        };
        let mut request = QaWorkerRequest::new(
            "turn".into(),
            "snapshot".into(),
            "Has that changed?".into(),
            vec![
                QaPassage::new(
                    "current".into(),
                    "The API host memory usage is 12.5%.".into(),
                ),
                QaPassage::new("prior".into(), "The previous observation was 10.0%.".into()),
            ],
        );
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Operational,
            history: vec![],
        });
        let mut evidence = FrozenEvidence {
            request,
            sources: vec![
                source("current", "API host memory usage", now, 125),
                source("prior", store::PREVIOUS_OBSERVATION_LABEL, 1_000, 100),
            ],
            sampled_at_ms: now,
        };
        assert!(defer_findings(&evidence));
        let target = QaModelTarget::default();
        let context = Some(QaContextUsage::new(target.input_tokens(), 100, 1));
        let reply = || {
            Some("The API host memory usage is 12.5%. The previous observation was 10.0%.".into())
        };
        let mut publication = Publication::new(target, None);
        assert!(publication
            .accepted_reply(&evidence, context, reply(), now)
            .is_none());
        for passage in &evidence.request.passages {
            let end = u32::try_from(passage.text.chars().count()).unwrap();
            publication.cited.insert(
                passage.source_id.clone(),
                cited_finding(
                    &evidence,
                    &passage.source_id,
                    0,
                    end,
                    passage.text.clone(),
                    now,
                )
                .unwrap()
                .unwrap(),
            );
        }
        let (_, findings) = publication
            .accepted_reply(&evidence, context, reply(), now)
            .unwrap();
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0].measurement.as_ref().unwrap().value, 125);
        assert_eq!(findings[1].measurement.as_ref().unwrap().value, 100);
        assert_eq!(findings[1].label, store::PREVIOUS_OBSERVATION_LABEL);
        assert!(publication
            .accepted_reply(&evidence, None, reply(), now)
            .is_none());
        assert_eq!(
            inference_budget(&evidence, now),
            Duration::from_millis(4_500)
        );
        assert!(inference_budget(&evidence, 14_500).is_zero());
        assert!(publication
            .accepted_reply(&evidence, context, reply(), 15_001)
            .is_none());
        evidence.sources[1].provenance = Some(QaEvidenceProvenance::Current);
        assert!(publication
            .accepted_reply(&evidence, context, reply(), now)
            .is_none());
    }

    #[test]
    fn planned_history_retains_observation_time_and_excludes_guidance_from_citations() {
        let now = 20_000;
        let observed = 1_500;
        let observed_at = DateTime::from_timestamp_millis(observed)
            .unwrap()
            .to_rfc3339();
        let mut request = QaWorkerRequest::new(
            "turn".into(),
            "snapshot".into(),
            "When was memory last observed?".into(),
            vec![QaPassage::new("past".into(), "Memory was 56%.".into())],
        );
        request.dialogue = Some(QaWorkerDialogue {
            kind: QaDialogueKind::Operational,
            history: vec![],
        });
        let guidance = QaGuidance::CheckResourceUsage;
        request.plan = Some(QaWorkerPlan::new(
            "memory usage".into(),
            "Present the historical reading and offer the approved resource check.".into(),
            vec!["past".into()],
            Some(guidance),
        ));
        let provenance = QaEvidenceProvenance::Historical {
            sequence: 12,
            coverage_start_ms: 1_000,
            has_gaps: true,
        };
        let mut evidence = FrozenEvidence {
            request,
            sources: vec![store::Source {
                opaque_id: "past".into(),
                reference: ChatSourceReference::new(ChatSourceKind::HostMetric, "memory".into())
                    .unwrap(),
                label: "Historical memory reading".into(),
                observed_at: observed_at.clone(),
                provenance: Some(provenance),
                measurement: None,
                whole_passage: false,
            }],
            sampled_at_ms: now,
        };
        assert!(defer_findings(&evidence));
        let target = QaModelTarget::default();
        let mut publication = Publication::new(target, None);
        let text = evidence.request.passages[0].text.clone();
        let end = u32::try_from(text.chars().count()).unwrap();
        let citation = cited_finding(&evidence, "past", 0, end, text.clone(), now)
            .unwrap()
            .unwrap();
        publication.cited.insert("past".into(), citation);
        let usage = Some(QaContextUsage::new(target.input_tokens(), 75, 1));
        let reply = format!("{text} {}", guidance.text());
        let (_, findings) = publication
            .accepted_reply(&evidence, usage, Some(reply.clone()), now)
            .unwrap();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].text, text);
        assert_eq!(findings[0].observed_at, observed_at);
        assert_eq!(findings[0].provenance, Some(provenance));
        assert!(publication
            .accepted_reply(&evidence, usage, Some(text), now)
            .is_none());
        assert!(publication
            .accepted_reply(&evidence, usage, Some(reply), now + 5_001)
            .is_none());

        evidence.sources[0].provenance = Some(QaEvidenceProvenance::Current);
        evidence.sources[0].observed_at =
            DateTime::from_timestamp_millis(now).unwrap().to_rfc3339();
        assert!(!defer_findings(&evidence));
        evidence.request.plan = None;
        assert!(!defer_findings(&evidence));
    }
}
