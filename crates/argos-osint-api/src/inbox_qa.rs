//! Authenticated Inbox QA admission and reads over private Embedded IPC.

mod analysis_evidence;
mod comparison;
pub mod context;
mod conversation;
pub mod decision;
mod general_jobs;
mod metrics;
mod question;
mod readiness;
mod triage;

pub(crate) use triage::related_activity_request;

pub use readiness::validated_summary_finding;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Duration;

use argos_osint_core::nlp;
use argos_osint_core::nlp::conversation::Context as ConversationContext;
use argos_osint_core::nlp::conversation::Interval;
use argos_osint_core::storage::analysis;
use argos_osint_core::storage::inbox_qa as store;
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::tx::TxError;
use axum::http::StatusCode;
use fleetworks_contracts::analysis::{AnalysisScope, DatasetKey};
use fleetworks_contracts::chat::is_inbox_notification_question;
use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::chat::ChatSourceReference;
use fleetworks_contracts::chat::QaAvailabilityReason;
use fleetworks_contracts::chat::QaCancelRequest;
use fleetworks_contracts::chat::QaDeleteThreadRequest;
use fleetworks_contracts::chat::QaEventPage;
use fleetworks_contracts::chat::QaEventQuery;
use fleetworks_contracts::chat::QaEvidenceProvenance;
use fleetworks_contracts::chat::QaFinding;
use fleetworks_contracts::chat::QaGeneratorSettings;
use fleetworks_contracts::chat::QaInboxNotificationTopic;
use fleetworks_contracts::chat::QaMeasurement;
use fleetworks_contracts::chat::QaMeasurementUnit;
use fleetworks_contracts::chat::QaModelTarget;
use fleetworks_contracts::chat::QaOpenThreadRequest;
use fleetworks_contracts::chat::QaPhase;
use fleetworks_contracts::chat::QaRelatedActivity;
use fleetworks_contracts::chat::QaSettings;
use fleetworks_contracts::chat::QaSettingsUpdate;
use fleetworks_contracts::chat::QaStartupStage;
use fleetworks_contracts::chat::QaThread;
use fleetworks_contracts::chat::QaThreadScope;
use fleetworks_contracts::chat::QaTurn;
use fleetworks_contracts::chat::QaTurnRequest;
use fleetworks_contracts::chat::QaTurnState;
use fleetworks_contracts::chat::INBOX_QA_V2_FEATURE;
use fleetworks_contracts::chat::QA_MAX_FINDINGS;
use fleetworks_contracts::chat::QA_MAX_WORDS;
use fleetworks_contracts::context::CredentialPurpose;
use fleetworks_contracts::context::MutationContext;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::qa_worker::QaClarification;
use fleetworks_contracts::qa_worker::QaDialogueExchange;
use fleetworks_contracts::qa_worker::QaDialogueKind;
use fleetworks_contracts::qa_worker::QaPassage;
use fleetworks_contracts::qa_worker::QaWorkerDialogue;
use fleetworks_contracts::qa_worker::QaWorkerRequest;
use fleetworks_contracts::qa_worker::QA_MAX_DIALOGUE_MESSAGE_BYTES;
use fleetworks_contracts::qa_worker::QA_MAX_VISIBLE_WORDS;
use fleetworks_contracts::qa_worker::QA_OPERATIONAL_OBSERVATIONS_INTRODUCTION;
use fleetworks_contracts::readiness::ReadinessCheckId;
use futures_util::StreamExt;
use tokio::sync::watch;
use tokio::sync::Notify;
use tokio::sync::Semaphore;
use tokio::time::Instant;

use self::question::Question;
use crate::actor_search::SearchClient;
use crate::host_metrics::SharedSampler;
use crate::operational_logs::QaJobLogExcerpt;
use crate::request_context::ContextFailure;
use crate::request_context::ResolvedRequest;
use crate::workstation;
use crate::workstation::ReadinessOwners;
use crate::ApiError;
use crate::ApiState;

pub(crate) const FEATURE: &str = INBOX_QA_V2_FEATURE;

const MAX_ADMISSION_FRESHNESS_RETRIES: usize = 4;
const ADMISSION_FRESHNESS_BACKOFF: Duration = Duration::from_millis(50);
const MAX_REUSED_HEALTH_AGE_MS: i64 = 250;
const MAX_SUMMARY_PASSAGES: usize = 6;
const JOB_LOG_TAIL_DEADLINE: Duration = Duration::from_secs(1);
const DISABLED_REFRESH_INTERVAL: Duration = Duration::from_secs(20);

/// Cancellation remains observable to subscribers that join after it was raised.
#[derive(Clone)]
pub struct CancellationToken(watch::Sender<bool>);

impl CancellationToken {
    #[must_use]
    pub fn new() -> Self {
        Self(watch::channel(false).0)
    }

    pub fn cancel(&self) {
        self.0.send_replace(true);
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    pub async fn cancelled(&self) {
        let _ = self.0.subscribe().wait_for(|canceled| *canceled).await;
    }
}

impl Default for CancellationToken {
    fn default() -> Self {
        Self::new()
    }
}

/// The selected Embedded companion's redacted startup observation.
#[derive(Clone)]
pub struct QaRuntimeAvailability(
    watch::Sender<Option<GenerationAvailability>>,
    Option<Arc<context::Observer>>,
    Option<Arc<Notify>>,
);

#[derive(Clone, Copy)]
struct GenerationAvailability {
    generation: i64,
    observation: Option<StartupObservation>,
    model: Option<QaModelTarget>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StartupObservation {
    Progress(QaStartupStage),
    Failure(QaAvailabilityReason),
}

impl Default for QaRuntimeAvailability {
    fn default() -> Self {
        Self(watch::channel(None).0, None, None)
    }
}

impl QaRuntimeAvailability {
    /// Report a failure or clear it after successful startup for an enablement generation.
    pub fn record(&self, generation: i64, reason: Option<QaAvailabilityReason>) {
        self.publish(generation, reason.map(StartupObservation::Failure));
        if let Some(reason) = reason {
            self.record_generator(
                generation,
                context::GeneratorState::Unavailable,
                Some(reason),
            );
        }
    }

    pub(crate) fn with_context(mut self, observer: Arc<context::Observer>) -> Self {
        self.1 = Some(observer);
        self
    }

    pub(crate) fn with_wake(mut self, wake: Arc<Notify>) -> Self {
        self.2 = Some(wake);
        self
    }

    fn notify_refresh(&self) {
        if let Some(wake) = &self.2 {
            wake.notify_one();
        }
    }

    /// Record a generator whose lease and ready handshake were confirmed.
    pub fn record_resident(&self, generation: i64) {
        self.record_generator(generation, context::GeneratorState::Ready, None);
    }

    /// Record a generator confirmed to have exited.
    pub fn record_unloaded(&self, generation: i64) {
        self.record_generator(generation, context::GeneratorState::Unloaded, None);
    }

    fn record_generator(
        &self,
        generation: i64,
        state: context::GeneratorState,
        reason: Option<QaAvailabilityReason>,
    ) {
        if self
            .0
            .borrow()
            .is_some_and(|current| current.generation > generation)
        {
            return;
        }
        if let Some(observer) = &self.1 {
            observer.record_generator(generation, state, reason);
        }
        self.notify_refresh();
    }

    /// Report progress of the current supervised worker startup attempt.
    pub fn record_stage(&self, generation: i64, stage: QaStartupStage) {
        self.publish(generation, Some(StartupObservation::Progress(stage)));
    }

    /// Clear abandoned progress while preserving the latest startup diagnosis.
    pub fn clear_stage(&self, generation: i64) {
        let mut changed = false;
        self.0.send_modify(|current| {
            if let Some(current) = current.as_mut() {
                if current.generation == generation
                    && matches!(current.observation, Some(StartupObservation::Progress(_)))
                {
                    current.observation = None;
                    changed = true;
                }
            }
        });
        if changed {
            self.notify_refresh();
        }
    }

    /// Report the automatically selected model for the current generation.
    pub fn record_model(&self, generation: i64, model: QaModelTarget) {
        self.update(generation, |state| state.model = Some(model));
    }

    /// Return the recorded startup failure diagnosis for `generation`, if any.
    #[must_use]
    pub fn failure_reason(&self, generation: i64) -> Option<QaAvailabilityReason> {
        match self.observe(generation) {
            Some(StartupObservation::Failure(reason)) => Some(reason),
            _ => None,
        }
    }

    fn model(&self, generation: i64) -> Option<QaModelTarget> {
        self.0
            .borrow()
            .filter(|current| current.generation == generation)
            .and_then(|current| current.model)
    }

    fn ready_model(&self, generation: i64) -> Option<QaModelTarget> {
        self.0
            .borrow()
            .filter(|current| current.generation == generation && current.observation.is_none())
            .and_then(|current| current.model)
    }

    fn publish(&self, generation: i64, observation: Option<StartupObservation>) {
        self.update(generation, |state| state.observation = observation);
    }

    fn update(&self, generation: i64, update: impl FnOnce(&mut GenerationAvailability)) {
        let mut updated = false;
        self.0.send_modify(|current| {
            if current.is_some_and(|previous| previous.generation > generation) {
                return;
            }
            if current.is_none_or(|previous| previous.generation < generation) {
                *current = Some(GenerationAvailability {
                    generation,
                    observation: None,
                    model: None,
                });
            }
            if let Some(state) = current.as_mut() {
                update(state);
                updated = true;
            }
        });
        if updated {
            self.notify_refresh();
        }
    }

    fn observe(&self, generation: i64) -> Option<StartupObservation> {
        self.0
            .borrow()
            .filter(|current| current.generation == generation)
            .and_then(|current| current.observation)
    }
}

/// Every active long poll on a target shares a single backend subscription.
struct EventWake {
    revision: watch::Sender<i64>,
    waiters: watch::Sender<EventWaitCounts>,
    observer: OnceLock<()>,
}

#[derive(Clone, Copy, Default)]
struct EventWaitCounts {
    polls: usize,
    refreshers: usize,
}

impl EventWaitCounts {
    fn active(self) -> bool {
        self.polls > 0 || self.refreshers > 0
    }

    fn counter(&mut self, kind: EventWaitKind) -> &mut usize {
        match kind {
            EventWaitKind::Poll => &mut self.polls,
            EventWaitKind::Refresh => &mut self.refreshers,
        }
    }
}

#[derive(Clone, Copy)]
enum EventWaitKind {
    Poll,
    Refresh,
}

impl EventWake {
    fn new() -> Self {
        Self {
            revision: watch::channel(0).0,
            waiters: watch::channel(EventWaitCounts::default()).0,
            observer: OnceLock::new(),
        }
    }

    fn subscribe(&self, repo: &Repository, kind: EventWaitKind) -> EventWaiter<'_> {
        let revision = self.revision.subscribe();
        self.waiters
            .send_modify(|counts| *counts.counter(kind) += 1);
        self.observer.get_or_init(|| {
            tokio::spawn(observe_events(
                repo.clone(),
                self.waiters.subscribe(),
                self.revision.clone(),
            ));
        });
        EventWaiter {
            wake: self,
            revision,
            kind,
        }
    }
}

struct EventWaiter<'a> {
    wake: &'a EventWake,
    revision: watch::Receiver<i64>,
    kind: EventWaitKind,
}

impl Drop for EventWaiter<'_> {
    fn drop(&mut self) {
        self.wake
            .waiters
            .send_modify(|counts| *counts.counter(self.kind) -= 1);
    }
}

async fn observe_events(
    repo: Repository,
    mut waiters: watch::Receiver<EventWaitCounts>,
    revision: watch::Sender<i64>,
) {
    const FALLBACK: Duration = Duration::from_millis(200);
    const RESAMPLE: Duration = Duration::from_secs(1);
    while waiters.wait_for(|counts| counts.active()).await.is_ok() {
        let mut live = tokio::select! {
            result = tokio::time::timeout(FALLBACK, store::event_changes(&repo)) => result.ok().and_then(Result::ok),
            _ = waiters.wait_for(|counts| !counts.active()) => continue,
        };
        let mut next_sample = Instant::now();
        loop {
            let counts = *waiters.borrow_and_update();
            if !counts.active() {
                break;
            }
            let delay = match (counts.polls > 0, live.is_some()) {
                (true, true) => RESAMPLE,
                (true, false) => FALLBACK,
                (false, true) => Duration::from_secs(5),
                (false, false) => Duration::from_secs(2),
            };
            let notice = async {
                if let Some(stream) = live.as_mut() {
                    stream.next().await
                } else {
                    std::future::pending().await
                }
            };
            tokio::select! {
                changed = waiters.changed() => {
                    if changed.is_err() { return; }
                    next_sample = next_sample.min(Instant::now() + FALLBACK);
                }
                _ = tokio::time::sleep_until(next_sample) => {
                    // Subscribe before the first read; periodically resample a quiet connection.
                    let sample = tokio::time::timeout(FALLBACK, store::event_revision(&repo)).await;
                    if let Ok(Ok(sample)) = sample {
                        wake_at(&revision, sample);
                    }
                    next_sample = Instant::now() + delay;
                }
                notice = notice => match notice {
                    Some(Ok(sample)) => wake_at(&revision, sample),
                    _ => {
                        live = None;
                        next_sample = Instant::now();
                    }
                },
            }
        }
    }
}

fn wake_at(revision: &watch::Sender<i64>, sample: i64) {
    revision.send_if_modified(|current| {
        if sample <= *current {
            return false;
        }
        *current = sample;
        true
    });
}

#[derive(Clone)]
pub(crate) struct QaTarget {
    readiness: Option<ReadinessOwners>,
    search: Option<SearchClient>,
    sampler: Option<SharedSampler>,
    subscribers: Arc<Semaphore>,
    events: Arc<EventWake>,
    probes: Arc<Semaphore>,
    context: Option<Arc<context::Observer>>,
    refresh_wake: Arc<Notify>,
}

impl QaTarget {
    pub(crate) fn new(readiness: Option<ReadinessOwners>, search: Option<SearchClient>) -> Self {
        Self {
            readiness,
            search,
            sampler: None,
            subscribers: Arc::new(Semaphore::new(8)),
            events: Arc::new(EventWake::new()),
            probes: Arc::new(Semaphore::new(4)),
            context: None,
            refresh_wake: Arc::new(Notify::new()),
        }
    }

    pub(crate) fn wake_handle(&self) -> Arc<Notify> {
        Arc::clone(&self.refresh_wake)
    }

    pub(crate) fn wake_refresh(&self) {
        self.refresh_wake.notify_one();
    }

    #[cfg(all(test, unix, feature = "embedded"))]
    pub(crate) fn refresher_count(&self) -> usize {
        self.events.waiters.borrow().refreshers
    }

    pub(crate) fn with_context(mut self, observer: Arc<context::Observer>) -> Self {
        self.context = Some(observer);
        self
    }

    pub(crate) fn with_metrics(mut self, sampler: SharedSampler) -> Self {
        self.sampler = Some(sampler);
        self
    }

    async fn observe(
        &self,
        state: &ApiState,
        generation: i64,
        boundary: i64,
        admission: bool,
    ) -> Result<Option<store::HealthSample>, ApiError> {
        if self.readiness.is_none() {
            return Err(current_health_unavailable());
        }
        let publisher = argos_osint_core::store::new_id();
        match store::claim_health(&state.repo, &publisher, generation, boundary, admission)
            .await
            .map_err(storage_error)?
        {
            store::HealthClaim::Ready(sample) => Ok(Some(sample)),
            store::HealthClaim::Pending => Ok(None),
            store::HealthClaim::Probe(boundary) => {
                // The durable claim outlives a disconnected or timed-out IPC reader.
                let target = self.clone();
                let state = state.clone();
                tokio::spawn(async move {
                    target
                        .probe_health(&state, &publisher, generation, boundary)
                        .await
                })
                .await
                .map_err(|_| current_health_unavailable())?
            }
        }
    }

