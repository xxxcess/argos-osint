//! Bounded read-only backend observations for the native Workstation page.
//!
//! Owners are configured at startup; the request cannot choose check URLs.
//! Refresh never seeds/trains/indexes, scans a catalog, warms a model or creates
//! infrastructure. Process reachability and verified inference are distinct.

use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use argos_osint_core::atlas::AtlasProvider;
use argos_osint_core::classifier::readiness::ClassifierHome;
use argos_osint_core::classifier::remote::PinIdentity;
use argos_osint_core::classifier::Provenance;
use argos_osint_core::provider::SettingsFile;
use argos_osint_core::storage::actor_search_outbox;
use argos_osint_core::storage::job_dispatch;
use argos_osint_core::storage::job_dispatch::AtlasWorkerAvailability;
use argos_osint_core::storage::setup_jobs;
use axum::extract::State;
use axum::http::header;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::Extension;
use axum::Json;
use chrono::Utc;
use fleetworks_contracts::actor_index::ActorIndexStatus;
use fleetworks_contracts::actor_index::ACTOR_INDEX_ANALYZER;
use fleetworks_contracts::actor_index::ACTOR_INDEX_PROTOCOL;
use fleetworks_contracts::actor_index::ACTOR_INDEX_SCHEMA;
use fleetworks_contracts::connect::RegistrationReceipt;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::readiness::AtlasCyclePreflight;
use fleetworks_contracts::readiness::AtlasKeyPresence;
use fleetworks_contracts::readiness::DeclaredAtlasBertCandidate;
use fleetworks_contracts::readiness::MaintenanceOperation;
use fleetworks_contracts::readiness::ReadinessAction;
use fleetworks_contracts::readiness::ReadinessActionId;
use fleetworks_contracts::readiness::ReadinessCheck;
use fleetworks_contracts::readiness::ReadinessCheckId;
use fleetworks_contracts::readiness::ReadinessState;
use fleetworks_contracts::readiness::WorkstationReadiness;
use futures_util::future::join_all;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::Mutex;
use tokio::sync::OnceCell;

use crate::ApiState;
use crate::AuthenticatedPrincipal;
use crate::SearchClient;

const DEADLINE: Duration = Duration::from_secs(2);
const CACHE_AGE: Duration = Duration::from_secs(5);
const RESPONSE_LIMIT: usize = 64 * 1024;

/// A fixed private ready route with a dedicated configured service credential.
/// Does not implement Debug/Serialize; token-bearing clients stay server-only.
#[derive(Clone)]
pub struct ReadinessProbe {
    id: ReadinessCheckId,
    http: reqwest::Client,
    url: url::Url,
}

impl ReadinessProbe {
    pub fn new(id: ReadinessCheckId, origin: &str, token: &str) -> anyhow::Result<Self> {
        anyhow::ensure!(
            matches!(
                id,
                ReadinessCheckId::Brain
                    | ReadinessCheckId::Control
                    | ReadinessCheckId::Jobs
                    | ReadinessCheckId::Nlp
                    | ReadinessCheckId::Classifier
            ),
            "unsupported readiness owner"
        );
        anyhow::ensure!(
            (32..=256).contains(&token.len())
                && token
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte)),
            "invalid readiness service credential"
        );
        let origin = crate::network_origin(origin)?;
        let mut url = url::Url::parse(&origin)?;
        url.set_path("/api/v1/health/ready");
        let mut authorization = HeaderValue::from_str(&format!("Bearer {token}"))?;
        authorization.set_sensitive(true);
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::AUTHORIZATION, authorization);
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(1))
            .timeout(DEADLINE)
            .default_headers(headers)
            .build()?;
        Ok(Self { id, http, url })
    }

    async fn observe(&self, at: &str) -> (Vec<ReadinessCheck>, Option<AtlasCheckpoint>) {
        let response = self.fetch().await;
        let checkpoint = (self.id == ReadinessCheckId::Classifier)
            .then(|| AtlasCheckpoint::from_service(response.as_ref().ok()));
        let mut checks = vec![match &response {
            Ok(ready) if ready.ready => check(
                self.id,
                ReadinessState::Ready,
                "process_ready",
                "Configured service reports ready",
                at,
            ),
            Ok(_) => check(
                self.id,
                ReadinessState::NotReady,
                "process_not_ready",
                "Configured service reports not ready",
                at,
            ),
            Err(_) => check(
                self.id,
                ReadinessState::Unavailable,
                "owner_unavailable",
                "Configured service status is unavailable",
                at,
            ),
        }];
        if self.id == ReadinessCheckId::Classifier {
            checks.push(match response {
                Ok(ready) if ready.ready && ready.model_state.as_deref() == Some("verified") => {
                    check(
                        ReadinessCheckId::ClassifierInference,
                        ReadinessState::Ready,
                        "model_verified",
                        "Rust-BERT inference owner reports a verified active model",
                        at,
                    )
                }
                Ok(_) => check(
                    ReadinessCheckId::ClassifierInference,
                    ReadinessState::Unknown,
                    "model_unverified",
                    "Service reachability does not establish verified Rust-BERT inference",
                    at,
                ),
                Err(_) => check(
                    ReadinessCheckId::ClassifierInference,
                    ReadinessState::Unavailable,
                    "inference_owner_unavailable",
                    "Rust-BERT inference status is unavailable",
                    at,
                ),
            });
        }
        (checks, checkpoint)
    }

    async fn fetch(&self) -> Result<ProcessReady, ()> {
        let mut response = self
            .http
            .get(self.url.clone())
            .send()
            .await
            .map_err(|_| ())?;
        if !response.status().is_success()
            || response
                .content_length()
                .is_some_and(|length| length > RESPONSE_LIMIT as u64)
        {
            return Err(());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
            if chunk.len() > RESPONSE_LIMIT - bytes.len() {
                return Err(());
            }
            bytes.extend_from_slice(&chunk);
        }
        let ready: ProcessReady = serde_json::from_slice(&bytes).map_err(|_| ())?;
        if ready.api_version != 1 {
            return Err(());
        }
        Ok(ready)
    }
}

#[derive(Deserialize)]
struct ProcessReady {
    api_version: u16,
    ready: bool,
    model_state: Option<String>,
    atlas_checkpoint_state: Option<String>,
    declared_model: Option<serde_json::Value>,
}

#[derive(Clone)]
struct AtlasCheckpoint {
    state: ReadinessState,
    verified: bool,
    declared_candidate: Option<DeclaredAtlasBertCandidate>,
}

#[derive(Default)]
struct AtlasKeys {
    gnews: AtlasKeyPresence,
    newsdata: AtlasKeyPresence,
    newsapi: AtlasKeyPresence,
    currents: AtlasKeyPresence,
}

impl AtlasKeys {
    fn from_settings(settings: &SettingsFile) -> Self {
        let presence = |provider: AtlasProvider| {
            let id = provider.id();
            if settings.saved_key(id).trim().is_empty()
                && settings.saved_fallback_key(id).trim().is_empty()
            {
                AtlasKeyPresence::Missing
            } else {
                AtlasKeyPresence::Saved
            }
        };
        Self {
            gnews: presence(AtlasProvider::GNews),
            newsdata: presence(AtlasProvider::NewsData),
            newsapi: presence(AtlasProvider::NewsApi),
            currents: presence(AtlasProvider::Currents),
        }
    }
}