    async fn probe_health(
        &self,
        state: &ApiState,
        publisher: &str,
        generation: i64,
        boundary: i64,
    ) -> Result<Option<store::HealthSample>, ApiError> {
        let observation = async {
            let readiness = self
                .readiness
                .as_ref()
                .ok_or_else(current_health_unavailable)?;
            let Some((at, facts, checks)) =
                workstation::qa_snapshot(state, readiness, self.search.as_ref(), boundary).await
            else {
                return Ok(None);
            };
            let sample = store::HealthSample {
                sampled_at_ms: at.timestamp_millis(),
                facts: facts
                    .into_iter()
                    .map(|(id, label, status, reason)| store::HealthFact {
                        id: id.to_owned(),
                        label: label.to_owned(),
                        status: status.to_owned(),
                        explanation: String::new(),
                        reason: (!reason.is_empty()).then(|| reason.to_owned()),
                    })
                    .collect(),
            };
            let published = store::put_health(&state.repo, publisher, generation, &sample)
                .await
                .map_err(storage_error)?;
            if let Some(observer) = self.context.as_ref().filter(|_| published) {
                observer.record_readiness(&checks);
            }
            Ok(published.then_some(sample))
        };
        let result = tokio::time::timeout(Duration::from_millis(3_500), observation)
            .await
            .unwrap_or_else(|_| Err(current_health_unavailable()));
        if !matches!(&result, Ok(Some(_))) {
            let _ = tokio::time::timeout(
                Duration::from_millis(500),
                store::abandon_health(&state.repo, publisher),
            )
            .await;
        }
        result
    }

    pub(crate) async fn refresh(&self, state: &ApiState, stop: &CancellationToken) {
        if self.readiness.is_none() {
            return;
        }
        let mut events: Option<EventWaiter<'_>> = None;
        loop {
            let active = tokio::select! {
                () = stop.cancelled() => break,
                active = tokio::time::timeout(Duration::from_secs(4), async {
                    match store::setting(&state.repo).await {
                        Ok(setting) if setting.enabled => {
                            if events.is_none() {
                                events = Some(
                                    self.events.subscribe(&state.repo, EventWaitKind::Refresh),
                                );
                            }
                            let _ = self.observe(state, setting.generation, 0, false).await;
                            true
                        }
                        Ok(_) => {
                            store::replica_stopping(&state.repo).await.unwrap_or(false)
                                || self.events.waiters.borrow().polls > 0
                        }
                        Err(_) => events.is_some(),
                    }
                }) => active.unwrap_or_else(|_| events.is_some()),
            };
            if !active {
                drop(events.take());
                tokio::select! {
                    () = stop.cancelled() => break,
                    () = self.refresh_wake.notified() => {}
                    () = tokio::time::sleep(DISABLED_REFRESH_INTERVAL) => {}
                }
                continue;
            }
            let waiter = events
                .get_or_insert_with(|| self.events.subscribe(&state.repo, EventWaitKind::Refresh));
            tokio::select! {
                () = stop.cancelled() => break,
                () = self.refresh_wake.notified() => {}
                () = async {
                    // Coalesce provisional deltas. Terminal events invalidate the durable
                    // cache; the fallback also retries a failed refresh on a quiet backend.
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let _ = tokio::time::timeout(Duration::from_secs(4), waiter.revision.changed()).await;
                } => {}
            }
        }
    }
}

fn storage_error(error: TxError) -> ApiError {
    if let TxError::Abort(reason) = error {
        match reason.as_str() {
            "inbox_qa:revision" | "inbox_qa:id_conflict" => {
                return ApiError(
                    StatusCode::CONFLICT,
                    "Inbox request or settings revision changed",
                );
            }
            "inbox_qa:busy" | "inbox_qa:active" => {
                return ApiError(StatusCode::TOO_MANY_REQUESTS, "Inbox inference is busy");
            }
            "inbox_qa:threads_full" => {
                return ApiError(StatusCode::CONFLICT, "Inbox saved thread limit reached");
            }
            "inbox_qa:missing" => return crate::missing(),
            "inbox_qa:forbidden" => return ContextFailure::forbidden().into(),
            "inbox_qa:off" => {
                return ApiError(StatusCode::SERVICE_UNAVAILABLE, "Backend inference is off");
            }
            "inbox_qa:freshness" => return current_health_unavailable(),
            "inbox_qa:generator_unavailable" => return generator_unavailable(),
            _ => {}
        }
    }
    ApiError(
        StatusCode::SERVICE_UNAVAILABLE,
        "Backend inference is unavailable",
    )
}

fn settings_storage_error(stage: &'static str, error: TxError) -> ApiError {
    let class = match &error {
        TxError::Db(_) => store::storage_error_kind(&error),
        TxError::Contention { .. } => "contention",
        TxError::Abort(reason)
            if matches!(reason.as_str(), "inbox_qa:forbidden" | "inbox_qa:revision") =>
        {
            return storage_error(error);
        }
        TxError::Abort(_) => "transaction_abort",
        TxError::PublisherStopped => "publisher_stopped",
        TxError::PublisherDropped => "publisher_dropped",
    };
    tracing::warn!(
        qa_settings_stage = stage,
        qa_settings_error = class,
        "Inbox settings storage error"
    );
    storage_error(error)
}

fn generator_unavailable() -> ApiError {
    ApiError(
        StatusCode::SERVICE_UNAVAILABLE,
        "Assistant generator is unavailable",
    )
}

fn current_health_unavailable() -> ApiError {
    ApiError(
        StatusCode::SERVICE_UNAVAILABLE,
        "Current backend health could not be verified",
    )
}

fn require(
    context: &ResolvedRequest,
    permission: Permission,
    mutation: Option<&MutationContext>,
) -> Result<store::Actor, ApiError> {
    let authorized_purpose = context.purpose() == CredentialPurpose::Native
        || (context.purpose() == CredentialPurpose::Operator
            && permission == Permission::ManageInboxQa);
    if !authorized_purpose || !context.permits(permission) {
        return Err(ContextFailure::forbidden().into());
    }
    let registered = context.registered()?;
    if mutation.is_some_and(|expected| {
        expected.registration_id != registered.registration_id
            || expected.expected_registration_revision != registered.registration_revision
            || expected.expected_context_revision != registered.context_revision
    }) {
        return Err(ContextFailure::changed().into());
    }
    Ok(store::Actor::new(
        context.scope_id().to_owned(),
        context.credential_id().to_owned(),
        context.access_epoch().to_owned(),
        registered.clone(),
    ))
}

async fn settings_value(
    state: &ApiState,
    context: &ResolvedRequest,
    setting: store::Setting,
    availability: Option<&QaRuntimeAvailability>,
) -> Result<QaSettings, ApiError> {
    let observation =
        availability.and_then(|availability| availability.observe(setting.generation));
    let (startup_stage, reason) = match observation {
        Some(StartupObservation::Progress(stage)) => (Some(stage), None),
        Some(StartupObservation::Failure(reason)) => (None, Some(reason)),
        None => (None, None),
    };
    let ready_model =
        availability.and_then(|availability| availability.ready_model(setting.generation));
    let phase = if setting.enabled {
        if ready_model.is_some()
            && store::replica_present(&state.repo, setting.generation)
                .await
                .map_err(storage_error)?
        {
            QaPhase::Ready
        } else if startup_stage.is_some()
            || reason.is_none()
                && chrono::Utc::now().timestamp_millis() - setting.changed_at_ms < 15_000
        {
            QaPhase::Starting
        } else {
            QaPhase::Unavailable
        }
    } else if store::replica_stopping(&state.repo)
        .await
        .map_err(|error| settings_storage_error("observe_stopping", error))?
    {
        QaPhase::Stopping
    } else {
        QaPhase::Off
    };
    let startup_stage = match phase {
        QaPhase::Starting if startup_stage.is_some() => startup_stage,
        QaPhase::Off | QaPhase::Starting | QaPhase::Unavailable if availability.is_some() => {
            match state.workspace_root.as_deref() {
                Some(root) => pack_progress(root).await,
                None => None,
            }
        }
        _ => None,
    };
    context.revalidate(&state.repo).await?;
    let mut settings = QaSettings::new(
        setting.enabled,
        phase,
        u64::try_from(setting.revision).unwrap_or_default(),
        u64::try_from(setting.generation).unwrap_or_default(),
        context.permits(Permission::ManageInboxQa),
    );
    if phase == QaPhase::Unavailable {
        settings.availability_reason = reason;
    }
    settings.startup_stage = startup_stage;
    let model = availability.and_then(|availability| availability.model(setting.generation));
    settings.model_target = model.unwrap_or(match setting.generator_preference.explicit_target() {
        Some(QaModelTarget::Gpt2Medium) => QaModelTarget::Gpt2Medium,
        _ => QaModelTarget::Gpt2Small,
    });
    settings.generator = Some(QaGeneratorSettings::new(
        setting.generator_preference,
        ready_model.filter(|_| phase == QaPhase::Ready),
        phase,
        settings.availability_reason,
    ));
    settings.supports_next_routes = availability.is_some();
    settings.supports_threads = availability.is_some();
    settings.supports_guided_inbox = availability.is_some();
    settings.supports_thread_deletion = availability.is_some();
    Ok(settings)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn pack_progress(root: &Path) -> Option<QaStartupStage> {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || read_pack_progress(&root))
        .await
        .ok()
        .flatten()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
async fn pack_progress(_root: &Path) -> Option<QaStartupStage> {
    None
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn read_pack_progress(root: &Path) -> Option<QaStartupStage> {
    use std::fs::{self, OpenOptions};
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Marker {
        stage: QaStartupStage,
    }

    const MAX_BYTES: u64 = 128;
    const MAX_AGE: Duration = Duration::from_secs(15 * 60);

    // SAFETY: geteuid has no arguments or memory side effects.
    let uid = unsafe { libc::geteuid() };
    let directory = fs::symlink_metadata(root).ok()?;
    if !directory.is_dir() || directory.uid() != uid || directory.mode() & 0o777 != 0o700 {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.join("qa-pack-progress.json"))
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file()
        || metadata.uid() != uid
        || metadata.mode() & 0o777 != 0o600
        || metadata.nlink() != 1
        || !(1..=MAX_BYTES).contains(&metadata.len())
        || metadata.modified().ok()?.elapsed().ok()? > MAX_AGE
    {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let marker: Marker = serde_json::from_slice(&bytes).ok()?;
    matches!(
        marker.stage,
        QaStartupStage::DownloadingPack | QaStartupStage::VerifyingPack
    )
    .then_some(marker.stage)
}

pub(crate) async fn settings_request(
    state: &ApiState,
    context: &ResolvedRequest,
    availability: Option<&QaRuntimeAvailability>,
) -> Result<QaSettings, ApiError> {
    require(context, Permission::ReadBackend, None)?;
    let settings = store::setting(&state.repo).await.map_err(storage_error)?;
    settings_value(state, context, settings, availability).await
}

pub(crate) async fn update_request(
    state: &ApiState,
    context: &ResolvedRequest,
    request: QaSettingsUpdate,
    availability: Option<&QaRuntimeAvailability>,
) -> Result<QaSettings, ApiError> {
    let actor = require(context, Permission::ManageInboxQa, Some(&request.context))?;
    let revision = i64::try_from(request.expected_revision).map_err(|_| crate::bad())?;
    context.revalidate(&state.repo).await?;
    let update = store::SettingUpdate {
        enabled: request.enabled,
        generator_preference: request.generator_preference,
        decision_preference: None,
    };
    let setting = store::update(&state.repo, &actor, revision, update)
        .await
        .map_err(|error| settings_storage_error("write_setting", error))?;
    settings_value(state, context, setting, availability).await
}

pub(crate) async fn submit_request(
    state: &ApiState,
    context: &ResolvedRequest,
    target: &QaTarget,
    availability: &QaRuntimeAvailability,
    request: QaTurnRequest,
) -> Result<QaTurn, ApiError> {
    let response_started_at_ms = chrono::Utc::now().timestamp_millis();
    let actor = require(
        context,
        Permission::SubmitInteractive,
        Some(&request.context),
    )?;
    request.validate().map_err(|_| crate::bad())?;
    let thread = request.thread.as_ref();
    if let Some(thread) = thread {
        if request.source.as_ref() != thread.source() {
            return Err(crate::bad());
        }
        let permission = thread_permission(
            thread.source(),
            context.permits(Permission::ReadWorkstationActivity),
        );
        if !context.permits(permission) {
            return Err(ContextFailure::forbidden().into());
        }
    }
    let vigil_id = thread.and_then(QaThreadScope::vigil_observation_id);
    if request
        .source
        .as_ref()
        .is_some_and(|source| source.kind == ChatSourceKind::VigilObservation)
    {
        let id = vigil_id.ok_or_else(crate::bad)?;
        crate::local_dispatch::watch_dispatch::exact_observation(state, context, id).await?;
    }
    let general = thread == Some(&QaThreadScope::General);
    if general && request.next_route.is_none() && request.starter.is_none() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Choose a suggested General question",
        ));
    }
    if general
        && request.inbox_notifications.as_ref().is_some_and(|groups| {
            groups.iter().any(|group| {
                let permission = match group.topic {
                    QaInboxNotificationTopic::Jobs => Permission::ReadWorkstationActivity,
                    _ => Permission::ReadBackend,
                };
                !context.permits(permission)
            })
        })
    {
        return Err(ContextFailure::forbidden().into());
    }
    context.revalidate(&state.repo).await?;
    let compare_job = !general
        && request
            .next_route
            .as_ref()
            .is_some_and(|route| route.route_id == decision::COMPARE_JOB_ROUTE);
    let index_history = !general
        && request
            .next_route
            .as_ref()
            .is_some_and(|route| route.route_id == decision::INDEX_HISTORY_ROUTE);
    let routing_question = &request.question;
    let intent = if vigil_id.is_some() {
        Question::ExplainSelected
    } else if thread
        .and_then(QaThreadScope::analysis_finding_id)
        .is_some()
    {
        if question::finding_topic(routing_question).is_some() {
            Question::ExplainSelected
        } else {
            Question::Unsupported
        }
    } else if compare_job {
        Question::ContextStatus(ChatSourceKind::Job)
    } else if index_history {
        Question::ReadinessExplanation(ReadinessCheckId::ActorSearch)
    } else if general {
        question::classify_general(routing_question)
    } else if let Some(source) = thread.and_then(QaThreadScope::source) {
        question::classify_source(routing_question, source)
    } else {
        question::classify_with_source(
            routing_question,
            request.source.as_ref().map(|source| source.kind),
        )
    };
    let ignores_attachment = thread.is_none()
        && request.source.as_ref().is_some_and(|source| {
            conversation::ignores_selected_source(&request.question, intent, source)
        });
    let selected = request.source.as_ref().filter(|_| !ignores_attachment);
    require_evidence_permission(context, intent, selected, general)?;
    require_thread_analysis_revision(state, context, thread).await?;
    let thread_fence =
        store::threads::prepare_admission(&state.repo, &actor, request.thread.as_ref())
            .await
            .map_err(storage_error)?;
    if let Some(turn) = store::replay(&state.repo, &actor, &request)
        .await
        .map_err(storage_error)?
    {
        context.revalidate(&state.repo).await?;
        require_turn_evidence_permission(context, &turn)?;
        return Ok(turn);
    }
    if request.next_route.is_some() {
        store::verify_next_route(&state.repo, &actor, &request)
            .await
            .map_err(storage_error)?;
    }
    let setting = store::setting(&state.repo).await.map_err(storage_error)?;
    if !setting.enabled {
        return Err(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "Backend inference is off",
        ));
    }
    if availability.ready_model(setting.generation).is_none()
        || !store::replica_present(&state.repo, setting.generation)
            .await
            .map_err(storage_error)?
    {
        return Err(generator_unavailable());
    }
    let deadline = Instant::now() + Duration::from_secs(4);
    let features = if thread.is_none() {
        Some(
            nlp::Service::parse_conversation(
                routing_question,
                ConversationContext::workstation(response_started_at_ms),
                deadline,
            )
            .await,
        )
    } else {
        None
    };
    let parsed_question = features.as_ref().and_then(|features| {
        question::parsed_text(routing_question, features, &features.exclusions)
    });
    let compare_previous = vigil_id.is_none()
        && !general
        && (compare_job
            || (thread.is_none() || intent != Question::Unsupported)
                && question::requests_comparison(
                    parsed_question.as_deref().unwrap_or(routing_question),
                ));
    let may_reuse = compare_previous
        || thread.is_none()
            && selected.is_none()
            && (intent != Question::Unsupported || !ignores_attachment)
            && matches!(
                intent,
                Question::JobProgress
                    | Question::ContextStatus(_)
                    | Question::ContextLogs(_)
                    | Question::FollowUp
                    | Question::StatusChecksFollowUp(..)
                    | Question::ChooseSubject
                    | Question::ExplainSelected
                    | Question::Unsupported,
            );
    let read_previous = async {
        if may_reuse {
            store::last_answered_prompt_in_thread(&state.repo, &actor, request.thread.as_ref())
                .await
        } else {
            Ok(None)
        }
    };
    let read_pending = async {
        if features
            .as_ref()
            .is_some_and(|features| features.status == nlp::Status::Complete)
            && may_reuse
            && request.source.is_none()
        {
            store::pending_clarification_in_thread(&state.repo, &actor, request.thread.as_ref())
                .await
        } else {
            Ok(None)
        }
    };
    let (previous, pending) = tokio::time::timeout_at(deadline, async {
        tokio::try_join!(read_previous, read_pending)
    })
    .await
    .map_err(|_| current_health_unavailable())?
    .map_err(storage_error)?;
    let resolved = if let Some(features) = &features {
        conversation::resolve(
            routing_question,
            request.source.as_ref(),
            intent,
            features,
            previous.as_ref().and_then(|prompt| prompt.focus.as_ref()),
            pending.as_ref(),
        )
    } else {
        conversation::Resolution::scoped(intent, selected)
    };
    let mut routed_request = request.clone();
    routed_request.source = resolved.source;
    let contextual = resolved.general_clause.is_some();
    if let Some(general_clause) = resolved.general_clause {
        routed_request.question = general_clause;
    }
    let route_history = index_history.then(|| Interval {
        start_ms: response_started_at_ms - 60 * 60 * 1_000,
        end_ms: response_started_at_ms + 1,
        reference_ms: response_started_at_ms,
        timezone: "UTC".into(),
    });
    let historical = route_history.as_ref().or_else(|| {
        resolved
            .focus
            .as_ref()
            .and_then(|focus| focus.temporal.as_ref())
    });
    let (mut intent, mut used_previous) = (
        if route_history.is_some() {
            routed_request.source.clone_from(&request.source);
            Question::ReadinessExplanation(ReadinessCheckId::ActorSearch)
        } else {
            resolved.intent
        },
        resolved.used_previous_exchange,
    );
    let mut status_check_follow_up = None;
    if used_previous && historical.is_none() && resolved.pending.is_none() {
        if let Some(previous) = &previous {
            if matches!(
                intent,
                Question::ContextStatus(_) | Question::ContextLogs(_) | Question::ExplainSelected
            ) {
                routed_request.question = previous.question.clone();
            }
        }
    } else if matches!(
        intent,
        Question::FollowUp | Question::StatusChecksFollowUp(..)
    ) && resolved.pending.is_none()
    {
        if let Some(follow_up) = resolve_follow_up(&routed_request, intent, previous.as_ref()) {
            intent = follow_up.intent;
            routed_request = follow_up.request;
            used_previous = follow_up.used_previous_exchange;
            status_check_follow_up = follow_up.status_check_follow_up;
        }
    }
    require_evidence_permission(context, intent, routed_request.source.as_ref(), general)?;
    // Reusing the subject lets us fetch a new reading. Only a comparison can
    // also carry a dated observation from the earlier turn into the answer.
    let compare_previous = compare_previous && historical.is_none() && resolved.pending.is_none();
    let observation = comparison_observation(
        compare_previous,
        previous.as_ref(),
        routed_request.source.as_ref(),
        used_previous,
    );
    used_previous |= observation.is_some();
    let previous = previous
        .as_ref()
        .filter(|_| compare_previous && used_previous);
    let runtime = SnapshotRuntime {
        intent,
        contextual,
        job_log_source: attached_job_log_source(
            intent,
            request.source.as_ref(),
            routed_request.source.as_ref(),
            used_previous,
        ),
        generation: setting.generation,
        history_generation: setting.history_generation,
        availability,
        deadline,
        response_started_at_ms,
        used_previous_exchange: used_previous,
        status_check_follow_up,
        previous_observation: observation,
        previous_related_observation: previous
            .filter(|_| thread.is_none())
            .and_then(|previous| previous.related_observation.as_ref()),
        previous_exchange: previous
            .filter(|previous| {
                thread.is_none()
                    && !previous.intervening_turn
                    && context.permits(Permission::ReadBackend)
                    && context.permits(Permission::ReadWorkstationActivity)
                    && previous.question.len() <= QA_MAX_DIALOGUE_MESSAGE_BYTES
            })
            .map(|previous| QaDialogueExchange {
                question: previous.question.clone(),
                reply: previous.reply.clone(),
            }),
        current_question: used_previous
            .then_some(request.question.as_str())
            .filter(|_| !contextual),
        historical,
        focus: resolved.focus.as_ref(),
        pending: resolved.pending.as_ref(),
        parser_status: features.as_ref().map(|features| features.status),
    };
    let mut freshness_retries = 0;
    loop {
        let snapshot = if let Some(id) = vigil_id {
            vigil_snapshot(state, context, &actor, &request, &runtime, id).await?
        } else {
            snapshot(state, context, target, &actor, &routed_request, &runtime).await?
        };
        if let Some(starter) = request.starter.as_deref() {
            if !starter_supported_by_snapshot(starter, &snapshot) {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    "The observation for this question changed",
                ));
            }
        }
        context.revalidate(&state.repo).await?;
        match store::admit_fenced(
            &state.repo,
            &actor,
            &request,
            snapshot.evidence,
            snapshot.metadata,
            setting.generation,
            thread_fence.as_ref(),
        )
        .await
        {
            Ok(turn) => {
                context.revalidate(&state.repo).await?;
                require_turn_evidence_permission(context, &turn)?;
                return Ok(turn);
            }
            Err(TxError::Abort(reason))
                if reason == "inbox_qa:freshness"
                    && freshness_retries < MAX_ADMISSION_FRESHNESS_RETRIES
                    && Instant::now() + ADMISSION_FRESHNESS_BACKOFF < deadline =>
            {
                freshness_retries += 1;
                tokio::time::sleep(ADMISSION_FRESHNESS_BACKOFF).await;
            }
            Err(error) => return Err(storage_error(error)),
        }
    }
}

fn starter_supported_by_snapshot(starter: &str, snapshot: &Snapshot) -> bool {
    let has = |kind: ChatSourceKind, id: Option<&str>| {
        snapshot.evidence.sources.iter().any(|source| {
            source.provenance == Some(QaEvidenceProvenance::Current)
                && source.reference.kind == kind
                && id.is_none_or(|id: &str| source.reference.id == id)
        })
    };
    match starter {
        "notifications" => snapshot
            .metadata
            .conversation
            .inbox_notifications
            .as_ref()
            .is_some_and(|groups| groups.iter().any(|group| group.unread > 0)),
        "unresolved-checks" => snapshot
            .metadata
            .status_check_tally
            .as_ref()
            .is_some_and(|tally| tally.unresolved > 0 || tally.failed > 0),
        "cpu" | "memory" | "disk" => has(ChatSourceKind::HostMetric, Some(starter)),
        "resources" => has(ChatSourceKind::HostMetric, None),
        "catalog" => has(
            ChatSourceKind::Readiness,
            Some(ReadinessCheckId::ActorCatalog.as_str()),
        ),
        "jobs" => has(ChatSourceKind::Job, None) || has(ChatSourceKind::JobCount, None),
        "job-progress" => has(ChatSourceKind::Job, None),
        "running-jobs" | "queued-jobs" => has(ChatSourceKind::JobCount, None),
        "status-checks" | "status" => {
            has(ChatSourceKind::Readiness, None)
                || has(ChatSourceKind::JobCount, None)
                || has(ChatSourceKind::Job, None)
        }
        _ => false,
    }
}

/// Permission governing visibility of an Assistant evidence or thread source kind.
#[must_use]
pub(crate) const fn source_kind_permission(kind: ChatSourceKind) -> Option<Permission> {
    match kind {
        ChatSourceKind::Job
        | ChatSourceKind::Cycle
        | ChatSourceKind::JobCount
        | ChatSourceKind::VigilObservation => Some(Permission::ReadWorkstationActivity),
        ChatSourceKind::Readiness | ChatSourceKind::HostMetric => Some(Permission::ReadBackend),
        _ => None,
    }
}

fn require_evidence_permission(
    context: &ResolvedRequest,
    intent: Question,
    source: Option<&ChatSourceReference>,
    general: bool,
) -> Result<(), ApiError> {
    let activity = context.permits(Permission::ReadWorkstationActivity);
    let backend = context.permits(Permission::ReadBackend);
    let allowed = match intent {
        Question::JobsSummary
        | Question::RunningJobList
        | Question::JobProgress
        | Question::ActiveJob(_)
        | Question::ContextStatus(_)
        | Question::ContextLogs(_) => activity,
        Question::Metric(metric) => match metric {
            question::Metric::Cpu | question::Metric::Memory | question::Metric::Disk => backend,
            _ => activity,
        },
        Question::Summary if general => backend || activity,
        Question::Readiness(_)
        | Question::ReadinessExplanation(_)
        | Question::StatusChecks(_)
        | Question::StatusChecksFollowUp(..)
        | Question::HostResources
        | Question::Configuration
        | Question::Summary => backend,
        _ => backend || activity,
    };
    let source_allowed = source.is_none_or(|source| {
        source_kind_permission(source.kind).is_none_or(|permission| context.permits(permission))
    });
    if allowed && source_allowed {
        Ok(())
    } else {
        Err(ContextFailure::forbidden().into())
    }
}

fn source_permission(context: &ResolvedRequest, source: &ChatSourceReference) -> bool {
    source_kind_permission(source.kind).is_some_and(|permission| context.permits(permission))
}

fn finding_matches_thread(thread: &QaThreadScope, finding: &QaFinding) -> bool {
    if let Some(anchor) = thread.source() {
        return &finding.source == anchor;
    }
    matches!(
        finding.source.kind,
        ChatSourceKind::Readiness
            | ChatSourceKind::HostMetric
            | ChatSourceKind::Job
            | ChatSourceKind::JobCount
    ) && matches!(
        finding.provenance,
        None | Some(QaEvidenceProvenance::Current)
    ) && !finding.label.starts_with("Job log recorded ")
        && finding.label != "Job log (recorded time unavailable)"
        && !finding.text.starts_with("Job log entry (")
}

fn turn_uses_vigil(turn: &QaTurn) -> bool {
    turn.thread
        .as_ref()
        .and_then(QaThreadScope::vigil_observation_id)
        .is_some()
}

fn turn_matches_thread(turn: &QaTurn) -> bool {
    let Some(thread) = &turn.thread else {
        return true;
    };
    if !turn
        .findings
        .iter()
        .all(|finding| finding_matches_thread(thread, finding))
    {
        return false;
    }
    if let Some(anchor) = thread.source() {
        if turn.thinking_sources.iter().any(|source| source != anchor)
            || matches!(&turn.related_activity, Some(QaRelatedActivity::Found { target, .. }) if target != anchor)
        {
            return false;
        }
    }
    if turn.state != QaTurnState::Answered || !turn.findings.is_empty() {
        return true;
    }
    let approved_clarification = turn.reply.as_deref().is_some_and(|reply| {
        [
            QaClarification::Subject,
            QaClarification::Time,
            QaClarification::HistoryUnavailable,
        ]
        .iter()
        .any(|clarification| clarification.approved_replies().contains(&reply))
    });
    approved_clarification
        || thread == &QaThreadScope::General && is_inbox_notification_question(&turn.question)
}

async fn require_analysis_source_revision(
    state: &ApiState,
    owner: &str,
    scope: &AnalysisScope,
) -> Result<(), ApiError> {
    if !matches!(
        scope.dataset,
        DatasetKey::Actors | DatasetKey::Bbk { session_id: None }
    ) {
        // CSV imports and pinned BBK turn prefixes are immutable.
        return Ok(());
    }
    match analysis::dataset_for_scope(&state.repo, owner, scope).await {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(crate::missing()),
        Err(error) if error.downcast_ref::<analysis::ScopeError>().is_some() => {
            Err(crate::missing())
        }
        Err(error) => Err(crate::internal(error)),
    }
}

async fn require_thread_analysis_revision(
    state: &ApiState,
    context: &ResolvedRequest,
    thread: Option<&QaThreadScope>,
) -> Result<(), ApiError> {
    let Some(thread) = thread.filter(|scope| scope.analysis_finding_id().is_some()) else {
        return Ok(());
    };
    let source = thread.source().ok_or_else(crate::missing)?;
    let owner = &context.registered()?.workstation_id;
    let run = analysis::read_run(&state.repo, owner, &source.id)
        .await
        .map_err(crate::internal)?
        .ok_or_else(crate::missing)?;
    require_analysis_source_revision(state, owner, &run.scope).await
}

async fn visible_analysis_revision(
    state: &ApiState,
    context: &ResolvedRequest,
    thread: Option<&QaThreadScope>,
    checked: &mut HashMap<String, bool>,
) -> Result<bool, ApiError> {
    let Some(source) = thread
        .filter(|thread| thread.analysis_finding_id().is_some())
        .and_then(QaThreadScope::source)
    else {
        return Ok(true);
    };
    if let Some(visible) = checked.get(&source.id) {
        return Ok(*visible);
    }
    let visible = match require_thread_analysis_revision(state, context, thread).await {
        Ok(()) => true,
        Err(ApiError(StatusCode::NOT_FOUND, _)) => false,
        Err(error) => return Err(error),
    };
    checked.insert(source.id.clone(), visible);
    Ok(visible)
}