async fn atlas_worker_availability(state: &ApiState) -> Option<AtlasWorkerAvailability> {
    let repo = state.repo.clone();
    crate::run_shielded_timeout(DEADLINE, async move {
        job_dispatch::atlas_worker_availability(repo.db(), Utc::now()).await
    })
    .await
    .and_then(Result::ok)
}

impl AtlasCheckpoint {
    fn from_service(service: Option<&ProcessReady>) -> Self {
        let verified = service.is_some_and(|service| {
            service.ready && service.model_state.as_deref() == Some("verified")
        });
        let state = match service {
            Some(service) if !service.ready => ReadinessState::NotReady,
            Some(service) => match service.atlas_checkpoint_state.as_deref() {
                Some("available") => ReadinessState::Ready,
                Some("unavailable") => ReadinessState::NotReady,
                _ if verified => ReadinessState::Ready,
                _ => ReadinessState::Unknown,
            },
            None => ReadinessState::Unavailable,
        };
        let declared_candidate = service
            .filter(|service| service.ready)
            .and_then(|service| service.declared_model.as_ref())
            .and_then(|value| PinIdentity::deserialize(value).ok())
            .and_then(declared_candidate);
        Self {
            state,
            verified: verified && state == ReadinessState::Ready,
            declared_candidate,
        }
    }
}

fn declared_candidate(identity: PinIdentity) -> Option<DeclaredAtlasBertCandidate> {
    if !matches!(
        identity.snapshot.provenance,
        Provenance::FineTunedAtlasBert { .. }
    ) {
        return None;
    }
    let revision = identity.activation_revision().ok()?;
    Some(DeclaredAtlasBertCandidate::new(
        identity.snapshot.model_id,
        revision,
    ))
}

struct Observations {
    captured: Instant,
    at: String,
    checks: Vec<ReadinessCheck>,
    catalog_record_count: Arc<OnceCell<Option<u64>>>,
    actor_seed_state: Option<String>,
    atlas_checkpoint: AtlasCheckpoint,
}

/// One coalesced cache for safe backend observations, independent of user actions.
#[derive(Clone)]
pub struct ReadinessOwners {
    deployment_id: String,
    platform_display_name: Option<String>,
    probes: Vec<ReadinessProbe>,
    embedded_nlp: Option<bool>,
    local_classifier: Option<ClassifierHome>,
    configured_inputs: Vec<fleetworks_contracts::readiness::ConfiguredMaintenanceInput>,
    cache: Arc<Mutex<Option<Observations>>>,
}

impl ReadinessOwners {
    /// Use the persisted deployment ID and the configured Distributed service probes.
    pub fn new(deployment_id: String, probes: Vec<ReadinessProbe>) -> anyhow::Result<Self> {
        anyhow::ensure!(
            !deployment_id.is_empty()
                && deployment_id.len() <= 256
                && !deployment_id.chars().any(char::is_control),
            "invalid readiness deployment identity"
        );
        anyhow::ensure!(probes.len() <= 5, "too many readiness owners");
        for (index, probe) in probes.iter().enumerate() {
            anyhow::ensure!(
                !probes[..index].iter().any(|other| other.id == probe.id),
                "duplicate readiness owner"
            );
        }
        Ok(Self {
            deployment_id,
            platform_display_name: None,
            probes,
            embedded_nlp: None,
            local_classifier: None,
            configured_inputs: Vec::new(),
            cache: Arc::new(Mutex::new(None)),
        })
    }

    /// Use the Embedded companion's in-process Compromise startup result.
    pub fn embedded(deployment_id: String, nlp_ready: bool) -> anyhow::Result<Self> {
        let mut owners = Self::new(deployment_id, Vec::new())?;
        owners.embedded_nlp = Some(nlp_ready);
        Ok(owners)
    }

    /// Read the Embedded workspace's declared BERT candidate without starting inference.
    #[must_use]
    pub fn with_local_classifier(mut self, home: ClassifierHome) -> Self {
        self.local_classifier = Some(home);
        self
    }

    /// Set the operator-chosen backend label read from deployment metadata at startup.
    /// An invalid stored label is an error, so a corrupt value is never shown.
    pub fn with_platform_display_name(mut self, name: Option<String>) -> anyhow::Result<Self> {
        self.platform_display_name = match name {
            Some(name) => Some(
                argos_osint_core::storage::connect_registry::validate_platform_display_name(&name)
                    .map_err(|_| anyhow::anyhow!("invalid platform display name"))?,
            ),
            None => None,
        };
        Ok(self)
    }
    /// Load a bounded operator-owned startup configuration, never a client-chosen path.
    /// Call only from a blocking startup worker. Dataset bytes remain staged/validated separately.
    pub fn with_configured_inputs_file(
        mut self,
        path: Option<&std::path::Path>,
    ) -> anyhow::Result<Self> {
        let Some(path) = path else {
            return Ok(self);
        };
        let metadata = std::fs::symlink_metadata(path)?;
        anyhow::ensure!(
            metadata.is_file() && !metadata.file_type().is_symlink() && metadata.len() <= 65536,
            "invalid maintenance inputs file"
        );
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(65537)
            .read_to_end(&mut bytes)?;
        anyhow::ensure!(
            bytes.len() <= 65536,
            "maintenance inputs exceed the byte bound"
        );
        let inputs: Vec<fleetworks_contracts::readiness::ConfiguredMaintenanceInput> =
            serde_json::from_slice(&bytes)?;
        anyhow::ensure!(inputs.len() <= 3, "too many maintenance inputs");
        for (index, input) in inputs.iter().enumerate() {
            anyhow::ensure!(
                !inputs[..index]
                    .iter()
                    .any(|other| other.operation == input.operation),
                "ambiguous maintenance input operation"
            );
            let valid = match input.operation {
                MaintenanceOperation::SeedActors => input.dataset.as_ref().is_some_and(|dataset| {
                    dataset.kind == fleetworks_contracts::readiness::DatasetKind::ActorCatalog
                        && dataset.validate().is_ok()
                }),
                MaintenanceOperation::TrainClassifier => {
                    input.dataset.as_ref().is_some_and(|dataset| {
                        dataset.kind
                            == fleetworks_contracts::readiness::DatasetKind::ClassifierTraining
                            && dataset.validate().is_ok()
                    })
                }
                MaintenanceOperation::ReindexActors => input.dataset.is_none(),
                _ => false,
            };
            anyhow::ensure!(valid, "maintenance input purpose does not match operation");
        }
        self.configured_inputs = inputs;
        Ok(self)
    }

    #[cfg(test)]
    fn configured_input(
        &self,
        operation: MaintenanceOperation,
    ) -> Option<&fleetworks_contracts::readiness::ConfiguredMaintenanceInput> {
        self.configured_inputs
            .iter()
            .find(|input| input.operation == operation)
    }
}

fn check(
    id: ReadinessCheckId,
    state: ReadinessState,
    code: &str,
    explanation: &str,
    at: &str,
) -> ReadinessCheck {
    let mut check = ReadinessCheck::new(id, state, code.into(), explanation.into(), at.into());
    check.fresh_for_ms = CACHE_AGE.as_millis() as u64;
    check
}

fn unavailable(id: ReadinessCheckId, at: &str) -> ReadinessCheck {
    check(
        id,
        ReadinessState::Unknown,
        "owner_not_configured",
        "No configured status owner; readiness is unknown",
        at,
    )
}

async fn catalog(state: &ApiState, at: &str) -> (ReadinessCheck, Option<String>) {
    let repo = state.repo.clone();
    let result = crate::run_shielded_timeout(DEADLINE, async move {
        let receipt = setup_jobs::actor_seed_observation(&repo).await?;
        let seed_state = setup_jobs::active_actor_seed_state(&repo).await?;
        let mut response = repo
            .db()
            .query("RETURN array::len((SELECT VALUE id FROM brain_actor WHERE scope_key=$scope LIMIT 1)) > 0;")
            .bind(("scope", argos_osint_core::actor_catalog::SCOPE))
            .await?
            .check()?;
        let has_actors = response.take::<Option<bool>>(0)?.unwrap_or(false);
        Ok::<_, anyhow::Error>((receipt, has_actors, seed_state))
    })
    .await;
    match result {
        Some(Ok((receipt, has_actors, seed_state))) => (
            catalog_observation(receipt.as_ref(), has_actors, seed_state.as_deref(), at),
            seed_state,
        ),
        _ => (
            check(
                ReadinessCheckId::ActorCatalog,
                ReadinessState::Unavailable,
                "seed_receipt_unavailable",
                "Cannot verify the actor seed receipt and canonical records",
                at,
            ),
            None,
        ),
    }
}

fn catalog_observation(
    receipt: Option<&setup_jobs::SeedObservation>,
    has_actors: bool,
    seed_state: Option<&str>,
    at: &str,
) -> ReadinessCheck {
    if seed_state == Some("paused") {
        return check(
            ReadinessCheckId::ActorCatalog,
            ReadinessState::NotReady,
            "database_seed_paused",
            "The actor seed is paused. Resume or cancel it in Jobs & Logs.",
            at,
        );
    }
    if seed_state.is_some() {
        return check(
            ReadinessCheckId::ActorCatalog,
            ReadinessState::Running,
            "database_seed_running",
            "Accepted actor seed work has not settled; indexing waits for completion",
            at,
        );
    }
    match receipt {
        Some(receipt)
            if receipt.status == "complete"
                && receipt.total > 0
                && receipt.processed == receipt.total =>
        {
            if has_actors {
                check(ReadinessCheckId::ActorCatalog, ReadinessState::Ready, "database_seeded",
                    "A completed actor seed and canonical actor records are present; search visibility is a separate check", at)
            } else {
                check(ReadinessCheckId::ActorCatalog, ReadinessState::NotReady, "database_catalog_empty",
                    "The completed seed receipt has no canonical actor records; seed the database again", at)
            }
        }
        Some(receipt) if receipt.status == "failed" => check(
            ReadinessCheckId::ActorCatalog,
            ReadinessState::NotReady,
            "database_seed_failed",
            "The actor seed failed. Retry it in Jobs & Logs; committed actors are retained.",
            at,
        ),
        Some(receipt) if receipt.status == "running" => check(
            ReadinessCheckId::ActorCatalog,
            ReadinessState::Running,
            "database_seed_running",
            "Actor seed work is running; completion is not implied",
            at,
        ),
        _ => check(
            ReadinessCheckId::ActorCatalog,
            ReadinessState::NotReady,
            "database_seed_incomplete",
            "No current completed seed receipt; existing partial records are retained",
            at,
        ),
    }
}

fn search_observation(
    status: &ActorIndexStatus,
    source: &actor_search_outbox::Observation,
    deployment: &str,
    at: &str,
) -> ReadinessCheck {
    let (state, code, explanation) = if status.protocol != ACTOR_INDEX_PROTOCOL
        || status.schema_version != ACTOR_INDEX_SCHEMA
        || status.analyzer_version != ACTOR_INDEX_ANALYZER
        || status.deployment_id != deployment
        || status.deployment_id != source.deployment_id
        || status.source_epoch != source.source_epoch
        || source.acknowledged_sequence < 0
        || source.next_sequence < source.acknowledged_sequence
    {
        (
            ReadinessState::Unavailable,
            "index_source_mismatch",
            "Actor index status does not match the current backend source",
        )
    } else if let Some(active) = &status.active {
        let catching_up = status.rebuilding.is_some()
            || !active.source_complete
            || !source.backfill_complete
            || !source.seed_complete
            || active.visible_checkpoint < source.next_sequence as u64
            || source.acknowledged_sequence < source.next_sequence;
        if active.generation != source.index_generation
            || active.visible_checkpoint > active.committed_checkpoint
            || active.visible_checkpoint > source.next_sequence as u64
        {
            (
                ReadinessState::Unavailable,
                "index_generation_mismatch",
                "Actor index generation or checkpoint does not match the authoritative source",
            )
        } else if source.blocked && source.rebuild_reason_code == "actor_index_correction_required"
        {
            (
                ReadinessState::Degraded,
                "index_rebuild_correction_required",
                "Reader-visible index remains available. Review and correct the rebuild failure; scan progress is saved. Then start Build actor index to resume",
            )
        } else if source.blocked
            || source.pressure_paused
            || status
                .pressure
                .as_ref()
                .is_some_and(|pressure| pressure.paused)
        {
            (
                ReadinessState::Degraded,
                "index_ingest_paused",
                "Actor index ingestion is paused; existing reader visibility is retained",
            )
        } else if status.recovery_available || status.state == "degraded" {
            (ReadinessState::Degraded, "index_recovery_required", "The actor index owner reports a recoverable generation error; existing reader visibility is retained")
        } else if catching_up {
            if source.rebuild_reason_code == "reindex_job_not_active" {
                (
                    ReadinessState::Degraded,
                    "index_rebuild_interrupted",
                    "Actor index rebuild stopped before catching up; build the index again to resume",
                )
            } else {
                (
                    ReadinessState::Running,
                    "index_catching_up",
                    "Actor index work is in progress; current source visibility is not complete",
                )
            }
        } else if status.state == "ready" {
            (ReadinessState::Ready, "index_reader_visible", "The current actor generation is reader-visible through the observed source checkpoint")
        } else {
            (
                ReadinessState::Degraded,
                "index_not_ready",
                "The actor index owner does not report a ready serving generation",
            )
        }
    } else if source.blocked && source.rebuild_reason_code == "actor_index_correction_required" {
        (
            ReadinessState::NotReady,
            "index_rebuild_correction_required",
            "No reader-visible actor index is available. Review and correct the rebuild failure; scan progress is saved. Then start Build actor index to resume",
        )
    } else if source.rebuild_reason_code == "reindex_job_not_active" {
        (
            ReadinessState::NotReady,
            "index_rebuild_interrupted",
            "Actor index rebuild stopped before a reader became available; build the index again to resume",
        )
    } else if status.rebuilding.is_some() {
        (
            ReadinessState::Running,
            "index_building",
            "Actor index generation is building; no active generation is reader-visible",
        )
    } else {
        (
            ReadinessState::NotReady,
            "index_not_built",
            "No active actor index generation is available",
        )
    };
    let mut observation = check(ReadinessCheckId::ActorSearch, state, code, explanation, at);
    observation.artifact_ids = status
        .active
        .iter()
        .map(|generation| generation.generation.clone())
        .collect();
    if status.active.is_some()
        && matches!(
            state,
            ReadinessState::Ready | ReadinessState::Running | ReadinessState::Degraded
        )
    {
        observation.record_count = status.visible_documents;
    }
    observation
}