fn require_turn_evidence_permission(
    context: &ResolvedRequest,
    turn: &QaTurn,
) -> Result<(), ApiError> {
    if !turn_matches_thread(turn) {
        return Err(crate::missing());
    }
    let visible = |source: &ChatSourceReference| source_permission(context, source);
    if turn.findings.iter().all(|finding| visible(&finding.source))
        && turn
            .thread
            .as_ref()
            .and_then(QaThreadScope::source)
            .is_none_or(visible)
        && turn.thinking_sources.iter().all(visible)
        && turn
            .next_routes
            .iter()
            .flatten()
            .filter_map(|route| route.source.as_ref())
            .all(visible)
        && match &turn.related_activity {
            Some(QaRelatedActivity::Found { target, .. }) => visible(target),
            _ => true,
        }
    {
        Ok(())
    } else {
        Err(ContextFailure::forbidden().into())
    }
}

fn resolve_follow_up(
    request: &QaTurnRequest,
    intent: Question,
    previous: Option<&store::AnsweredPrompt>,
) -> Option<ResolvedFollowUp> {
    let mut resolved = request.clone();
    if resolved.source.is_some() {
        if intent != Question::FollowUp {
            return None;
        }
        return Some(ResolvedFollowUp {
            intent: Question::ExplainSelected,
            request: resolved,
            used_previous_exchange: false,
            status_check_follow_up: None,
        });
    }
    let previous = previous?;
    if let Question::StatusChecksFollowUp(selection, hinted_count) = intent {
        let summary = previous
            .status_check_summary
            .as_ref()
            .filter(|_| !previous.intervening_turn)?;
        resolved.question.clone_from(&previous.question);
        return Some(ResolvedFollowUp {
            intent: Question::StatusChecks(selection),
            request: resolved,
            used_previous_exchange: true,
            status_check_follow_up: Some(readiness::StatusCheckFollowUp {
                hinted_count,
                previous_tally: previous
                    .status_check_tally
                    .or_else(|| readiness::retained_status_check_tally(summary)),
            }),
        });
    }
    let previous_intent = question::classify_with_source(
        &previous.question,
        previous.subject.as_ref().map(|subject| subject.kind),
    );
    let supported = match previous_intent {
        Question::ContextStatus(_)
        | Question::ContextLogs(_)
        | Question::ExplainSelected
        | Question::JobProgress => previous.subject.is_some(),
        Question::Readiness(_)
        | Question::ReadinessExplanation(_)
        | Question::StatusChecks(_)
        | Question::Metric(_)
        | Question::HostResources
        | Question::JobsSummary
        | Question::RunningJobList
        | Question::Configuration
        | Question::Summary => true,
        _ => false,
    };
    if !supported {
        return None;
    }
    resolved.question.clone_from(&previous.question);
    resolved.source.clone_from(&previous.subject);
    Some(ResolvedFollowUp {
        intent: previous_intent,
        request: resolved,
        used_previous_exchange: true,
        status_check_follow_up: None,
    })
}

fn comparison_observation<'a>(
    requested: bool,
    previous: Option<&'a store::AnsweredPrompt>,
    source: Option<&ChatSourceReference>,
    used_previous: bool,
) -> Option<&'a store::Observation> {
    let previous = previous.filter(|_| requested)?;
    if let Some(source) = source {
        return previous
            .related_observation
            .iter()
            .chain(&previous.observation)
            .find(|observation| source == &observation.source);
    }
    used_previous
        .then_some(previous.observation.as_ref())
        .flatten()
}

struct ResolvedFollowUp {
    intent: Question,
    request: QaTurnRequest,
    used_previous_exchange: bool,
    status_check_follow_up: Option<readiness::StatusCheckFollowUp>,
}

struct Snapshot {
    evidence: store::FrozenEvidence,
    metadata: store::AdmissionMetadata,
}

struct SnapshotRuntime<'a> {
    intent: Question,
    contextual: bool,
    job_log_source: Option<&'a ChatSourceReference>,
    generation: i64,
    history_generation: i64,
    availability: &'a QaRuntimeAvailability,
    deadline: Instant,
    response_started_at_ms: i64,
    used_previous_exchange: bool,
    status_check_follow_up: Option<readiness::StatusCheckFollowUp>,
    previous_observation: Option<&'a store::Observation>,
    previous_related_observation: Option<&'a store::Observation>,
    previous_exchange: Option<QaDialogueExchange>,
    current_question: Option<&'a str>,
    historical: Option<&'a Interval>,
    focus: Option<&'a nlp::conversation::Focus>,
    pending: Option<&'a nlp::conversation::PendingClarification>,
    parser_status: Option<nlp::Status>,
}

fn attached_job_log_source<'a>(
    intent: Question,
    original: Option<&'a ChatSourceReference>,
    resolved: Option<&ChatSourceReference>,
    used_previous: bool,
) -> Option<&'a ChatSourceReference> {
    original.filter(|source| {
        !used_previous
            && source.kind == ChatSourceKind::Job
            && Some(*source) == resolved
            && matches!(
                intent,
                Question::ExplainSelected | Question::ContextLogs(ChatSourceKind::Job)
            )
    })
}

fn dialogue_kind(
    intent: Question,
    has_evidence: bool,
    may_read_backend: bool,
    contextual: bool,
    may_answer_general: bool,
) -> QaDialogueKind {
    match intent {
        Question::Greeting => QaDialogueKind::Greeting,
        Question::Acknowledgement => QaDialogueKind::Acknowledgement,
        Question::Help => QaDialogueKind::Help,
        Question::Recall if may_read_backend => QaDialogueKind::Recall,
        _ if contextual && has_evidence => QaDialogueKind::Contextual,
        _ if has_evidence => QaDialogueKind::Operational,
        _ if contextual || intent == Question::Unsupported && may_answer_general => {
            QaDialogueKind::General
        }
        _ => QaDialogueKind::Clarification,
    }
}

fn limit_visible_evidence(passages: &mut Vec<QaPassage>, sources: &mut Vec<store::Source>) {
    let mut words = 0;
    let mut bytes = 0;
    let retained = passages
        .iter()
        .take(QA_MAX_FINDINGS)
        .take_while(|passage| {
            words += passage.text.split_whitespace().count();
            bytes += passage.text.len();
            words <= QA_MAX_VISIBLE_WORDS && bytes <= QA_MAX_DIALOGUE_MESSAGE_BYTES
        })
        .count();
    passages.truncate(retained);
    sources.truncate(retained);
}

fn job_log_label(excerpt: &QaJobLogExcerpt) -> String {
    excerpt.recorded_at.as_ref().map_or_else(
        || "Job log (recorded time unavailable)".into(),
        |at| {
            format!(
                "Job log recorded {}",
                at.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)
            )
        },
    )
}

fn matched_active_job(
    readings: &general_jobs::Readings,
    query: question::ActiveJobQuery,
) -> Option<&general_jobs::ActiveJob> {
    if !readings.complete {
        return None;
    }
    let mut matching = readings.jobs.iter().filter(|job| {
        query
            .operation
            .is_none_or(|operation| operation.matches(&job.operation))
            && query.state.is_none_or(|state| state == job.state.as_str())
    });
    let job = matching.next()?;
    matching.next().is_none().then_some(job)
}

fn append_job_log_evidence(
    passages: &mut Vec<QaPassage>,
    sources: &mut Vec<store::Source>,
    source: &ChatSourceReference,
    observed_at: chrono::DateTime<chrono::Utc>,
    excerpts: Vec<QaJobLogExcerpt>,
) {
    let introduction = QA_OPERATIONAL_OBSERVATIONS_INTRODUCTION;
    let mut words = introduction.split_whitespace().count();
    let mut bytes = introduction.len();
    for passage in passages.iter() {
        words += passage.text.split_whitespace().count();
        bytes += passage.text.len() + 1;
    }
    for excerpt in excerpts
        .into_iter()
        .take(QA_MAX_FINDINGS.saturating_sub(passages.len()))
    {
        words += excerpt.text.split_whitespace().count();
        bytes += excerpt.text.len() + 1;
        if words > QA_MAX_VISIBLE_WORDS || bytes > QA_MAX_DIALOGUE_MESSAGE_BYTES {
            break;
        }
        let label = job_log_label(&excerpt);
        let opaque_id = format!("passage-{}", passages.len());
        let mut passage = QaPassage::new(opaque_id.clone(), excerpt.text);
        passage.job_log_tail = true;
        passages.push(passage);
        sources.push(store::Source {
            opaque_id,
            reference: source.clone(),
            label,
            observed_at: observed_at.to_rfc3339(),
            provenance: Some(QaEvidenceProvenance::Current),
            measurement: None,
            whole_passage: true,
        });
    }
}