async fn search(
    state: &ApiState,
    owners: &ReadinessOwners,
    client: Option<&SearchClient>,
    at: &str,
) -> ReadinessCheck {
    let Some(client) = client else {
        return unavailable(ReadinessCheckId::ActorSearch, at);
    };
    let client = client.clone();
    let repo = state.repo.clone();
    let result = crate::run_shielded_timeout(DEADLINE, async move {
        tokio::join!(client.status(), actor_search_outbox::observe(&repo))
    })
    .await;
    match result {
        Some((Ok(status), Ok(Some(source)))) => {
            search_observation(&status, &source, &owners.deployment_id, at)
        }
        Some((Ok(_), Ok(None))) => check(
            ReadinessCheckId::ActorSearch,
            ReadinessState::NotReady,
            "index_source_not_started",
            "Actor indexing has not established a durable source projection",
            at,
        ),
        _ => check(
            ReadinessCheckId::ActorSearch,
            ReadinessState::Unavailable,
            "index_status_unavailable",
            "Current actor index and source status could not be observed",
            at,
        ),
    }
}

async fn collect(
    state: &ApiState,
    owners: &ReadinessOwners,
    client: Option<&SearchClient>,
) -> Observations {
    let at = Utc::now().to_rfc3339();
    let database_repo = state.repo.clone();
    let local_classifier = async {
        let home = owners.local_classifier.as_ref()?;
        tokio::time::timeout(DEADLINE, home.check_local_atlas_checkpoint())
            .await
            .ok()?
            .ok()?
            .and_then(declared_candidate)
    };
    let (database, (catalog, actor_seed_state), search, services, local_candidate) = tokio::join!(
        crate::run_shielded_timeout(DEADLINE, async move {
            database_repo.db().query("RETURN 1").await?.check()
        }),
        catalog(state, &at),
        search(state, owners, client, &at),
        join_all(owners.probes.iter().map(|probe| probe.observe(&at))),
        local_classifier,
    );
    let mut checks = vec![
        check(
            ReadinessCheckId::Gateway,
            ReadinessState::Ready,
            "gateway_reachable",
            "Authenticated gateway request succeeded",
            &at,
        ),
        if matches!(database, Some(Ok(_))) {
            check(
                ReadinessCheckId::Datastore,
                ReadinessState::Ready,
                "datastore_reachable",
                "Authoritative datastore answered a bounded read",
                &at,
            )
        } else {
            check(
                ReadinessCheckId::Datastore,
                ReadinessState::Unavailable,
                "datastore_unavailable",
                "Authoritative datastore status is unavailable",
                &at,
            )
        },
    ];
    checks.push(catalog);
    let mut atlas_checkpoint = AtlasCheckpoint::from_service(None);
    for (service, checkpoint) in services {
        checks.extend(service);
        if let Some(checkpoint) = checkpoint {
            atlas_checkpoint = checkpoint;
        }
    }
    if owners.local_classifier.is_some() {
        atlas_checkpoint.declared_candidate = local_candidate;
    }
    if let Some(ready) = owners.embedded_nlp {
        checks.retain(|check| check.id != ReadinessCheckId::Nlp);
        checks.push(check(
            ReadinessCheckId::Nlp,
            if ready {
                ReadinessState::Ready
            } else {
                ReadinessState::Unavailable
            },
            if ready {
                "local_compromise_ready"
            } else {
                "local_compromise_unavailable"
            },
            if ready {
                "In-process Compromise completed its startup annotation probe"
            } else {
                "Optional in-process Compromise engine is unavailable; base IPC remains available"
            },
            &at,
        ));
    }
    for id in [
        ReadinessCheckId::Brain,
        ReadinessCheckId::Control,
        ReadinessCheckId::Jobs,
        ReadinessCheckId::Nlp,
        ReadinessCheckId::Classifier,
        ReadinessCheckId::ClassifierInference,
    ] {
        if !checks.iter().any(|check| check.id == id) {
            checks.push(
                if owners.embedded_nlp.is_some() && id.requires_distributed_backend() {
                    check(
                        id,
                        ReadinessState::NotApplicable,
                        "distributed_service_only",
                        "This status check applies to a Distributed backend",
                        &at,
                    )
                } else {
                    unavailable(id, &at)
                },
            );
        }
    }
    checks.push(search);
    checks.push(check(
        ReadinessCheckId::ClassifierTraining,
        ReadinessState::NotApplicable,
        "legacy_classifier_retired",
        "Atlas BERT candidates are evaluated and activated by the backend operator.",
        &at,
    ));
    checks.push(check(
        ReadinessCheckId::Registration,
        ReadinessState::Unknown,
        "registration_not_selected",
        "Connection diagnostics are available before a registered workstation is selected",
        &at,
    ));
    Observations {
        captured: Instant::now(),
        at,
        checks,
        catalog_record_count: Arc::new(OnceCell::new()),
        actor_seed_state,
        atlas_checkpoint,
    }
}

fn action(
    id: ReadinessActionId,
    enabled: bool,
    permitted: bool,
    registered: bool,
) -> ReadinessAction {
    let mut action = ReadinessAction::new(
        id,
        Permission::MaintainBackend,
        enabled && permitted && registered,
    );
    action.preconditions = vec![
        "registered_origin".into(),
        "validated_dataset_or_rebuild_context".into(),
    ];
    action.disabled_reason = if !permitted {
        Some("maintenance_permission_required".into())
    } else if !registered {
        Some("registered_origin_required".into())
    } else if !enabled {
        Some("durable_dispatch_not_configured".into())
    } else {
        None
    };
    action
}

fn maintenance_action(
    id: ReadinessActionId,
    enabled: bool,
    permitted: bool,
    registered: bool,
    catalog_ready: bool,
    actor_seed_state: Option<&str>,
) -> ReadinessAction {
    let mut available = action(id, enabled, permitted, registered);
    if id == ReadinessActionId::SeedActors {
        available
            .preconditions
            .push("actor_seed_slot_available".into());
        if available.allowed {
            available.disabled_reason = match actor_seed_state {
                Some("paused") => Some("actor_seed_paused".into()),
                Some("queued" | "running") => Some("actor_seed_in_progress".into()),
                _ => None,
            };
            available.allowed = available.disabled_reason.is_none();
        }
    } else if id == ReadinessActionId::RebuildActorIndex {
        available.preconditions.extend([
            "completed_actor_seed".into(),
            "canonical_actor_records".into(),
        ]);
        if available.allowed && !catalog_ready {
            available.allowed = false;
            available.disabled_reason = Some("actor_seed_required".into());
        }
    }
    available
}

/// Global diagnostics require backend read permission, not an arbitrary folder.
pub(crate) async fn read(
    State(state): State<ApiState>,
    principal: Option<Extension<AuthenticatedPrincipal>>,
    owners: Option<Extension<ReadinessOwners>>,
    search: Option<Extension<SearchClient>>,
    context: Option<Extension<RegisteredContext>>,
) -> Response {
    let Some(Extension(principal)) = principal else {
        return reply(
            StatusCode::UNAUTHORIZED,
            json!({"error":"Purpose-scoped gateway credential required"}),
        );
    };
    let Some(Extension(owners)) = owners else {
        return reply(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"Backend diagnostic owners are not configured"}),
        );
    };
    match read_report(
        &state,
        &principal,
        &owners,
        search.as_ref().map(|Extension(client)| client),
        context.map(|Extension(context)| context),
        false,
    )
    .await
    .and_then(|report| {
        serde_json::to_value(report).map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Backend observations unavailable",
            )
        })
    }) {
        Ok(value) => reply(StatusCode::OK, value),
        Err((status, message)) => reply(status, json!({"error":message})),
    }
}