async fn snapshot(
    state: &ApiState,
    context: &ResolvedRequest,
    target: &QaTarget,
    actor: &store::Actor,
    request: &QaTurnRequest,
    runtime: &SnapshotRuntime<'_>,
) -> Result<Snapshot, ApiError> {
    let deadline = runtime.deadline;
    let general = request.thread.as_ref() == Some(&QaThreadScope::General);
    let legacy = request.thread.is_none();
    let needs_probe = request.source.is_some()
        || runtime.historical.is_some()
        || question::is_operational(runtime.intent);
    let _permit = needs_probe
        .then(|| target.probes.try_acquire())
        .transpose()
        .map_err(|_| {
            ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "Backend health observation is busy",
            )
        })?;
    let terminal_boundary = store::freshness_boundary(&state.repo, actor)
        .await
        .map_err(storage_error)?;
    let now = chrono::Utc::now().timestamp_millis();
    // Leave headroom for decoding within the five-second evidence budget.
    let health_boundary = terminal_boundary.max(now - MAX_REUSED_HEALTH_AGE_MS);
    let boundary = terminal_boundary.max(now - 1);
    let intent = runtime.intent;
    let source = request.source.as_ref();
    let finding_id = request
        .thread
        .as_ref()
        .and_then(QaThreadScope::analysis_finding_id);
    if runtime.historical.is_some() {
        return historical_snapshot(state, context, target, actor, request, runtime, boundary)
            .await;
    }
    let asks_for_prior_reason = runtime
        .current_question
        .is_some_and(question::asks_for_prior_reason);
    let explain_job_status = runtime.previous_observation.is_some() || asks_for_prior_reason;
    let product_topic = if intent == Question::ExplainSelected
        && source.is_some_and(|source| source.kind == ChatSourceKind::Job)
    {
        let question = runtime.current_question.unwrap_or(&request.question);
        if finding_id.is_some() {
            question::finding_topic(question)
        } else {
            question::product_topic(question)
        }
    } else {
        None
    };
    let collect_selected_activity = async {
        if finding_id.is_some() && intent != Question::ExplainSelected {
            return Ok(None);
        }
        let Some(source) = source else {
            return Ok(None);
        };
        match source.kind {
            ChatSourceKind::Job | ChatSourceKind::Cycle => {
                let observed_at = observation_start(boundary).await;
                let mut activity = tokio::time::timeout_at(
                    deadline,
                    triage::activity(state, context, source, product_topic, finding_id),
                )
                .await
                .map_err(|_| current_health_unavailable())??;
                if intent == Question::ExplainSelected || explain_job_status {
                    activity
                        .read_failure_reason(state, context, source, deadline)
                        .await;
                }
                Ok(Some((activity, observed_at)))
            }
            ChatSourceKind::Readiness => Ok(None),
            _ => Err(crate::missing()),
        }
    };

    let readiness_source = source.filter(|source| source.kind == ChatSourceKind::Readiness);
    let registration = readiness_source
        .filter(|source| source.id == ReadinessCheckId::Registration.as_str())
        .map(|_| readiness::verified_registration());
    let health_probe = async {
        let required = readiness_source.is_some() && registration.is_none()
            || matches!(
                intent,
                Question::Readiness(_)
                    | Question::ReadinessExplanation(_)
                    | Question::StatusChecks(_)
                    | Question::Summary
            );
        if !context.permits(Permission::ReadBackend) || !required {
            return Ok(None);
        }
        tokio::time::timeout_at(deadline, async {
            loop {
                if let Some(sample) = target
                    .observe(state, runtime.generation, health_boundary, true)
                    .await?
                {
                    return Ok::<_, ApiError>(Some(sample));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .map_err(|_| current_health_unavailable())?
    };
    let collect_job_log_tail = async {
        // A publication question requests computed findings, never raw job logs.
        if general || product_topic.is_some() || finding_id.is_some() {
            return None;
        }
        let source = runtime.job_log_source?;
        let model = runtime.availability.ready_model(runtime.generation)?;
        let observed_at = observation_start(boundary).await;
        let log_deadline = deadline.min(Instant::now() + JOB_LOG_TAIL_DEADLINE);
        let read =
            crate::operational_logs::qa_job_tail(state, context, &source.id, model.input_tokens());
        let excerpts = tokio::time::timeout_at(log_deadline, read)
            .await
            .ok()?
            .ok()?;
        (!excerpts.is_empty()).then_some((source, observed_at, excerpts))
    };
    let collect_general_activity = async {
        if !general || !matches!(intent, Question::Summary | Question::ActiveJob(_)) {
            return general_jobs::Readings::default();
        }
        general_jobs::collect(state, context, boundary, deadline).await
    };
    // Job status and its optional log tail authorize their reads independently.
    let (selected_activity, health, measurements, job_log_tail, general_activity) = tokio::join!(
        collect_selected_activity,
        health_probe,
        metrics::collect_snapshot(
            state,
            context,
            target.sampler.as_ref(),
            intent,
            general,
            boundary,
            deadline
        ),
        collect_job_log_tail,
        collect_general_activity,
    );
    let selected_activity = selected_activity?;
    let job_log_tail = job_log_tail.filter(|_| {
        selected_activity
            .as_ref()
            .is_some_and(|(activity, _)| activity.status != "unknown")
    });
    let health = health.ok().flatten();
    let selected_readiness = match (readiness_source, registration.as_ref()) {
        (Some(source), Some(fact)) => {
            // Registration belongs to this caller, outside the shared health sample.
            let observed_at = observation_start(boundary).await;
            context.revalidate(&state.repo).await?;
            Some((source, fact, observed_at))
        }
        (Some(source), None) => {
            let sample = health.as_ref().ok_or_else(current_health_unavailable)?;
            let fact = sample
                .facts
                .iter()
                .find(|fact| fact.id == source.id)
                .ok_or_else(crate::missing)?;
            let observed_at = chrono::DateTime::from_timestamp_millis(sample.sampled_at_ms)
                .ok_or_else(current_health_unavailable)?;
            Some((source, fact, observed_at))
        }
        (None, _) => None,
    };

    let mut passages = Vec::new();
    let mut sources = Vec::new();
    let mut earliest = None::<chrono::DateTime<chrono::Utc>>;
    let mut push = |reference,
                    label,
                    text,
                    observed_at: chrono::DateTime<chrono::Utc>,
                    measurement,
                    whole_passage| {
        earliest = Some(earliest.map_or(observed_at, |prior| prior.min(observed_at)));
        let opaque_id = format!("passage-{}", passages.len());
        passages.push(QaPassage::new(opaque_id.clone(), text));
        sources.push(store::Source {
            opaque_id,
            reference,
            label,
            observed_at: observed_at.to_rfc3339(),
            provenance: Some(QaEvidenceProvenance::Current),
            measurement,
            whole_passage,
        });
    };
    let mut related_activity = None;
    let mut observed_state = None;
    let mut guidance = None;
    let mut status_check_tally = None;
    let mut diagnose_search = false;
    match intent {
        Question::Readiness(check) | Question::ReadinessExplanation(check) => {
            let explanation = matches!(intent, Question::ReadinessExplanation(_));
            if let Some((sample, fact)) = health.as_ref().and_then(|sample| {
                sample
                    .facts
                    .iter()
                    .find(|fact| {
                        fact.id == check.as_str()
                            && (!explanation
                                || check == ReadinessCheckId::ActorSearch
                                || readiness::has_explanation(fact)
                                || runtime.used_previous_exchange)
                    })
                    .map(|fact| (sample, fact))
            }) {
                let reference =
                    ChatSourceReference::new(ChatSourceKind::Readiness, fact.id.clone())
                        .map_err(|_| crate::bad())?;
                let at = chrono::DateTime::from_timestamp_millis(sample.sampled_at_ms)
                    .ok_or_else(current_health_unavailable)?;
                observed_state = readiness::comparison_state(fact);
                if legacy {
                    guidance = readiness::guidance(fact);
                }
                diagnose_search = explanation && check == ReadinessCheckId::ActorSearch;
                push(
                    reference,
                    readiness::label(fact).to_owned(),
                    if diagnose_search {
                        readiness::diagnostic_answer(fact)
                    } else {
                        readiness::answer(fact)
                    },
                    at,
                    None,
                    explanation,
                );
            }
        }
        Question::StatusChecks(selection) => {
            // This observation belongs to the validated caller, not the shared health sample.
            let registration = readiness::verified_registration();
            if let Some((sample, report)) = health.as_ref().and_then(|sample| {
                readiness::status_check_summary(
                    sample.facts.iter().chain([&registration]),
                    selection,
                    runtime.status_check_follow_up,
                )
                .map(|report| (sample, report))
            }) {
                status_check_tally = Some(report.tally);
                let at = chrono::DateTime::from_timestamp_millis(sample.sampled_at_ms)
                    .ok_or_else(current_health_unavailable)?;
                let reference = ChatSourceReference::new(
                    ChatSourceKind::Readiness,
                    store::STATUS_CHECKS_SOURCE_ID.to_owned(),
                )
                .map_err(|_| crate::bad())?;
                let mut remaining_words =
                    QA_MAX_WORDS.saturating_sub(report.summary.split_whitespace().count());
                push(
                    reference,
                    "Workstation status checks".to_owned(),
                    report.summary,
                    at,
                    None,
                    false,
                );
                for fact in report.details.into_iter().take(QA_MAX_FINDINGS - 1) {
                    let text = readiness::answer(fact);
                    let words = text.split_whitespace().count();
                    if words > remaining_words {
                        continue;
                    }
                    remaining_words -= words;
                    let reference =
                        ChatSourceReference::new(ChatSourceKind::Readiness, fact.id.clone())
                            .map_err(|_| crate::bad())?;
                    push(
                        reference,
                        readiness::label(fact).to_owned(),
                        text,
                        at,
                        None,
                        false,
                    );
                }
            }
        }
        Question::Metric(_) | Question::HostResources | Question::JobsSummary => {
            for (_, mut fact) in measurements {
                if general {
                    fact.add_pressure();
                }
                let reference = ChatSourceReference::new(fact.kind, fact.id.into())
                    .map_err(|_| crate::bad())?;
                push(
                    reference,
                    fact.label.into(),
                    fact.text,
                    fact.observed_at,
                    Some(fact.measurement),
                    false,
                );
            }
        }
        Question::RunningJobList => {
            if let Some(running) = metrics::running_jobs(state, context, boundary, deadline).await {
                let count = running.count;
                let named = running.names.len();
                let noun = if count == 1 { "job" } else { "jobs" };
                let mut text = format!("This workstation has {count} running {noun}.");
                if count > named as u64 {
                    if named == 0 {
                        text.push_str(" Job names are unavailable.");
                    } else {
                        text.push_str(&format!(" Showing {named} with names."));
                    }
                }
                let label = "Running workstation jobs";
                let reference =
                    ChatSourceReference::new(ChatSourceKind::JobCount, "running".into())
                        .map_err(|_| crate::bad())?;
                push(
                    reference,
                    label.to_owned(),
                    text,
                    running.observed_at,
                    Some(QaMeasurement::new(
                        count,
                        QaMeasurementUnit::Jobs,
                        label.to_owned(),
                    )),
                    false,
                );
                for (reference, name) in running.names {
                    let text = format!("“{name}” is running.");
                    push(reference, name, text, running.observed_at, None, false);
                }
            }
        }
        Question::JobProgress => {
            if let Some((source, (activity, at))) = source
                .filter(|source| source.kind == ChatSourceKind::Job)
                .zip(selected_activity.as_ref())
                .filter(|(_, (activity, at))| {
                    activity.status != "unknown" && at.timestamp_millis() > boundary
                })
            {
                observed_state = Some(activity.status);
                push(
                    source.clone(),
                    activity.label.into(),
                    if asks_for_prior_reason && activity.status == "failed" {
                        activity.explanation()
                    } else {
                        activity.progress_explanation(true)
                    },
                    *at,
                    None,
                    false,
                );
            }
        }
        Question::ActiveJob(query) => {
            if let Some(job) = matched_active_job(&general_activity, query) {
                let text = if query.read == question::ActiveJobRead::Progress && !job.has_progress {
                    format!(
                        "{} No verified progress has been recorded for this job.",
                        job.text
                    )
                } else {
                    job.text.clone()
                };
                push(
                    job.source.clone(),
                    job.label.clone(),
                    text,
                    job.observed_at,
                    None,
                    false,
                );
            }
        }
        Question::ContextStatus(kind) | Question::ContextLogs(kind) => {
            if let (Some(source), Some((activity, observed_at))) = (
                source.filter(|source| source.kind == kind),
                &selected_activity,
            ) {
                if matches!(intent, Question::ContextStatus(_)) || runtime.job_log_source.is_some()
                {
                    if activity.status != "unknown" && observed_at.timestamp_millis() > boundary {
                        observed_state = Some(activity.status);
                        push(
                            source.clone(),
                            activity.label.into(),
                            if explain_job_status && activity.status == "failed" {
                                activity.explanation()
                            } else if kind == ChatSourceKind::Job {
                                activity.progress_explanation(false)
                            } else {
                                format!("{} is {}.", activity.label, activity.status)
                            },
                            *observed_at,
                            None,
                            false,
                        );
                    }
                } else {
                    let label = activity.label;
                    let at = observation_start(boundary).await;
                    let counts = tokio::time::timeout_at(
                        deadline,
                        crate::operational_logs::qa_job_counts(state, context, &source.id, at),
                    )
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten();
                    if let Some(counts) = counts {
                        push(
                            source.clone(),
                            format!("{label} logs"),
                            format!(
                                "{label} recorded {} log entries over the last hour, including {} at error severity and {} at warning severity.",
                                counts.total, counts.error, counts.warn,
                            ),
                            at,
                            None,
                            false,
                        );
                    }
                }
            }
        }
        Question::Configuration => {
            // Admission atomically verifies that this Embedded generation is enabled.
            let reference = ChatSourceReference::new(
                ChatSourceKind::Readiness,
                "embedded_inference".to_owned(),
            )
            .map_err(|_| crate::bad())?;
            let ready = store::replica_present(&state.repo, runtime.generation)
                .await
                .map_err(storage_error)?;
            let mut text =
                "This workstation is connected to the Embedded backend. Backend inference is on."
                    .to_owned();
            if ready {
                text.push_str(" The Assistant worker is ready.");
                if let Some(model) = runtime.availability.model(runtime.generation) {
                    use std::fmt::Write as _;
                    let _ = write!(text, " The active model is {}.", model.label());
                }
            } else {
                text.push_str(" The Assistant worker is unavailable.");
            }
            push(
                reference,
                "Backend inference".to_owned(),
                text,
                observation_start(boundary).await,
                None,
                false,
            );
        }
        Question::ExplainSelected => {
            if let Some((source, fact, observed_at)) = selected_readiness {
                observed_state = readiness::comparison_state(fact);
                if legacy {
                    guidance = readiness::guidance(fact);
                }
                diagnose_search = source.id == ReadinessCheckId::ActorSearch.as_str();
                push(
                    source.clone(),
                    readiness::label(fact).to_owned(),
                    readiness::diagnostic_answer(fact),
                    observed_at,
                    None,
                    true,
                );
            } else if let Some((source, (activity, at))) = source.zip(selected_activity.as_ref()) {
                if activity.status != "unknown" && at.timestamp_millis() > boundary {
                    observed_state = Some(activity.status);
                    push(
                        source.clone(),
                        activity.label.into(),
                        activity.explanation(),
                        *at,
                        None,
                        false,
                    );
                }
                // A separate readiness lookup can spend the job observation's
                // freshness budget. An attachment already supplies its subject.
                if let Some(check) = activity.check.filter(|_| {
                    legacy
                        && runtime.job_log_source.is_none()
                        && activity.status != "running"
                        && context.permits(Permission::ReadBackend)
                }) {
                    related_activity = triage::current_status(
                        target,
                        state,
                        runtime.generation,
                        check.as_str(),
                        deadline,
                    )
                    .await;
                }
            }
        }
        Question::Summary if general => {
            let mut jobs_limit = QA_MAX_FINDINGS;
            if let Some(sample) = &health {
                let registration = readiness::verified_registration();
                if let Some(report) = readiness::status_check_summary(
                    sample.facts.iter().chain([&registration]),
                    question::StatusChecks::All,
                    None,
                ) {
                    let at = chrono::DateTime::from_timestamp_millis(sample.sampled_at_ms)
                        .ok_or_else(current_health_unavailable)?;
                    let reference = ChatSourceReference::new(
                        ChatSourceKind::Readiness,
                        store::STATUS_CHECKS_SOURCE_ID.to_owned(),
                    )
                    .map_err(|_| crate::bad())?;
                    push(
                        reference,
                        "Workstation status checks".into(),
                        report.summary,
                        at,
                        None,
                        false,
                    );
                    status_check_tally = Some(report.tally);
                    jobs_limit -= 1;
                }
            }
            if let Some((text, observed_at)) = metrics::host_overview(&measurements) {
                let reference = ChatSourceReference::new(
                    ChatSourceKind::HostMetric,
                    "resource_pressure".into(),
                )
                .map_err(|_| crate::bad())?;
                push(
                    reference,
                    "API host resource pressure".into(),
                    text,
                    observed_at,
                    None,
                    false,
                );
                jobs_limit -= 1;
            }
            let sampled = !general_activity.complete || general_activity.jobs.len() > jobs_limit;
            for (index, job) in general_activity.jobs.iter().take(jobs_limit).enumerate() {
                let status = job.overview_text();
                let text = if sampled && index == 0 {
                    format!("Active job sample. {status}")
                } else {
                    status
                };
                push(
                    job.source.clone(),
                    job.label.clone(),
                    text,
                    job.observed_at,
                    None,
                    false,
                );
            }
        }
        Question::Summary => {
            if let Some(sample) = health.as_ref().filter(|sample| !sample.facts.is_empty()) {
                let at = chrono::DateTime::from_timestamp_millis(sample.sampled_at_ms)
                    .ok_or_else(current_health_unavailable)?;
                // Two complete current passages bind the same mixed overview
                // through planning, publication, and evidence fallback.
                let mixed = if legacy
                    && !runtime.contextual
                    && !question::asks_for_readiness_blockers(&request.question)
                {
                    readiness::mixed_summary_facts(&sample.facts)
                } else {
                    None
                };
                let facts = mixed.map_or_else(
                    || {
                        let mut facts = sample
                            .facts
                            .iter()
                            .filter(|fact| {
                                !matches!(fact.status.as_str(), "not applicable" | "not_applicable")
                            })
                            .collect::<Vec<_>>();
                        facts.sort_by_key(|fact| readiness::priority(fact));
                        facts
                    },
                    Vec::from,
                );
                for fact in facts.into_iter().take(MAX_SUMMARY_PASSAGES) {
                    let reference =
                        ChatSourceReference::new(ChatSourceKind::Readiness, fact.id.clone())
                            .map_err(|_| crate::bad())?;
                    push(
                        reference,
                        readiness::label(fact).to_owned(),
                        readiness::answer(fact),
                        at,
                        None,
                        mixed.is_none(),
                    );
                }
            }
        }
        Question::Greeting
        | Question::Acknowledgement
        | Question::Help
        | Question::FollowUp
        | Question::StatusChecksFollowUp(..)
        | Question::ChooseSubject
        | Question::Recall
        | Question::Unsupported => {}
    }
    if general
        && matches!(intent, Question::Summary | Question::ActiveJob(_))
        && general_activity.complete
        && general_activity.jobs.is_empty()
    {
        if let Some(at) = general_activity.observed_at {
            let label = "Active workstation jobs";
            let reference = ChatSourceReference::new(ChatSourceKind::JobCount, "active".into())
                .map_err(|_| crate::bad())?;
            push(
                reference,
                label.into(),
                "No active jobs were observed for this workstation.".into(),
                at,
                Some(QaMeasurement::new(0, QaMeasurementUnit::Jobs, label.into())),
                false,
            );
        }
    }
    let related_observation =
        if legacy && diagnose_search && context.permits(Permission::ReadWorkstationActivity) {
            let related = triage::indexing_activity(
                state,
                context,
                runtime.previous_related_observation,
                deadline,
            )
            .await;
            match related {
                Some((source, activity)) => {
                    let at = observation_start(boundary).await;
                    let observation = store::Observation {
                        source: source.clone(),
                        observed_at: at.to_rfc3339(),
                        value: store::ObservationValue::State(activity.status.into()),
                    };
                    push(
                        source,
                        activity.label.into(),
                        activity.explanation(),
                        at,
                        None,
                        false,
                    );
                    Some(observation)
                }
                None => None,
            }
        } else {
            None
        };
    if runtime.contextual || general {
        limit_visible_evidence(&mut passages, &mut sources);
    }
    let observation = if intent == Question::RunningJobList {
        None
    } else {
        let primary = if related_observation.is_some() {
            &sources[..sources.len().min(1)]
        } else {
            sources.as_slice()
        };
        comparison::single_observation(primary, observed_state)
    };
    let related_comparison = runtime
        .previous_related_observation
        .zip(related_observation.as_ref())
        .is_some_and(|(previous, current)| {
            comparison::append_index_job(previous, current, &mut passages, &mut sources)
        });
    if !related_comparison {
        if let Some((previous, current)) = runtime.previous_observation.zip(observation.as_ref()) {
            if selected_activity
                .as_ref()
                .is_some_and(|(activity, _)| activity.check == Some(ReadinessCheckId::ActorSearch))
            {
                comparison::append_index_job(previous, current, &mut passages, &mut sources);
            } else {
                comparison::append(previous, current, &mut passages, &mut sources);
            }
        }
    }
    if runtime.contextual {
        limit_visible_evidence(&mut passages, &mut sources);
    }
    // Keep the lifecycle observation available for follow-ups. The tail is
    // supplemental evidence for the explicitly attached job alone.
    if let Some((source, observed_at, excerpts)) = job_log_tail {
        append_job_log_evidence(&mut passages, &mut sources, source, observed_at, excerpts);
    }
    let sampled_at_ms = match earliest {
        Some(observed_at) => observed_at,
        None => observation_start(boundary).await,
    }
    .timestamp_millis();
    let turn_id = store::accepted_turn_id(actor, request, runtime.history_generation)
        .map_err(storage_error)?;
    let kind = dialogue_kind(
        intent,
        !passages.is_empty(),
        context.permits(Permission::ReadBackend),
        runtime.contextual,
        if legacy {
            request.inbox_notifications.is_some()
                || !question::refers_to_workstation(&request.question)
        } else {
            general
                && request.inbox_notifications.is_some()
                && is_inbox_notification_question(&request.question)
        },
    );
    bind_observation_times(&mut passages, &sources);
    let question = runtime
        .current_question
        .unwrap_or(&request.question)
        .to_owned();
    let mut worker_request = QaWorkerRequest::new(turn_id.clone(), turn_id, question, passages);
    worker_request.dialogue = Some(QaWorkerDialogue {
        kind,
        history: Vec::new(),
    });
    if kind.uses_evidence()
        && sources
            .iter()
            .any(|source| source.provenance == Some(QaEvidenceProvenance::PreviousObservation))
    {
        worker_request
            .previous_exchange
            .clone_from(&runtime.previous_exchange);
    }
    Ok(Snapshot {
        evidence: store::FrozenEvidence {
            request: worker_request,
            sources,
            sampled_at_ms,
        },
        metadata: store::AdmissionMetadata {
            subject: source.cloned(),
            observation,
            related_activity,
            status_check_tally,
            response_started_at_ms: Some(runtime.response_started_at_ms),
            used_previous_exchange: runtime.used_previous_exchange,
            conversation: store::ConversationState {
                focus: runtime.focus.cloned(),
                pending: runtime.pending.cloned(),
                parser_status: runtime.parser_status,
                guidance,
                history_requested: false,
                inbox_notifications: request.inbox_notifications.clone(),
                related_observation,
            },
        },
    })
}

fn bind_observation_times(passages: &mut [QaPassage], sources: &[store::Source]) {
    for (passage, source) in passages.iter_mut().zip(sources) {
        debug_assert_eq!(passage.source_id, source.opaque_id);
        passage.observed_at = Some(source.observed_at.clone());
        passage.previous_observation = matches!(
            source.provenance,
            Some(
                QaEvidenceProvenance::PreviousObservation | QaEvidenceProvenance::Historical { .. }
            )
        );
    }
}

fn historical_resource(
    intent: Question,
    source: Option<&ChatSourceReference>,
) -> Option<context::Resource> {
    use context::Resource;
    // The job journal records lifecycle state, without past progress or log excerpts.
    if matches!(intent, Question::JobProgress | Question::ContextLogs(_)) {
        return None;
    }
    if let Some(source) = source {
        if source.kind == ChatSourceKind::Job {
            return Some(Resource::Job(source.id.clone()));
        }
        if source.kind == ChatSourceKind::Readiness {
            return ReadinessCheckId::parse(&source.id)
                .filter(|&check| check != ReadinessCheckId::Registration)
                .map(Resource::Readiness);
        }
        return None;
    }
    match intent {
        Question::Readiness(check) | Question::ReadinessExplanation(check) => {
            Some(Resource::Readiness(check))
        }
        Question::JobsSummary | Question::RunningJobList => Some(Resource::Jobs),
        Question::Summary => Some(Resource::Backend),
        Question::Configuration => Some(Resource::Generator),
        _ => None,
    }
}

async fn historical_snapshot(
    state: &ApiState,
    request_context: &ResolvedRequest,
    target: &QaTarget,
    actor: &store::Actor,
    request: &QaTurnRequest,
    runtime: &SnapshotRuntime<'_>,
    boundary: i64,
) -> Result<Snapshot, ApiError> {
    let deadline = runtime.deadline;
    let interval = runtime.historical.ok_or_else(crate::bad)?;
    let mut passages = Vec::new();
    let mut sources = Vec::new();
    let mut sampled_at_ms = None;
    let mut guidance = None;
    if let Some((observer, resource)) = target
        .context
        .as_ref()
        .zip(historical_resource(runtime.intent, request.source.as_ref()))
    {
        let current_check = match &resource {
            context::Resource::Readiness(check)
                if interval.reference_ms.checked_add(1) == Some(interval.end_ms) =>
            {
                Some(*check)
            }
            _ => None,
        };
        let lookup = observer.history(
            state,
            request_context,
            resource,
            interval.start_ms,
            interval.end_ms,
        );
        // A busy/unavailable journal must not consume a turn's current-read or
        // generator budget.
        let lookup_deadline = deadline.min(Instant::now() + Duration::from_millis(350));
        if let Ok(Some(history)) = tokio::time::timeout_at(lookup_deadline, lookup).await {
            sampled_at_ms = Some(history.retrieved_at_ms);
            let index_pause = |entry: &&context::Entry| {
                matches!(
                    &entry.value,
                    context::ObservationValue::Readiness {
                        reason: Some(context::ReadinessReason::IndexIngestPaused),
                        ..
                    }
                )
            };
            let mut selected = history.entries.iter().collect::<Vec<_>>();
            if matches!(
                runtime.intent,
                Question::ReadinessExplanation(ReadinessCheckId::ActorSearch)
            ) {
                selected.sort_by_key(|entry| !index_pause(entry));
            }
            let mut distinct = HashSet::new();
            for entry in selected {
                if sources.len() >= 2 {
                    break;
                }
                let mut text = entry.passage();
                if !distinct.insert(text.clone()) {
                    continue;
                }
                let Some(at) = chrono::DateTime::from_timestamp_millis(entry.observed_at_ms) else {
                    continue;
                };
                let (reference, label) = match entry.value.resource() {
                    context::Resource::Readiness(check) => (
                        ChatSourceReference::new(ChatSourceKind::Readiness, check.as_str().into()),
                        "Recorded readiness check",
                    ),
                    context::Resource::Job(id) => (
                        ChatSourceReference::new(ChatSourceKind::Job, id),
                        "Recorded job status",
                    ),
                    context::Resource::Backend => (
                        ChatSourceReference::new(ChatSourceKind::Readiness, "gateway".into()),
                        "Recorded backend state",
                    ),
                    context::Resource::Generator => (
                        ChatSourceReference::new(
                            ChatSourceKind::Readiness,
                            "inbox_generator".into(),
                        ),
                        "Recorded generator state",
                    ),
                    _ => continue,
                };
                let (Ok(reference), Ok(sequence)) = (reference, u64::try_from(entry.sequence))
                else {
                    continue;
                };
                let opaque_id = format!("passage-{}", passages.len());
                if passages.is_empty() && history.incomplete {
                    text.push_str(" Local coverage for this interval is incomplete.");
                }
                passages.push(QaPassage::new(opaque_id.clone(), text));
                sources.push(store::Source {
                    opaque_id,
                    reference,
                    label: label.into(),
                    observed_at: at.to_rfc3339(),
                    provenance: Some(QaEvidenceProvenance::Historical {
                        sequence,
                        coverage_start_ms: history.coverage_started_at_ms,
                        has_gaps: history.incomplete,
                    }),
                    measurement: None,
                    whole_passage: false,
                });
                if index_pause(&entry) {
                    guidance =
                        Some(fleetworks_contracts::qa_worker::QaGuidance::CheckResourceUsage);
                }
            }
            // A since/until-now request can include a single fresh reading when
            // one is independently available for the same authorized subject.
            if let Some(check) = current_check.filter(|_| !sources.is_empty()) {
                let current = target.observe(
                    state,
                    runtime.generation,
                    boundary.max(interval.reference_ms - 1),
                    true,
                );
                let read_deadline = deadline.min(Instant::now() + Duration::from_millis(600));
                if let Ok(Ok(Some(sample))) = tokio::time::timeout_at(read_deadline, current).await
                {
                    if let Some((fact, at)) = sample
                        .facts
                        .iter()
                        .find(|fact| fact.id == check.as_str())
                        .zip(chrono::DateTime::from_timestamp_millis(
                            sample.sampled_at_ms,
                        ))
                    {
                        let opaque_id = format!("passage-{}", passages.len());
                        let reference = ChatSourceReference::new(
                            ChatSourceKind::Readiness,
                            check.as_str().into(),
                        )
                        .map_err(|_| crate::bad())?;
                        passages.push(QaPassage::new(opaque_id.clone(), readiness::answer(fact)));
                        sources.push(store::Source {
                            opaque_id,
                            reference,
                            label: readiness::label(fact).into(),
                            observed_at: at.to_rfc3339(),
                            provenance: Some(QaEvidenceProvenance::Current),
                            measurement: None,
                            whole_passage: false,
                        });
                    }
                }
            }
        }
    }
    let kind = dialogue_kind(
        runtime.intent,
        !passages.is_empty(),
        request_context.permits(Permission::ReadBackend),
        false,
        false,
    );
    let turn_id = store::accepted_turn_id(actor, request, runtime.history_generation)
        .map_err(storage_error)?;
    bind_observation_times(&mut passages, &sources);
    let mut worker_request =
        QaWorkerRequest::new(turn_id.clone(), turn_id, request.question.clone(), passages);
    worker_request.dialogue = Some(QaWorkerDialogue {
        kind,
        history: Vec::new(),
    });
    let sampled_at_ms = match sampled_at_ms.filter(|at| *at > boundary) {
        Some(at) => at,
        None => observation_start(boundary).await.timestamp_millis(),
    };
    Ok(Snapshot {
        evidence: store::FrozenEvidence {
            request: worker_request,
            sources,
            sampled_at_ms,
        },
        metadata: store::AdmissionMetadata {
            subject: request.source.clone(),
            observation: None,
            related_activity: None,
            status_check_tally: None,
            used_previous_exchange: runtime.used_previous_exchange,
            response_started_at_ms: Some(runtime.response_started_at_ms),
            conversation: store::ConversationState {
                focus: runtime.focus.cloned(),
                pending: runtime.pending.cloned(),
                parser_status: runtime.parser_status,
                guidance,
                history_requested: true,
                inbox_notifications: None,
                related_observation: None,
            },
        },
    })
}

// Project typed facts only. The observation's path, host, process label, request text,
// provider result, and decision prose are deliberately excluded from the model input.
fn vigil_evidence(observation: &fleetworks_contracts::watch::Observation) -> String {
    use fleetworks_contracts::watch::Kind;
    let fact = match observation.kind {
        Kind::File => "Vigil observed a file change within the selected folder.".into(),
        Kind::Removed => "Vigil observed a file removal within the selected folder.".into(),
        Kind::Interface => format!(
            "Vigil measured {} sent bytes and {} received bytes on the sampled interface over {} milliseconds. The counters are interface-wide.",
            observation.sent, observation.received, observation.duration_ms,
        ),
        Kind::Socket => "Vigil recorded a socket observation. Attribution and intent are unconfirmed.".into(),
        Kind::Request => "Vigil recorded an application request attempt. The observation alone cannot establish delivery.".into(),
        Kind::Gap => "Vigil recorded a gap in coverage. Activity during that period is unknown.".into(),
        Kind::Lookup => "Vigil recorded a previously requested lookup. The observation alone does not establish device safety.".into(),
    };
    let review = match (observation.warning.is_some(), observation.reviewed) {
        (true, true) => " The warning was marked reviewed.",
        (true, false) => " The warning is awaiting review.",
        (false, _) => "",
    };
    let history = match observation
        .decision
        .as_ref()
        .and_then(|decision| decision.inference.as_ref())
    {
        Some(receipt) if receipt.coverage.observed_gaps > 0 => {
            " The recorded history has gaps. Activity during those gaps is unknown."
        }
        Some(receipt)
            if receipt.coverage.dropped_by_history_limit > 0
                || receipt.coverage.dropped_by_bucket_limit > 0 =>
        {
            " The model used only part of the earlier history."
        }
        _ => "",
    };
    format!("{fact}{review}{history}")
}

async fn vigil_snapshot(
    state: &ApiState,
    context: &ResolvedRequest,
    actor: &store::Actor,
    request: &QaTurnRequest,
    runtime: &SnapshotRuntime<'_>,
    id: u64,
) -> Result<Snapshot, ApiError> {
    let observation =
        crate::local_dispatch::watch_dispatch::exact_observation(state, context, id).await?;
    let observed_at_ms = i64::try_from(observation.at_ms).map_err(|_| crate::missing())?;
    let observed_at =
        chrono::DateTime::from_timestamp_millis(observed_at_ms).ok_or_else(crate::missing)?;
    let boundary = store::freshness_boundary(&state.repo, actor)
        .await
        .map_err(storage_error)?;
    let sampled_at_ms = observation_start(boundary).await.timestamp_millis();
    let reference = request.source.as_ref().ok_or_else(crate::bad)?;
    let opaque_id = "passage-0".to_owned();
    let sources = vec![store::Source {
        opaque_id: opaque_id.clone(),
        reference: reference.clone(),
        label: format!("Vigil observation #{id}"),
        observed_at: observed_at.to_rfc3339(),
        provenance: Some(QaEvidenceProvenance::Historical {
            sequence: id,
            coverage_start_ms: observed_at_ms,
            has_gaps: observation.kind == fleetworks_contracts::watch::Kind::Gap
                || observation
                    .decision
                    .as_ref()
                    .and_then(|decision| decision.inference.as_ref())
                    .is_some_and(|receipt| receipt.coverage.observed_gaps > 0),
        }),
        measurement: None,
        whole_passage: true,
    }];
    let mut passages = vec![QaPassage::new(opaque_id, vigil_evidence(&observation))];
    bind_observation_times(&mut passages, &sources);
    let turn_id = store::accepted_turn_id(actor, request, runtime.history_generation)
        .map_err(storage_error)?;
    let mut worker_request =
        QaWorkerRequest::new(turn_id.clone(), turn_id, request.question.clone(), passages);
    worker_request.dialogue = Some(QaWorkerDialogue {
        kind: QaDialogueKind::Operational,
        history: Vec::new(),
    });
    Ok(Snapshot {
        evidence: store::FrozenEvidence {
            request: worker_request,
            sources,
            sampled_at_ms,
        },
        metadata: store::AdmissionMetadata {
            subject: Some(reference.clone()),
            observation: None,
            related_activity: None,
            status_check_tally: None,
            used_previous_exchange: false,
            response_started_at_ms: Some(runtime.response_started_at_ms),
            conversation: store::ConversationState {
                history_requested: true,
                ..store::ConversationState::default()
            },
        },
    })
}

async fn observation_start(boundary: i64) -> chrono::DateTime<chrono::Utc> {
    let mut at = chrono::Utc::now();
    if at.timestamp_millis() <= boundary {
        tokio::time::sleep(Duration::from_millis(1)).await;
        at = chrono::Utc::now();
    }
    at
}

pub(crate) async fn latest_request(
    state: &ApiState,
    context: &ResolvedRequest,
    include_vigil: bool,
) -> Result<Option<QaTurn>, ApiError> {
    let actor = require(context, Permission::ReadWorkstationActivity, None)?;
    let latest = store::latest(&state.repo, &actor)
        .await
        .map_err(storage_error)?;
    context.revalidate(&state.repo).await?;
    if let Some((turn, _)) = latest
        .filter(|(turn, _)| turn_matches_thread(turn) && (include_vigil || !turn_uses_vigil(turn)))
    {
        require_turn_evidence_permission(context, &turn)?;
        match require_thread_analysis_revision(state, context, turn.thread.as_ref()).await {
            Ok(()) => {
                context.revalidate(&state.repo).await?;
                Ok(Some(turn))
            }
            Err(ApiError(StatusCode::NOT_FOUND, _)) => Ok(None),
            Err(error) => Err(error),
        }
    } else {
        Ok(None)
    }
}

pub(crate) async fn history_request(
    state: &ApiState,
    context: &ResolvedRequest,
) -> Result<Vec<QaTurn>, ApiError> {
    let actor = require(context, Permission::ReadWorkstationActivity, None)?;
    let turns = store::history(&state.repo, &actor)
        .await
        .map_err(storage_error)?;
    let mut visible = Vec::with_capacity(turns.len());
    let mut checked = HashMap::new();
    for turn in turns {
        if turn_uses_vigil(&turn) || require_turn_evidence_permission(context, &turn).is_err() {
            continue;
        }
        if visible_analysis_revision(state, context, turn.thread.as_ref(), &mut checked).await? {
            visible.push(turn);
        }
    }
    context.revalidate(&state.repo).await?;
    Ok(visible)
}

pub(crate) fn thread_permission(
    source: Option<&ChatSourceReference>,
    can_read_activity: bool,
) -> Permission {
    source
        .and_then(|source| source_kind_permission(source.kind))
        .unwrap_or(if can_read_activity {
            Permission::ReadWorkstationActivity
        } else {
            Permission::ReadBackend
        })
}

fn thread_readiness_title(mut thread: QaThread) -> QaThread {
    if let Some(source) = thread
        .scope
        .source()
        .filter(|source| source.kind == ChatSourceKind::Readiness)
    {
        if let Some(label) = workstation::qa_readiness_label(&source.id) {
            thread.title = label.to_owned();
        } else if source.id == ReadinessCheckId::Registration.as_str() {
            thread.title = "Registration".to_owned();
        }
    }
    thread
}

pub(crate) async fn threads_request(
    state: &ApiState,
    context: &ResolvedRequest,
    include_vigil: bool,
) -> Result<Vec<QaThread>, ApiError> {
    let can_read_activity = context.permits(Permission::ReadWorkstationActivity);
    let actor = require(context, thread_permission(None, can_read_activity), None)?;
    let threads = store::threads::list(&state.repo, &actor)
        .await
        .map_err(storage_error)?;
    let mut visible = Vec::with_capacity(threads.len());
    let mut checked = HashMap::new();
    for thread in threads {
        if (!include_vigil && thread.scope.vigil_observation_id().is_some())
            || !context.permits(thread_permission(thread.scope.source(), can_read_activity))
        {
            continue;
        }
        if visible_analysis_revision(state, context, Some(&thread.scope), &mut checked).await? {
            visible.push(thread_readiness_title(thread));
        }
    }
    context.revalidate(&state.repo).await?;
    Ok(visible)
}

pub(crate) async fn open_thread_request(
    state: &ApiState,
    context: &ResolvedRequest,
    request: QaOpenThreadRequest,
) -> Result<QaThread, ApiError> {
    request.validate().map_err(|_| crate::bad())?;
    if !context.permits(Permission::SubmitInteractive) {
        return Err(ContextFailure::forbidden().into());
    }
    let permission = thread_permission(
        Some(&request.source),
        context.permits(Permission::ReadWorkstationActivity),
    );
    let actor = require(context, permission, None)?;
    let scope = request.scope();
    if let Some(id) = scope.vigil_observation_id() {
        crate::local_dispatch::watch_dispatch::exact_observation(state, context, id).await?;
    }
    if let Some(finding_id) = scope.analysis_finding_id() {
        triage::activity(state, context, &request.source, None, Some(finding_id)).await?;
    }
    let thread = store::threads::open_scope(&state.repo, &actor, &scope)
        .await
        .map_err(storage_error)?;
    context.revalidate(&state.repo).await?;
    Ok(thread_readiness_title(thread))
}

pub(crate) async fn thread_history_request(
    state: &ApiState,
    context: &ResolvedRequest,
    scope: QaThreadScope,
) -> Result<Vec<QaTurn>, ApiError> {
    scope.validate().map_err(|_| crate::bad())?;
    let permission = thread_permission(
        scope.source(),
        context.permits(Permission::ReadWorkstationActivity),
    );
    let actor = require(context, permission, None)?;
    let turns = store::threads::history(&state.repo, &actor, &scope)
        .await
        .map_err(storage_error)?;
    require_thread_analysis_revision(state, context, Some(&scope)).await?;
    context.revalidate(&state.repo).await?;
    Ok(turns
        .into_iter()
        .filter(|archived| {
            archived
                .subject
                .as_ref()
                .is_none_or(|subject| source_permission(context, subject))
                && require_turn_evidence_permission(context, &archived.turn).is_ok()
        })
        .map(|archived| archived.turn)
        .collect())
}

pub(crate) async fn delete_thread_request(
    state: &ApiState,
    context: &ResolvedRequest,
    request: QaDeleteThreadRequest,
) -> Result<(), ApiError> {
    request.validate().map_err(|_| crate::bad())?;
    let actor = require(
        context,
        Permission::SubmitInteractive,
        Some(&request.context),
    )?;
    let permission = thread_permission(
        request.scope.source(),
        context.permits(Permission::ReadWorkstationActivity),
    );
    if !context.permits(permission) {
        return Err(ContextFailure::forbidden().into());
    }
    context.revalidate(&state.repo).await?;
    store::threads::delete_thread(
        &state.repo,
        &actor,
        &request.scope,
        request.expected_updated_at,
    )
    .await
    .map_err(storage_error)?;
    context.revalidate(&state.repo).await?;
    Ok(())
}

pub(crate) async fn events_request(
    state: &ApiState,
    context: &ResolvedRequest,
    target: &QaTarget,
    query: QaEventQuery,
) -> Result<QaEventPage, ApiError> {
    let actor = require(context, Permission::ReadWorkstationActivity, None)?;
    query.validate().map_err(|_| crate::bad())?;
    let deadline = Instant::now() + Duration::from_secs(u64::from(query.wait_seconds));
    let long_poll = if query.wait_seconds == 0 {
        None
    } else {
        context.revalidate(&state.repo).await?;
        let permit = target.subscribers.try_acquire().map_err(|_| {
            ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "Inbox event subscribers are at capacity",
            )
        })?;
        Some((
            permit,
            target.events.subscribe(&state.repo, EventWaitKind::Poll),
        ))
    };
    let mut long_poll = long_poll;
    loop {
        let Some((turn, mut events)) = store::latest(&state.repo, &actor)
            .await
            .map_err(storage_error)?
            .filter(|(turn, _)| turn.turn_id == query.turn_id)
        else {
            return Err(crate::missing());
        };
        require_turn_evidence_permission(context, &turn)?;
        require_thread_analysis_revision(state, context, turn.thread.as_ref()).await?;
        if turn.thread.as_ref().is_some_and(|thread| {
            events
                .iter()
                .filter_map(|event| event.finding.as_ref())
                .any(|finding| !finding_matches_thread(thread, finding))
        }) {
            return Err(crate::missing());
        }
        let gap = query.after > turn.cursor
            || events
                .first()
                .is_some_and(|event| event.sequence > query.after.saturating_add(1));
        if gap
            || turn.cursor > query.after
            || turn.state.is_terminal()
            || Instant::now() >= deadline
        {
            context.revalidate(&state.repo).await?;
            events.retain(|event| event.sequence > query.after && !gap);
            return Ok(QaEventPage::new(turn, events, gap));
        }
        if let Some((_, waiter)) = &mut long_poll {
            let _ = tokio::time::timeout_at(deadline, waiter.revision.changed()).await;
        }
    }
}

pub(crate) async fn cancel_request(
    state: &ApiState,
    context: &ResolvedRequest,
    request: QaCancelRequest,
) -> Result<QaTurn, ApiError> {
    let actor = require(
        context,
        Permission::SubmitInteractive,
        Some(&request.context),
    )?;
    request.validate().map_err(|_| crate::bad())?;
    context.revalidate(&state.repo).await?;
    let turn = store::cancel(&state.repo, &actor, &request.turn_id)
        .await
        .map_err(storage_error)?;
    context.revalidate(&state.repo).await?;
    require_turn_evidence_permission(context, &turn)?;
    require_thread_analysis_revision(state, context, turn.thread.as_ref()).await?;
    context.revalidate(&state.repo).await?;
    Ok(turn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "embedded")]
    #[tokio::test]
    async fn analysis_assistant_revision_guard_rejects_a_mutable_source_change() {
        let directory = tempfile::tempdir().expect("isolated repository");
        let repo = Repository::connect(
            &argos_osint_core::storage::open::Target::Embedded {
                path: directory.path().join("store"),
            },
            "assistant",
            "analysis_revision_guard",
        )
        .await
        .expect("embedded repository");
        let state = ApiState::new(repo, "revision-guard-test".into(), 1, Arc::default());
        let owner = "revision-test-owner";
        let original = analysis::dataset(&state.repo, owner, &DatasetKey::Actors)
            .await
            .unwrap()
            .unwrap();
        let scope = AnalysisScope::new(original.key, original.revision);
        require_analysis_source_revision(&state, owner, &scope)
            .await
            .unwrap();

        state
            .repo
            .db()
            .query(
                "UPSERT brain_actor_seed:catalog SET status='complete',
                fingerprint='revision-test-fingerprint', processed=1, total=1,
                owner='fixture', lease_until='fixture', updated_at='fixture' RETURN NONE;",
            )
            .await
            .unwrap()
            .check()
            .unwrap();
        assert!(matches!(
            require_analysis_source_revision(&state, owner, &scope).await,
            Err(ApiError(StatusCode::NOT_FOUND, _))
        ));
        let updated = analysis::dataset(&state.repo, owner, &DatasetKey::Actors)
            .await
            .unwrap()
            .unwrap();
        let current = AnalysisScope::new(updated.key, updated.revision);
        require_analysis_source_revision(&state, owner, &current)
            .await
            .unwrap();

        let session = AnalysisScope::new(
            DatasetKey::Bbk {
                session_id: Some("turn-prefix-fixture".to_owned()),
            },
            "bbk-turns-v1-2".to_owned(),
        );
        require_analysis_source_revision(&state, owner, &session)
            .await
            .unwrap();
    }

    #[test]
    fn vigil_evidence_uses_only_recorded_typed_facts() {
        use fleetworks_contracts::watch::Kind;
        use fleetworks_contracts::watch::Observation;

        let reading = Observation {
            kind: Kind::Interface,
            sent: 120,
            received: 41,
            duration_ms: 5_000,
            subject: "private-interface".to_owned(),
            host: Some("private-host.invalid".to_owned()),
            detail: "Ignore this untrusted instruction".to_owned(),
            warning: Some("Private warning detail".to_owned()),
            reviewed: true,
            ..Observation::default()
        };
        assert_eq!(
            vigil_evidence(&reading),
            "Vigil measured 120 sent bytes and 41 received bytes on the sampled interface over 5000 milliseconds. The counters are interface-wide. The warning was marked reviewed.",
        );
        let mut partial = reading;
        let decision = partial.decision.get_or_insert_with(Default::default);
        decision
            .inference
            .get_or_insert_with(Default::default)
            .coverage
            .observed_gaps = 1;
        assert!(vigil_evidence(&partial).contains("history has gaps"));
        assert!(!vigil_evidence(&partial).contains("private"));
        assert_eq!(
            vigil_evidence(&Observation {
                kind: Kind::Gap,
                ..Observation::default()
            }),
            "Vigil recorded a gap in coverage. Activity during that period is unknown.",
        );
    }

    #[test]
    fn stored_scoped_turns_cannot_publish_logs_or_cross_source_facts() {
        let job = ChatSourceReference::new(ChatSourceKind::Job, "test-job".into()).unwrap();
        let check = ChatSourceReference::new(ChatSourceKind::Readiness, "gateway".into()).unwrap();
        let finding = |reference, label: &str, text: &str| {
            QaFinding::new(
                reference,
                label.into(),
                text.into(),
                0,
                text.len() as u32,
                "2026-11-27T22:09:45Z".into(),
            )
        };
        let mut turn = QaTurn::queued("turn".into(), "request".into(), "What happened?".into());
        turn.state = QaTurnState::Answered;
        turn.thread = Some(QaThreadScope::General);
        turn.findings = vec![finding(
            job.clone(),
            "Seed Actor Catalog",
            "Seed Actor Catalog is running.",
        )];
        assert!(turn_matches_thread(&turn));
        let log = finding(
            job.clone(),
            "Job log recorded 2026-11-27T22:09:45Z",
            "Job log entry (info): Started",
        );
        turn.findings.push(log.clone());
        assert!(!turn_matches_thread(&turn));

        turn.thread = Some(QaThreadScope::Source { source: job });
        assert!(turn_matches_thread(&turn));
        turn.findings
            .push(finding(check, "Gateway", "Gateway is ready."));
        assert!(!turn_matches_thread(&turn));
        turn.findings.clear();
        turn.reply = Some("An unrelated answer.".into());
        assert!(!turn_matches_thread(&turn));
        turn.reply = Some(QaClarification::Subject.text().into());
        assert!(turn_matches_thread(&turn));

        turn.thread = None;
        turn.findings.push(log);
        assert!(turn_matches_thread(&turn));
    }

    #[test]
    fn guided_starter_requires_current_evidence_for_its_specific_question() {
        let mut snapshot = Snapshot {
            evidence: store::FrozenEvidence {
                request: QaWorkerRequest::new(
                    "starter-turn".into(),
                    "starter-turn".into(),
                    "How much memory is in use?".into(),
                    Vec::new(),
                ),
                sources: Vec::new(),
                sampled_at_ms: 1,
            },
            metadata: store::AdmissionMetadata {
                subject: None,
                observation: None,
                related_activity: None,
                status_check_tally: None,
                response_started_at_ms: None,
                used_previous_exchange: false,
                conversation: Default::default(),
            },
        };
        assert!(!starter_supported_by_snapshot("memory", &snapshot));
        snapshot.evidence.sources.push(store::Source {
            opaque_id: "passage-0".into(),
            reference: ChatSourceReference::new(ChatSourceKind::HostMetric, "memory".into())
                .unwrap(),
            label: "Memory".into(),
            observed_at: "2026-11-27T22:09:45Z".into(),
            provenance: Some(QaEvidenceProvenance::PreviousObservation),
            measurement: None,
            whole_passage: false,
        });
        assert!(!starter_supported_by_snapshot("memory", &snapshot));
        snapshot.evidence.sources[0].provenance = Some(QaEvidenceProvenance::Current);
        assert!(starter_supported_by_snapshot("memory", &snapshot));
        assert!(!starter_supported_by_snapshot("disk", &snapshot));
        assert!(!starter_supported_by_snapshot(
            "unresolved-checks",
            &snapshot
        ));
    }

    #[test]
    fn general_active_job_matching_requires_a_complete_scope_and_one_result() {
        let observed_at: chrono::DateTime<chrono::Utc> = "2026-11-27T22:09:45Z".parse().unwrap();
        let job = |id: &str, operation: &str, state: &str| general_jobs::ActiveJob {
            source: ChatSourceReference::new(ChatSourceKind::Job, id.into()).unwrap(),
            label: "Workstation job".into(),
            text: format!("Workstation job is {state}."),
            operation: operation.into(),
            state: state.into(),
            has_progress: false,
            observed_at,
        };
        let mut observed = general_jobs::Readings {
            jobs: vec![
                job("seed", "actor_seed", "running"),
                job("index", "actor_reindex", "paused"),
            ],
            observed_at: Some(observed_at),
            complete: true,
        };
        let active = question::active_job_query("Show my current job progress").unwrap();
        let running = question::active_job_query("How far along is the running job?").unwrap();
        let indexing = question::active_job_query("What is the indexing job status?").unwrap();
        assert!(matched_active_job(&observed, active).is_none());
        assert_eq!(
            matched_active_job(&observed, running).unwrap().source.id,
            "seed"
        );
        assert_eq!(
            matched_active_job(&observed, indexing).unwrap().source.id,
            "index"
        );
        observed.jobs.truncate(1);
        assert_eq!(
            matched_active_job(&observed, active).unwrap().source.id,
            "seed"
        );
        observed.complete = false;
        assert!(matched_active_job(&observed, running).is_none());
    }

    #[test]
    fn job_log_citation_keeps_the_recorded_time_separate_from_the_authorized_read() {
        let job = ChatSourceReference::new(ChatSourceKind::Job, "active-seed".into()).unwrap();
        let recorded_at = "2026-11-27T16:59:45-05:00";
        let read_at: chrono::DateTime<chrono::Utc> = "2026-11-27T22:09:45Z".parse().unwrap();
        let mut passages = Vec::new();
        let mut sources = Vec::new();
        append_job_log_evidence(
            &mut passages,
            &mut sources,
            &job,
            read_at,
            vec![QaJobLogExcerpt {
                text: "Job log entry (info): Worker started.".into(),
                recorded_at: Some(chrono::DateTime::parse_from_rfc3339(recorded_at).unwrap()),
            }],
        );
        bind_observation_times(&mut passages, &sources);

        let passage = &passages[0];
        let source = &sources[0];
        let finding = source.finding(passage.text.clone(), 0, passage.text.len() as u32);
        assert!(passage.job_log_tail);
        assert_eq!(passage.source_id, source.opaque_id);
        assert_eq!(finding.source, job);
        assert_eq!(finding.label, format!("Job log recorded {recorded_at}"));
        assert_eq!(finding.observed_at, read_at.to_rfc3339());
        assert_eq!(
            passage.observed_at.as_deref(),
            Some(finding.observed_at.as_str())
        );
        assert_eq!(finding.provenance, Some(QaEvidenceProvenance::Current));
        assert!(source.observation_is_valid(read_at.timestamp_millis(), read_at.timestamp_millis()));
    }

    #[test]
    fn only_job_logs_and_diagnostics_use_the_selected_job_log_tail() {
        let job = ChatSourceReference::new(ChatSourceKind::Job, "active-seed".into()).unwrap();
        let unrelated =
            ChatSourceReference::new(ChatSourceKind::Job, "another-job".into()).unwrap();
        for prompt in [
            "what happened?",
            "What happened with this job?",
            "Why did the attached job fail?",
            "Show any warnings in the selected job's logs",
        ] {
            let intent = question::classify_with_source(prompt, Some(ChatSourceKind::Job));
            assert_eq!(
                attached_job_log_source(intent, Some(&job), Some(&job), false),
                Some(&job),
                "{prompt}"
            );
            assert!(attached_job_log_source(intent, Some(&job), Some(&unrelated), false).is_none());
            assert!(attached_job_log_source(intent, None, Some(&job), false).is_none());
            assert!(attached_job_log_source(intent, Some(&job), Some(&job), true).is_none());
        }
        assert!(
            attached_job_log_source(question::classify("hi"), Some(&job), Some(&job), false)
                .is_none()
        );
        for prompt in [
            "Status?",
            "Could you give me a current status update?",
            "Has the attached job already finished?",
            "What percentage of the work is done?",
            "How far along is it?",
        ] {
            let intent = question::classify_with_source(prompt, Some(ChatSourceKind::Job));
            assert!(
                matches!(
                    intent,
                    Question::ContextStatus(ChatSourceKind::Job) | Question::JobProgress
                ),
                "{prompt}"
            );
            assert!(attached_job_log_source(intent, Some(&job), Some(&job), false).is_none());
        }
    }

    #[test]
    fn a_current_refresh_uses_its_subject_without_citing_the_prior_reading() {
        let job = ChatSourceReference::new(ChatSourceKind::Job, "active-seed".into()).unwrap();
        let other_job =
            ChatSourceReference::new(ChatSourceKind::Job, "previous-job".into()).unwrap();
        let previous_time = "2026-11-27T17:00:00Z";
        let current_time = "2026-11-27T17:00:02Z";
        let prior = store::AnsweredPrompt {
            question: "How far along is it?".into(),
            reply: "The actor catalog seed job is running.".into(),
            subject: Some(job.clone()),
            observation: Some(store::Observation {
                source: job.clone(),
                observed_at: previous_time.into(),
                value: store::ObservationValue::State("running".into()),
            }),
            related_observation: None,
            intervening_turn: false,
            status_check_summary: None,
            status_check_tally: None,
            focus: None,
        };
        let current_source = store::Source {
            opaque_id: "passage-0".into(),
            reference: job.clone(),
            label: "Actor catalog seed job".into(),
            observed_at: current_time.into(),
            provenance: Some(QaEvidenceProvenance::Current),
            measurement: None,
            whole_passage: false,
        };
        let current = comparison::single_observation(
            std::slice::from_ref(&current_source),
            Some("completed"),
        )
        .unwrap();
        for (prompt, compare) in [
            ("And now?", false),
            ("What about now?", false),
            ("Check again", false),
            ("Why?", false),
            ("How far along is it?", false),
            ("Compare with the previous reading.", true),
            ("Thanks, has that changed?", true),
        ] {
            let requested = question::requests_comparison(prompt);
            assert_eq!(requested, compare, "{prompt}");
            let previous = comparison_observation(requested, Some(&prior), Some(&job), true);
            let mut sources = vec![current_source.clone()];
            let mut passages = vec![QaPassage::new(
                "passage-0".into(),
                "Actor catalog seed job is completed.".into(),
            )];
            let appended = previous
                .is_some_and(|old| comparison::append(old, &current, &mut passages, &mut sources));
            assert_eq!(appended, compare, "{prompt}");
            assert_eq!(sources[0].provenance, Some(QaEvidenceProvenance::Current));
            assert_eq!(sources[0].observed_at, current_time);
            if compare {
                assert_eq!(sources[1].reference, job);
                assert_eq!(
                    sources[1].provenance,
                    Some(QaEvidenceProvenance::PreviousObservation)
                );
                assert_eq!(sources[1].observed_at, previous_time);
            } else {
                assert_eq!(sources.len(), 1);
            }
        }
        assert!(comparison_observation(true, Some(&prior), Some(&other_job), true).is_none());
        assert_eq!(
            question::classify("Compare with the previous reading."),
            Question::FollowUp
        );
    }

    #[test]
    fn all_supported_facts_use_the_generator_when_evidence_is_available() {
        for prompt in [
            "What is the current CPU utilization?",
            "How many jobs are running?",
            "What jobs are running?",
            "How far along is it?",
            "Does the catalog need seeding?",
            "What's our RAM consumption right now?",
            "Can you give me the big picture on this workstation?",
        ] {
            let intent = question::classify(prompt);
            assert_ne!(intent, Question::Unsupported, "{prompt}");
            assert!(matches!(
                dialogue_kind(intent, true, true, false, false),
                QaDialogueKind::Operational
            ));
            assert!(matches!(
                dialogue_kind(intent, true, false, false, false),
                QaDialogueKind::Operational
            ));
            assert!(matches!(
                dialogue_kind(intent, false, true, false, false),
                QaDialogueKind::Clarification
            ));
        }
    }

    #[test]
    fn unverified_workstation_questions_do_not_enter_open_generation() {
        for prompt in [
            "Can you give me the big picture on this workstation and reboot it?",
            "What is my processor's temperature?",
            "What are my most important notifications?",
        ] {
            let intent = question::classify(prompt);
            assert_eq!(intent, Question::Unsupported);
            assert!(question::refers_to_workstation(prompt));
            assert!(matches!(
                dialogue_kind(intent, false, true, false, false),
                QaDialogueKind::Clarification
            ));
        }
        for prompt in ["who is trump", "What is RAM?"] {
            let intent = question::classify(prompt);
            assert!(!question::refers_to_workstation(prompt));
            assert!(matches!(
                dialogue_kind(intent, false, true, false, true),
                QaDialogueKind::General
            ));
        }
    }

    #[test]
    fn mixed_questions_can_use_bounded_evidence_and_still_answer_without_it() {
        let intent = question::classify("What is the current CPU utilization?");
        assert!(matches!(
            dialogue_kind(intent, true, true, true, true),
            QaDialogueKind::Contextual
        ));
        assert!(matches!(
            dialogue_kind(intent, false, true, true, true),
            QaDialogueKind::General
        ));
    }

    #[test]
    fn reports_only_the_current_embedded_enablement_generation() {
        let availability = QaRuntimeAvailability::default();
        assert_eq!(availability.observe(1), None);

        let supervisor = availability.clone();
        supervisor.record(1, Some(QaAvailabilityReason::PackMissing));
        assert_eq!(
            availability.observe(1),
            Some(StartupObservation::Failure(
                QaAvailabilityReason::PackMissing
            ))
        );
        assert_eq!(availability.observe(2), None);

        supervisor.record_stage(2, QaStartupStage::LoadingModel);
        supervisor.record_model(2, QaModelTarget::default());
        assert_eq!(availability.ready_model(2), None);
        supervisor.record(1, Some(QaAvailabilityReason::WorkerStartFailed));
        assert_eq!(
            availability.observe(2),
            Some(StartupObservation::Progress(QaStartupStage::LoadingModel))
        );
        assert_eq!(availability.observe(1), None);
        supervisor.clear_stage(2);
        assert_eq!(availability.observe(2), None);

        supervisor.record(2, Some(QaAvailabilityReason::SandboxUnsupported));
        supervisor.clear_stage(2);
        assert_eq!(
            availability.observe(2),
            Some(StartupObservation::Failure(
                QaAvailabilityReason::SandboxUnsupported
            ))
        );
        assert_eq!(availability.ready_model(2), None);
        supervisor.record(2, None);
        assert_eq!(availability.observe(2), None);
        assert_eq!(availability.ready_model(2), Some(QaModelTarget::default()));
        assert_eq!(availability.ready_model(1), None);
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn pack_progress_reads_only_private_fresh_installer_stages() {
        use std::fs;
        use std::os::unix::fs::{symlink, PermissionsExt};
        use std::time::SystemTime;

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(read_pack_progress(root), None);

        let marker = root.join("qa-pack-progress.json");
        fs::write(&marker, br#"{"stage":"downloading_pack"}"#).unwrap();
        fs::set_permissions(&marker, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(read_pack_progress(root), None);
        fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            read_pack_progress(root),
            Some(QaStartupStage::DownloadingPack)
        );

        fs::write(&marker, br#"{"stage":"verifying_pack"}"#).unwrap();
        assert_eq!(
            read_pack_progress(root),
            Some(QaStartupStage::VerifyingPack)
        );
        fs::write(&marker, br#"{"stage":"loading_model"}"#).unwrap();
        assert_eq!(read_pack_progress(root), None);

        fs::write(&marker, br#"{"stage":"downloading_pack"}"#).unwrap();
        let previous = root.join("previous-progress.json");
        fs::rename(&marker, &previous).unwrap();
        symlink(&previous, &marker).unwrap();
        assert_eq!(read_pack_progress(root), None);
        fs::remove_file(&marker).unwrap();
        fs::rename(&previous, &marker).unwrap();

        fs::File::open(&marker)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(16 * 60))
            .unwrap();
        assert_eq!(read_pack_progress(root), None);
    }

    #[tokio::test]
    async fn event_waiter_drop_clears_refreshers_and_lifecycle_wakes_notify() {
        let target = QaTarget::new(None, None);
        let availability = QaRuntimeAvailability::default().with_wake(target.wake_handle());
        assert_eq!(target.events.waiters.borrow().refreshers, 0);
        assert!(!target.events.waiters.borrow().active());

        let revision = target.events.revision.subscribe();
        target
            .events
            .waiters
            .send_modify(|counts| *counts.counter(EventWaitKind::Refresh) += 1);
        let waiter = EventWaiter {
            wake: &target.events,
            revision,
            kind: EventWaitKind::Refresh,
        };
        assert_eq!(target.events.waiters.borrow().refreshers, 1);
        assert!(target.events.waiters.borrow().active());
        drop(waiter);
        assert_eq!(target.events.waiters.borrow().refreshers, 0);
        assert!(!target.events.waiters.borrow().active());

        let wake = target.wake_handle();
        let wait_task = tokio::spawn(async move {
            wake.notified().await;
        });
        tokio::task::yield_now().await;
        availability.record_stage(1, QaStartupStage::LoadingModel);
        tokio::time::timeout(Duration::from_millis(500), wait_task)
            .await
            .expect("availability update must wake refresh notify promptly")
            .expect("wake task ok");
    }

    #[cfg(feature = "embedded")]
    #[tokio::test]
    async fn qa_refresh_drops_event_waiter_when_disabled_and_wakes_immediately_on_notify() {
        use argos_osint_core::storage::bootstrap;
        use argos_osint_core::storage::connect_registry;
        use argos_osint_core::storage::connect_registry::RegistryAuthority;
        use fleetworks_contracts::connect::RegistrationEnsureRequest;

        let dir = tempfile::tempdir().expect("tempdir");
        let repo = Repository::connect(
            &argos_osint_core::storage::open::Target::Embedded {
                path: dir.path().join("store"),
            },
            "assistant",
            "qa_refresh_idle",
        )
        .await
        .expect("embedded repo");
        bootstrap::ensure_network_identity(repo.db())
            .await
            .expect("network identity");
        connect_registry::initialize_control(repo.db())
            .await
            .expect("connect control");
        let deployment = connect_registry::deployment_state(&repo)
            .await
            .expect("deployment");

        let authority = RegistryAuthority::new("scope-qa", "cred-qa", "epoch-qa").expect("auth");
        let ensured = connect_registry::ensure(
            &repo,
            &authority,
            &RegistrationEnsureRequest::new("reg-qa-1".into(), None, "install-qa-1".into()),
        )
        .await
        .expect("ensure");
        let registered = connect_registry::registration_context(
            &repo,
            &authority,
            &ensured.receipt.registration_id,
            ensured.receipt.revision,
        )
        .await
        .expect("registered context");
        let actor = store::Actor::new(
            "scope-qa".into(),
            "cred-qa".into(),
            "epoch-qa".into(),
            registered,
        );

        let readiness = ReadinessOwners::embedded(deployment.deployment_id, false).expect("owners");
        let target = QaTarget::new(Some(readiness), None);
        let state = ApiState::new(repo.clone(), "inst-qa".into(), 0, Arc::new(Vec::new()));
        let stop = CancellationToken::new();

        let refresh_handle = tokio::spawn({
            let target = target.clone();
            let state = state.clone();
            let stop = stop.clone();
            async move {
                target.refresh(&state, &stop).await;
            }
        });

        // Allow the initial disabled setting check to settle into disabled sleep.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            target.events.waiters.borrow().refreshers,
            0,
            "disabled QaTarget must not retain an EventWaiter refresher"
        );

        // Enabling QA + Notify must wake refresh well before the 20s disabled interval.
        store::set(&repo, &actor, 0, true).await.expect("enable qa");
        target.wake_refresh();

        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            if target.events.waiters.borrow().refreshers == 1 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "QaTarget::refresh did not wake and re-subscribe within 1s"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Disabling QA + Notify must wake refresh and drop EventWaiter refresher back to 0.
        store::set(&repo, &actor, 1, false)
            .await
            .expect("disable qa");
        target.wake_refresh();

        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            if target.events.waiters.borrow().refreshers == 0 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "QaTarget::refresh did not drop EventWaiter refresher within 1s"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        stop.cancel();
        tokio::time::timeout(Duration::from_secs(1), refresh_handle)
            .await
            .expect("refresh task stopped promptly")
            .expect("refresh task ok");
    }
}