/// Shared backend health facts safe to disclose to a credential-free model process.
pub(crate) async fn qa_snapshot(
    state: &ApiState,
    owners: &ReadinessOwners,
    search: Option<&SearchClient>,
    observed_after_ms: i64,
) -> Option<(
    chrono::DateTime<Utc>,
    Vec<QaReadinessFact>,
    Vec<ReadinessCheck>,
)> {
    // The protocol persists millisecond boundaries, so every independent check
    // must start strictly after the last terminal boundary.
    if Utc::now().timestamp_millis() <= observed_after_ms {
        tokio::time::sleep(Duration::from_millis(1)).await;
        if Utc::now().timestamp_millis() <= observed_after_ms {
            return None;
        }
    }
    let projection = async {
        let mut cache = owners.cache.lock().await;
        if cache.as_ref().is_none_or(|cached| {
            cached.captured.elapsed() >= CACHE_AGE
                || sample_time(cached).is_none_or(|at| at.timestamp_millis() <= observed_after_ms)
        }) {
            *cache = Some(collect(state, owners, search).await);
        }
        let observations = cache.as_ref()?;
        let at =
            sample_time(observations).filter(|at| at.timestamp_millis() > observed_after_ms)?;
        if observations.captured.elapsed() >= CACHE_AGE {
            return None;
        }
        Some((at, observations.checks.clone()))
    };
    let (at, checks) = projection.await?;
    let facts = checks.iter().filter_map(qa_fact).collect();
    Some((at, facts, checks))
}

fn sample_time(observations: &Observations) -> Option<chrono::DateTime<Utc>> {
    chrono::DateTime::parse_from_rfc3339(&observations.at)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

pub(crate) type QaReadinessFact = (&'static str, &'static str, &'static str, &'static str);

fn qa_fact(check: &ReadinessCheck) -> Option<QaReadinessFact> {
    let id = check.id.as_str();
    let label = qa_readiness_label(id)?;
    let status = match check.state {
        ReadinessState::NotReady if check.reason_code == "process_not_ready" => "failed",
        ReadinessState::NotReady => "not ready",
        ReadinessState::NotApplicable => "not applicable",
        state => state.as_str(),
    };
    Some((id, label, status, qa_readiness_reason(check)))
}

pub(crate) fn qa_readiness_label(id: &str) -> Option<&'static str> {
    Some(match id {
        "gateway" => "Gateway",
        "datastore" => "Datastore",
        "jobs" => "Jobs service",
        "brain" => "Brain service",
        "control" => "Control service",
        "nlp" => "Natural language processing",
        "classifier" => "Classifier service",
        "actor_catalog" => "Actor catalog",
        "actor_search" => "Actor search",
        "classifier_inference" => "Atlas Rust-BERT inference",
        "classifier_training" => "Legacy Natural training",
        _ => return None,
    })
}

fn qa_readiness_reason(check: &ReadinessCheck) -> &'static str {
    // Private probe diagnostics may include paths or endpoints. Translate only
    // recognized outcomes to fixed public explanations.
    match (check.state, check.reason_code.as_str()) {
        (ReadinessState::Ready, "gateway_reachable") => {
            "An authenticated gateway request succeeded."
        }
        (ReadinessState::Ready, "datastore_reachable") => "A bounded datastore read succeeded.",
        (ReadinessState::Unavailable, "datastore_unavailable") => {
            "The bounded datastore read did not complete successfully."
        }
        (ReadinessState::Unavailable, "owner_unavailable" | "inference_owner_unavailable") => {
            "The configured status probe did not answer successfully."
        }
        (ReadinessState::Unknown, "owner_not_configured") => "No status owner is configured.",
        (ReadinessState::Ready, "database_seeded") => {
            "A completed seed and canonical actor records were observed."
        }
        (ReadinessState::NotReady, "database_catalog_empty") => {
            "The completed seed has no canonical actor records."
        }
        (ReadinessState::NotReady, "database_seed_incomplete") => {
            "No completed seed was verified, and existing records may remain."
        }
        (ReadinessState::Running, "database_seed_running") => {
            "The accepted seed has not yet completed."
        }
        (ReadinessState::NotReady, "database_seed_paused") => "The actor seed is paused.",
        (ReadinessState::NotReady, "database_seed_failed") => "The actor seed failed.",
        (ReadinessState::Unavailable, "seed_receipt_unavailable") => {
            "The seed receipt and canonical records could not be checked."
        }
        (ReadinessState::Ready, "index_reader_visible") => {
            "The index is visible through the observed source checkpoint."
        }
        (ReadinessState::Running, "index_building" | "index_catching_up") => {
            "Index visibility is incomplete."
        }
        (ReadinessState::NotReady, "index_not_built" | "index_source_not_started") => {
            "No serving index was observed."
        }
        (ReadinessState::Degraded, "index_ingest_paused") => "Index ingestion is paused.",
        (ReadinessState::Unknown, "model_unverified") => {
            "Service reachability alone does not verify inference."
        }
        (ReadinessState::Ready, "model_verified") => "The active model was verified.",
        (ReadinessState::NotApplicable, "distributed_service_only") => {
            "This status check applies to a Distributed backend."
        }
        (ReadinessState::NotApplicable, "legacy_classifier_retired") => {
            "Legacy Natural training has been retired."
        }
        _ => "",
    }
}

pub(crate) async fn read_report(
    state: &ApiState,
    principal: &AuthenticatedPrincipal,
    owners: &ReadinessOwners,
    search: Option<&SearchClient>,
    context: Option<RegisteredContext>,
    embedded_setup: bool,
) -> Result<WorkstationReadiness, (StatusCode, &'static str)> {
    if !principal.permits(Permission::ReadBackend) {
        return Err((
            StatusCode::FORBIDDEN,
            "Backend diagnostic permission required",
        ));
    }
    let mut cache = owners.cache.lock().await;
    if cache
        .as_ref()
        .is_none_or(|cached| cached.captured.elapsed() >= CACHE_AGE)
    {
        *cache = Some(collect(state, owners, search).await);
    }
    let Some(observations) = cache.as_ref() else {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "Backend observations unavailable",
        ));
    };
    let mut checks = observations.checks.clone();
    let observed_at = observations.at.clone();
    let atlas_checkpoint = observations.atlas_checkpoint.clone();
    let actor_seed_state = observations.actor_seed_state.clone();
    let catalog_record_count = Arc::clone(&observations.catalog_record_count);
    drop(cache);
    let permitted = principal.permits(Permission::MaintainBackend);
    let context = context.filter(|context| {
        context.deployment_id == owners.deployment_id
            && context.access_epoch == principal.access_epoch()
    });
    let registered = context.is_some();
    let registered_native = registered
        && principal.purpose() == fleetworks_contracts::context::CredentialPurpose::Native;
    let include_atlas =
        !embedded_setup && registered_native && principal.permits(Permission::SubmitInteractive);
    if embedded_setup
        && registered
        && permitted
        && principal.purpose() == fleetworks_contracts::context::CredentialPurpose::Native
    {
        let repo = state.repo.clone();
        if let Some(Ok(setup)) = crate::run_shielded_timeout(DEADLINE, async move {
            setup_jobs::embedded_setup_observation(&repo).await
        })
        .await
        {
            if let Some(hash) = setup.catalog_sha256 {
                if let Some(catalog) = checks.iter_mut().find(|check| {
                    check.id == ReadinessCheckId::ActorCatalog
                        && check.state == ReadinessState::Ready
                }) {
                    catalog
                        .artifact_ids
                        .push(format!("actor-catalog-sha256:{hash}"));
                }
            }
        }
    }

    let state_for_read = state.clone();
    let config = tokio::task::spawn_blocking(move || {
        let root = crate::configuration::workspace_for(&state_for_read)?;
        let lock = argos_osint_core::config_commit::ConfigLock::acquire_at(&root)
            .map_err(|_| crate::internal("configuration unavailable"))?;
        crate::configuration::read_locked(&root, &lock).map(|snapshot| {
            let keys = include_atlas.then(|| AtlasKeys::from_settings(&snapshot.settings));
            (snapshot.revision, keys)
        })
    });
    // Catalog totals are optional diagnostics. Only readiness reports request the count,
    // independently of the shared health snapshot used for Assistant evidence.
    let catalog_count = async {
        let catalog = checks.iter_mut().find(|check| {
            check.id == ReadinessCheckId::ActorCatalog
                && matches!(
                    check.state,
                    ReadinessState::Ready | ReadinessState::NotReady | ReadinessState::Running
                )
        });
        if let Some(catalog) = catalog {
            catalog.record_count = *catalog_record_count
                .get_or_init(|| async {
                    let repo = state.repo.clone();
                    let status = crate::run_shielded_timeout(DEADLINE, async move {
                        argos_osint_core::storage::actor_catalog::status(repo.db()).await
                    })
                    .await?
                    .ok()?;
                    u64::try_from(status.actors).ok()
                })
                .await;
        }
    };
    let (config, atlas_worker, ()) = tokio::join!(
        config,
        async {
            if include_atlas {
                atlas_worker_availability(state).await
            } else {
                None
            }
        },
        catalog_count,
    );
    let config = config.ok().and_then(Result::ok);
    let revision = config.as_ref().map(|(revision, _)| *revision);
    let authority = argos_osint_core::storage::connect_registry::RegistryAuthority::new(
        principal.scope_id(),
        principal.credential_id(),
        principal.access_epoch(),
    )
    .ok();
    let mut configured_inputs = Vec::new();
    for input in &owners.configured_inputs {
        if input.operation == MaintenanceOperation::TrainClassifier
            || Some(input.configuration_revision) != revision
        {
            continue;
        }
        let usable = if let Some(dataset) = &input.dataset {
            if let Some(authority) = &authority {
                let repo = state.repo.clone();
                let authority = authority.clone();
                let dataset_id = dataset.id.clone();
                matches!(
                    crate::run_shielded_timeout(DEADLINE, async move {
                        setup_jobs::dataset(&repo, &authority, &dataset_id).await
                    })
                    .await,
                    Some(Ok(current)) if current == *dataset
                )
            } else {
                false
            }
        } else {
            true
        };
        if usable {
            configured_inputs.push(input.clone());
        }
    }

    let catalog_ready = checks.iter().any(|check| {
        check.id == ReadinessCheckId::ActorCatalog && check.state == ReadinessState::Ready
    });
    for (check_id, operation, action_id) in [
        (
            ReadinessCheckId::ActorCatalog,
            MaintenanceOperation::SeedActors,
            ReadinessActionId::SeedActors,
        ),
        (
            ReadinessCheckId::ActorSearch,
            MaintenanceOperation::ReindexActors,
            ReadinessActionId::RebuildActorIndex,
        ),
    ] {
        let repo = state.repo.clone();
        let enabled = matches!(
            crate::run_shielded_timeout(DEADLINE, async move {
                setup_jobs::operation_enabled(&repo, operation).await
            })
            .await,
            Some(Ok(true))
        );
        if let Some(check) = checks.iter_mut().find(|check| check.id == check_id) {
            check.actions.push(maintenance_action(
                action_id,
                enabled,
                permitted,
                registered,
                catalog_ready,
                actor_seed_state.as_deref(),
            ));
        }
    }
    let mut response = WorkstationReadiness::new(owners.deployment_id.clone(), observed_at, checks);
    response.configured_inputs = configured_inputs;
    if registered_native {
        response.declared_atlas_bert_candidate = atlas_checkpoint.declared_candidate;
    }
    if include_atlas {
        let worker = match atlas_worker {
            Some(AtlasWorkerAvailability::Ready) => ReadinessState::Ready,
            Some(AtlasWorkerAvailability::Disabled) => ReadinessState::NotApplicable,
            Some(AtlasWorkerAvailability::AwaitingWorker) => ReadinessState::NotReady,
            _ => ReadinessState::Unavailable,
        };
        let keys = config.and_then(|(_, keys)| keys).unwrap_or_default();
        let mut preflight = AtlasCyclePreflight::new(
            worker,
            atlas_checkpoint.state,
            keys.gnews,
            keys.newsdata,
            keys.newsapi,
            keys.currents,
        );
        preflight.configuration_revision = revision;
        preflight.rust_bert_verified = atlas_checkpoint.verified;
        response.atlas_preflight = Some(preflight);
    }
    if let Some(name) = &owners.platform_display_name {
        response = response.with_platform_identity(name.clone());
    }
    if let Some(context) = context {
        response.registration = Some(RegistrationReceipt::new(
            context.deployment_id,
            context.workstation_id,
            context.registration_id,
            context.workstation_ip,
            context.registration_revision,
        ));
        if let Some(check) = response
            .checks
            .iter_mut()
            .find(|check| check.id == ReadinessCheckId::Registration)
        {
            check.state = ReadinessState::Ready;
            check.reason_code = "registration_active".into();
            check.explanation = "Current registered origin verified at the gateway boundary".into();
        }
    }
    Ok(response)
}

fn reply(status: StatusCode, value: serde_json::Value) -> Response {
    let mut response = (status, Json(value)).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, private"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inbox_readiness_keeps_observed_reasons_without_private_probe_details() {
        const AT: &str = "2026-11-21T03:17:00Z";
        let datastore = check(
            ReadinessCheckId::Datastore,
            ReadinessState::Unavailable,
            "datastore_unavailable",
            "Private host or socket detail",
            AT,
        );
        assert_eq!(
            qa_fact(&datastore),
            Some((
                "datastore",
                "Datastore",
                "unavailable",
                "The bounded datastore read did not complete successfully.",
            )),
        );
        let incomplete_catalog = catalog_observation(None, true, None, AT);
        assert_eq!(
            qa_fact(&incomplete_catalog),
            Some((
                "actor_catalog",
                "Actor catalog",
                "not ready",
                "No completed seed was verified, and existing records may remain.",
            )),
        );
        let classifier = check(
            ReadinessCheckId::Classifier,
            ReadinessState::NotReady,
            "process_not_ready",
            "Private diagnostic detail",
            AT,
        );
        assert_eq!(
            qa_fact(&classifier),
            Some(("classifier", "Classifier service", "failed", "")),
        );
    }

    #[test]
    fn atlas_checkpoint_presence_and_verified_inference_are_distinct() {
        let mut owner: ProcessReady = serde_json::from_value(json!({
            "api_version": 1,
            "ready": true,
            "model_state": "unverified",
            "atlas_checkpoint_state": "available"
        }))
        .unwrap();
        let available = AtlasCheckpoint::from_service(Some(&owner));
        assert_eq!(available.state, ReadinessState::Ready);
        assert!(!available.verified);

        owner.model_state = Some("verified".into());
        assert!(AtlasCheckpoint::from_service(Some(&owner)).verified);
        owner.atlas_checkpoint_state = Some("unavailable".into());
        let missing = AtlasCheckpoint::from_service(Some(&owner));
        assert_eq!(missing.state, ReadinessState::NotReady);
        assert!(!missing.verified);

        owner.model_state = Some("unverified".into());
        owner.atlas_checkpoint_state = None;
        assert_eq!(
            AtlasCheckpoint::from_service(Some(&owner)).state,
            ReadinessState::Unknown
        );
        assert_eq!(
            AtlasCheckpoint::from_service(None).state,
            ReadinessState::Unavailable
        );

        let keys = AtlasKeys::from_settings(&SettingsFile {
            newsapi_api_key: "fixture-primary".into(),
            currents_api_key_fallback: "fixture-fallback".into(),
            gnews_api_key: "  ".into(),
            ..SettingsFile::default()
        });
        assert_eq!(keys.gnews, AtlasKeyPresence::Missing);
        assert_eq!(keys.newsdata, AtlasKeyPresence::Missing);
        assert_eq!(keys.newsapi, AtlasKeyPresence::Saved);
        assert_eq!(keys.currents, AtlasKeyPresence::Saved);
        assert_eq!(AtlasKeys::default().currents, AtlasKeyPresence::Unchecked);
    }

    #[test]
    fn catalog_requires_completed_nonempty_seed_and_settled_work() {
        let mut receipt = setup_jobs::SeedObservation {
            status: "complete".into(),
            processed: 2,
            total: 2,
        };
        let observe = |receipt: Option<&setup_jobs::SeedObservation>, has_actors, seed_state| {
            catalog_observation(receipt, has_actors, seed_state, "2026-01-01T00:00:00Z")
        };
        assert_eq!(
            observe(Some(&receipt), true, None).state,
            ReadinessState::Ready
        );
        assert_eq!(
            observe(Some(&receipt), false, None).state,
            ReadinessState::NotReady
        );
        assert_eq!(
            observe(Some(&receipt), true, Some("queued")).state,
            ReadinessState::Running,
            "accepted reseed blocks indexing before its worker replaces the old receipt"
        );
        let paused = observe(Some(&receipt), true, Some("paused"));
        assert_eq!(paused.state, ReadinessState::NotReady);
        assert_eq!(paused.reason_code, "database_seed_paused");
        let failed = setup_jobs::SeedObservation {
            status: "failed".into(),
            processed: 1,
            total: 2,
        };
        let failed = observe(Some(&failed), true, None);
        assert_eq!(failed.state, ReadinessState::NotReady);
        assert_eq!(failed.reason_code, "database_seed_failed");
        assert_eq!(observe(None, true, None).state, ReadinessState::NotReady);
        receipt.processed = 1;
        assert_eq!(
            observe(Some(&receipt), true, None).state,
            ReadinessState::NotReady
        );
        receipt.processed = 0;
        receipt.total = 0;
        assert_eq!(
            observe(Some(&receipt), true, None).state,
            ReadinessState::NotReady
        );
    }

    #[test]
    fn seed_and_train_select_inputs_while_index_requires_a_ready_catalog() {
        for id in [
            ReadinessActionId::SeedActors,
            ReadinessActionId::TrainClassifier,
        ] {
            assert!(maintenance_action(id, true, true, true, false, None).allowed);
            assert!(!maintenance_action(id, false, true, true, true, None).allowed);
            assert!(!maintenance_action(id, true, false, true, true, None).allowed);
            assert!(!maintenance_action(id, true, true, false, true, None).allowed);
        }
        let index = maintenance_action(
            ReadinessActionId::RebuildActorIndex,
            true,
            true,
            true,
            false,
            None,
        );
        assert!(!index.allowed);
        assert_eq!(
            index.disabled_reason.as_deref(),
            Some("actor_seed_required")
        );
        assert!(
            maintenance_action(
                ReadinessActionId::RebuildActorIndex,
                true,
                true,
                true,
                true,
                None
            )
            .allowed
        );
    }

    #[test]
    fn seed_action_requires_an_unoccupied_slot() {
        for (state, reason) in [
            ("queued", "actor_seed_in_progress"),
            ("running", "actor_seed_in_progress"),
            ("paused", "actor_seed_paused"),
        ] {
            let seed = maintenance_action(
                ReadinessActionId::SeedActors,
                true,
                true,
                true,
                false,
                Some(state),
            );
            assert!(!seed.allowed);
            assert_eq!(seed.disabled_reason.as_deref(), Some(reason));
        }
    }

    #[test]
    fn seeded_catalog_requires_matching_reader_visibility_before_search_is_ready() {
        let mut status: ActorIndexStatus = serde_json::from_value(json!({
            "protocol":ACTOR_INDEX_PROTOCOL,"deployment_id":"fixture-deployment","source_epoch":"fixture-source",
            "schema_version":ACTOR_INDEX_SCHEMA,"analyzer_version":ACTOR_INDEX_ANALYZER,
            "tantivy_version":"0.27.0","index_format_version":1,
            "active":{"generation":"fixture-generation","committed_checkpoint":10,"visible_checkpoint":10,"source_complete":true,"writer_epoch":1},
            "rebuilding":null,"retained_generations":0,"state":"ready","reason_code":null
        })).expect("synthetic owner observation");
        let mut source = actor_search_outbox::Observation {
            deployment_id: "fixture-deployment".into(),
            source_epoch: "fixture-source".into(),
            index_generation: "fixture-generation".into(),
            next_sequence: 10,
            acknowledged_sequence: 10,
            blocked: false,
            backfill_complete: true,
            seed_complete: true,
            rebuild_reason_code: String::new(),
            pressure_paused: false,
            pressure_reason: String::new(),
            backlog_paused: false,
        };
        let observe = |status: &ActorIndexStatus, source: &actor_search_outbox::Observation| {
            search_observation(status, source, "fixture-deployment", "2026-01-01T00:00:00Z")
        };
        let legacy_reader = observe(&status, &source);
        assert_eq!(legacy_reader.state, ReadinessState::Ready);
        assert_eq!(legacy_reader.record_count, None);
        status.visible_documents = Some(7);
        assert_eq!(observe(&status, &source).record_count, Some(7));
        source.seed_complete = false;
        assert_eq!(observe(&status, &source).state, ReadinessState::Running);
        source.seed_complete = true;
        let mut lagged = status.clone();
        lagged
            .active
            .as_mut()
            .expect("fixture reader")
            .visible_checkpoint = 9;
        assert_eq!(observe(&lagged, &source).state, ReadinessState::Running);
        source.blocked = true;
        assert_eq!(observe(&status, &source).state, ReadinessState::Degraded);
        source.rebuild_reason_code = "actor_index_correction_required".into();
        let correction_with_reader = observe(&status, &source);
        assert_eq!(correction_with_reader.state, ReadinessState::Degraded);
        assert_eq!(
            correction_with_reader.reason_code,
            "index_rebuild_correction_required"
        );
        assert!(correction_with_reader
            .explanation
            .contains("scan progress is saved"));
        assert!(correction_with_reader
            .explanation
            .contains("Review and correct"));
        source.blocked = false;
        source.rebuild_reason_code.clear();
        let mut recovery = status.clone();
        recovery.recovery_available = true;
        recovery.state = "degraded".into();
        assert_eq!(observe(&recovery, &source).state, ReadinessState::Degraded);
        let mut interrupted = status.clone();
        interrupted.rebuilding = interrupted.active.clone();
        source.rebuild_reason_code = "reindex_job_not_active".into();
        assert_eq!(
            observe(&status, &source).state,
            ReadinessState::Ready,
            "an old failed rebuild does not hide a complete active reader"
        );
        let stalled = observe(&interrupted, &source);
        assert_eq!(stalled.state, ReadinessState::Degraded);
        assert_eq!(stalled.reason_code, "index_rebuild_interrupted");
        source.rebuild_reason_code.clear();
        source.source_epoch = "old-source".into();
        let different_source = observe(&status, &source);
        assert_eq!(different_source.state, ReadinessState::Unavailable);
        assert_eq!(different_source.record_count, None);
        source.source_epoch = "fixture-source".into();
        let mut absent = status;
        absent.active = None;
        let missing_reader = observe(&absent, &source);
        assert_eq!(missing_reader.state, ReadinessState::NotReady);
        assert_eq!(missing_reader.record_count, None);
        source.blocked = true;
        source.rebuild_reason_code = "actor_index_correction_required".into();
        let correction_without_reader = observe(&absent, &source);
        assert_eq!(correction_without_reader.state, ReadinessState::NotReady);
        assert_eq!(
            correction_without_reader.reason_code,
            "index_rebuild_correction_required"
        );
        assert!(correction_without_reader
            .explanation
            .contains("scan progress is saved"));
        assert!(correction_without_reader
            .explanation
            .contains("Review and correct"));
        source.blocked = false;
        absent.rebuilding = interrupted.rebuilding;
        source.rebuild_reason_code = "reindex_job_not_active".into();
        let stopped_without_reader = observe(&absent, &source);
        assert_eq!(stopped_without_reader.state, ReadinessState::NotReady);
        assert_eq!(
            stopped_without_reader.reason_code,
            "index_rebuild_interrupted"
        );
    }

    #[test]
    fn private_check_urls_are_fixed_and_unknown_owners_are_refused() {
        let token = "synthetic-readiness-token-000000000000000";
        let probe = ReadinessProbe::new(
            ReadinessCheckId::Classifier,
            "http://classifier:8080",
            token,
        )
        .expect("configured classifier");
        assert_eq!(probe.url.path(), "/api/v1/health/ready");
        assert!(ReadinessProbe::new(
            ReadinessCheckId::Classifier,
            "http://classifier:8080/arbitrary",
            token
        )
        .is_err());
        assert!(ReadinessProbe::new(
            ReadinessCheckId::Registration,
            "http://classifier:8080",
            token
        )
        .is_err());
    }

    #[test]
    fn missing_or_unseeded_state_does_not_disable_an_available_repair_permission() {
        let action = action(ReadinessActionId::SeedActors, true, true, true);
        assert!(action.allowed);
        assert!(!super::action(ReadinessActionId::TrainClassifier, false, true, true).allowed);
        assert!(!super::action(ReadinessActionId::SeedActors, true, false, true).allowed);
        assert!(!super::action(ReadinessActionId::SeedActors, true, true, false).allowed);
        assert_eq!(
            unavailable(ReadinessCheckId::ActorSearch, "fixture").state,
            ReadinessState::Unknown
        );
    }
    #[test]
    fn configured_inputs_accept_the_initial_zero_revision() {
        let directory = tempfile::tempdir().expect("fixture directory");
        let file = directory.path().join("inputs.json");
        let input = serde_json::json!({"operation":"seed_actors","dataset":{"id":"staged-actors","kind":"actor_catalog","sha256":"a".repeat(64),"size_bytes":1024},"configuration_revision":0});
        std::fs::write(&file, serde_json::to_vec(&vec![input]).expect("JSON"))
            .expect("initial-revision fixture");
        let owners = ReadinessOwners::new("deployment-a".into(), vec![])
            .expect("owners")
            .with_configured_inputs_file(Some(&file))
            .expect("initial revision is a valid observed configuration");
        assert_eq!(
            owners
                .configured_input(MaintenanceOperation::SeedActors)
                .expect("configured seed input")
                .configuration_revision,
            0
        );
    }

    #[test]
    fn platform_display_name_is_optional_validated_and_never_host_derived() {
        let owners = ReadinessOwners::new("deployment-a".into(), vec![]).expect("owners");
        assert!(owners.platform_display_name.is_none());
        let named = owners
            .clone()
            .with_platform_display_name(Some("  Studio rack  ".into()))
            .expect("valid label");
        assert_eq!(named.platform_display_name.as_deref(), Some("Studio rack"));
        let cleared = named
            .with_platform_display_name(None)
            .expect("absent label is allowed");
        assert!(cleared.platform_display_name.is_none());
        for bad in ["", "   ", "line\nbreak", &"x".repeat(65)] {
            assert!(
                owners
                    .clone()
                    .with_platform_display_name(Some(bad.to_owned()))
                    .is_err(),
                "{bad:?} must be rejected"
            );
        }
    }

    #[test]
    fn configured_inputs_are_bounded_unambiguous_and_purpose_checked() {
        let directory = tempfile::tempdir().expect("fixture directory");
        let file = directory.path().join("inputs.json");
        let input = serde_json::json!({"operation":"seed_actors","dataset":{"id":"staged-actors","kind":"actor_catalog","sha256":"a".repeat(64),"size_bytes":1024},"configuration_revision":3});
        std::fs::write(
            &file,
            serde_json::to_vec(&vec![input.clone()]).expect("JSON"),
        )
        .expect("fixture");
        let owners = ReadinessOwners::new("deployment-a".into(), vec![])
            .expect("owners")
            .with_configured_inputs_file(Some(&file))
            .expect("configured input");
        assert!(owners
            .configured_input(MaintenanceOperation::SeedActors)
            .is_some());
        assert!(owners
            .configured_input(MaintenanceOperation::TrainClassifier)
            .is_none());
        std::fs::write(
            &file,
            serde_json::to_vec(&vec![input.clone(), input.clone()]).expect("JSON"),
        )
        .expect("duplicate fixture");
        assert!(ReadinessOwners::new("deployment-a".into(), vec![])
            .expect("owners")
            .with_configured_inputs_file(Some(&file))
            .is_err());
        let mut mismatch = input;
        mismatch["operation"] = serde_json::json!("train_classifier");
        std::fs::write(&file, serde_json::to_vec(&vec![mismatch]).expect("JSON"))
            .expect("mismatched fixture");
        assert!(ReadinessOwners::new("deployment-a".into(), vec![])
            .expect("owners")
            .with_configured_inputs_file(Some(&file))
            .is_err());
    }
}
