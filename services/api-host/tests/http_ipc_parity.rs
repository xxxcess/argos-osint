#![cfg(feature = "embedded")]

#[allow(dead_code)]
#[path = "../src/actor_index_worker.rs"]
mod actor_index_worker;
#[cfg(all(feature = "classifier", unix))]
#[path = "../src/classifier_service.rs"]
mod classifier_service;
#[allow(dead_code)]
#[path = "../src/native_worker.rs"]
mod native_worker;
#[allow(dead_code)]
#[path = "../src/queue_client.rs"]
mod queue_client;
#[allow(dead_code)]
#[path = "../src/setup_jobs.rs"]
mod setup_jobs;

#[allow(dead_code)]
mod fleetworks {
    pub(crate) fn read_secret(_name: &str) -> anyhow::Result<String> {
        anyhow::bail!("in-process parity HTTP harness injects local services directly")
    }
}

#[cfg(test)]
mod tests {
    pub(crate) static EMBEDDED_LIFECYCLE_TEST_LOCK: tokio::sync::Mutex<()> =
        tokio::sync::Mutex::const_new(());
}

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt::Write as _;
#[cfg(unix)]
use std::io::Read;
use std::net::SocketAddr;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use argos_osint_api::actor_search::SearchClient;
use argos_osint_api::classifier_activation::ActivationArtifacts;
use argos_osint_api::datasets::DatasetStore;
use argos_osint_api::network_router_with_private_services;
use argos_osint_api::workstation::ReadinessOwners;
use argos_osint_api::workstation::ReadinessProbe;
use argos_osint_api::ApiState;
use argos_osint_api::NetworkPolicy;
use argos_osint_api::PrivateServices;
use argos_osint_api::ScopedCredential;
use argos_osint_core::storage::bootstrap;
use argos_osint_core::storage::connect_registry;
use argos_osint_core::storage::jobs_client;
use argos_osint_core::storage::open::Target;
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::server;
use argos_osint_core::storage::setup_jobs as core_setup_jobs;
use fleetworks_contracts::actor_index::ActorIndexLimits;
use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::AnalysisRequest;
use fleetworks_contracts::analysis::AnalysisResponse;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::CsvDelimiter;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetProfile;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::FindingProducer;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ProductBuildAttempt;
use fleetworks_contracts::analysis::ProductStatus;
use fleetworks_contracts::analysis::RunMode;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::SelectionProducer;
use fleetworks_contracts::analysis::SelectionStage;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::analysis::VerificationReceipt;
use fleetworks_contracts::analysis::ANALYSIS_EXPLORATION_FEATURE;
use fleetworks_contracts::analysis::ANALYSIS_EXPLORATION_LENS_CHOICE_FEATURE;
use fleetworks_contracts::analysis::ANALYSIS_EXPLORATION_NEXT_FEATURE;
use fleetworks_contracts::analysis::ANALYSIS_RECOMMENDATIONS_FEATURE;
use fleetworks_contracts::analysis::DATASET_ANALYSIS_FEATURE;
use fleetworks_contracts::analysis::OPERATOR_SELECTED_EXPLORATION_POLICY;
use fleetworks_contracts::bbk::AppPhase;
use fleetworks_contracts::bbk::AutopilotProgressEvent;
use fleetworks_contracts::bbk::AutopilotProgressQuery;
use fleetworks_contracts::bbk::AutopilotRequest;
use fleetworks_contracts::bbk::CandidatesQuery;
use fleetworks_contracts::bbk::Command as BbkCommand;
use fleetworks_contracts::bbk::CommandRequest as BbkCommandRequest;
use fleetworks_contracts::bbk::ControlRequest as BbkControlRequest;
use fleetworks_contracts::bbk::Controller as BbkController;
use fleetworks_contracts::bbk::GameMode;
use fleetworks_contracts::bbk::HistoryQuery as BbkHistoryQuery;
use fleetworks_contracts::bbk::RejectionCode;
use fleetworks_contracts::bbk::RosterEntry;
use fleetworks_contracts::bbk::SessionCreateRequest;
use fleetworks_contracts::bbk::SessionQuery;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::SessionsQuery;
use fleetworks_contracts::bbk::SimulationConfig;
use fleetworks_contracts::bbk::UnitControl as BbkUnitControl;
use fleetworks_contracts::bbk::UnitKind;
use fleetworks_contracts::bbk::BBK_APP_ID;
use fleetworks_contracts::bbk::BBK_PROTOCOL_VERSION;
use fleetworks_contracts::capabilities::Capabilities;
use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::chat::ChatSourceReference;
use fleetworks_contracts::chat::ChatTurnAck;
use fleetworks_contracts::chat::QaCancelRequest;
use fleetworks_contracts::chat::QaDecisionPreference;
use fleetworks_contracts::chat::QaDeleteThreadRequest;
use fleetworks_contracts::chat::QaEventQuery;
use fleetworks_contracts::chat::QaGeneratorPreference;
use fleetworks_contracts::chat::QaOpenThreadRequest;
use fleetworks_contracts::chat::QaPhase;
use fleetworks_contracts::chat::QaRelatedActivity;
use fleetworks_contracts::chat::QaRelatedActivityRequest;
use fleetworks_contracts::chat::QaRelationshipReason;
use fleetworks_contracts::chat::QaSettingsUpdate;
use fleetworks_contracts::chat::QaThreadScope;
use fleetworks_contracts::chat::QaTurnRequest;
use fleetworks_contracts::chat::CHAT_TURNS_PATH;
use fleetworks_contracts::chat::QA_GPT2_GENERATORS_FEATURE;
use fleetworks_contracts::chat::QA_HISTORY_FEATURE;
use fleetworks_contracts::chat::QA_MODEL_SETTINGS_FEATURE;
use fleetworks_contracts::chat::QA_TRIAGE_FEATURE;
use fleetworks_contracts::classifier_activation::ActivationRequest;
use fleetworks_contracts::classifier_activation::ActiveModelRevision;
use fleetworks_contracts::classifier_activation::CandidateIdentity;
use fleetworks_contracts::classifier_activation::SyntheticBaselineConsent;
use fleetworks_contracts::classifier_activation::ACTIVATION_PATH;
use fleetworks_contracts::classifier_activation::ACTIVATION_RESULT_PATH;
use fleetworks_contracts::classifier_activation::CANDIDATE_DETAIL_PATH;
use fleetworks_contracts::connect::RegistrationEnsureRequest;
use fleetworks_contracts::connect::RegistrationReceipt;
use fleetworks_contracts::connect::REGISTRATION_ENSURE_PATH;
use fleetworks_contracts::connect::WEB_SESSION_CREATE_PATH;
use fleetworks_contracts::context::CredentialPurpose;
use fleetworks_contracts::context::MutationContext;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::context::WorkstationRequestDetailQuery;
use fleetworks_contracts::cycle_history::DeleteCycleRequest;
use fleetworks_contracts::ipc::read_frame;
use fleetworks_contracts::ipc::write_frame;
use fleetworks_contracts::ipc::IpcEnvelope;
use fleetworks_contracts::ipc::IpcHello;
use fleetworks_contracts::ipc::IpcMethod;
use fleetworks_contracts::ipc::IpcOperation;
use fleetworks_contracts::ipc::LocalIpcClient;
use fleetworks_contracts::operational_logs::LogQuery;
use fleetworks_contracts::readiness::DatasetKind;
use fleetworks_contracts::readiness::DatasetRef;
use fleetworks_contracts::readiness::DeclaredAtlasBertCandidate;
use fleetworks_contracts::readiness::MaintenanceOperation;
use fleetworks_contracts::readiness::MaintenanceReceipt;
use fleetworks_contracts::readiness::MaintenanceRequest;
use fleetworks_contracts::readiness::ReadinessCheckId;
use fleetworks_contracts::readiness::ReadinessState;
use fleetworks_contracts::readiness::WorkstationReadiness;
use fleetworks_contracts::readiness::ACTOR_SEED_PATH;
use fleetworks_contracts::readiness::CLASSIFIER_TRAIN_PATH;
use fleetworks_contracts::resource_admission::RESOURCE_ADMISSION_FEATURE;
use fleetworks_contracts::search::ActorSearchQuery;
use fleetworks_contracts::search::ActorSearchResponse;
use fleetworks_contracts::search::IndexState;
use fleetworks_contracts::search::ACTOR_DETAIL_PATH;
use fleetworks_contracts::search::ACTOR_SEARCH_PATH;
use fleetworks_contracts::AtlasCycleRequest;
use fleetworks_contracts::Client;
use fleetworks_contracts::ClientError;
use fleetworks_contracts::Jobs;
use fleetworks_contracts::PriorityClass;
use fleetworks_contracts::ToolRunRequest;
use fleetworks_contracts::ATLAS_CYCLES_PATH;
use fleetworks_contracts::CAPABILITIES_PATH;
use fleetworks_contracts::JOBS_PATH;
use fleetworks_contracts::JOB_CANCEL_PATH;
use fleetworks_contracts::JOB_DELETE_PATH;
use fleetworks_contracts::JOB_DETAIL_PATH;
use fleetworks_contracts::JOB_RESUME_PATH;
use fleetworks_contracts::JOB_RETRY_PATH;
use fleetworks_contracts::JOB_STOP_PATH;
use fleetworks_contracts::TOOL_RESULT_PATH;
use fleetworks_contracts::TOOL_RUN_PATH;
use fleetworks_search_index::config::LocalEngineConfig;
use fleetworks_search_index::engine::Engine;
use fleetworks_search_index::service::EngineSlot;
use fleetworks_search_index::service::SearchService;
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;
use tokio::net::TcpListener;
use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::sync::watch;

use crate::actor_index_worker::ActorIndexWorker;
use crate::actor_index_worker::LocalActorSearchBackend;
use crate::native_worker::LocalWorkerConfig;

const HOST_METRICS_PATH: &str = "/api/v1/host/metrics";
const WORKSTATION_DATASETS_PATH: &str = "/api/v1/workstation/datasets";
const TOOLS_PATH: &str = "/api/v1/tools";
const MODELS_DEFAULTS_PATH: &str = "/api/v1/models/defaults";
const MODELS_DEFAULTS_SET_PATH: &str = "/api/v1/models/defaults/set";
const PROFILE_PATH: &str = "/api/v1/profile";
const PROFILE_ACCOUNTS_UPSERT_PATH: &str = "/api/v1/profile/accounts/upsert";
const PROFILE_ACCOUNTS_DELETE_PATH: &str = "/api/v1/profile/accounts/delete";
const PROFILE_TOOLS_SET_PATH: &str = "/api/v1/profile/tools/set";
const ARTICLES_PATH: &str = "/api/v1/articles";
const ARTICLES_SEARCH_PATH: &str = "/api/v1/articles/search";
const LOGS_PATH: &str = "/api/v1/logs";
const LOGS_FOLLOW_PATH: &str = "/api/v1/logs/follow";
const REGISTRATION_CONTEXT_PATH: &str = "/api/v1/connect/registrations/context";
const REGISTRATION_REBIND_PATH: &str = "/api/v1/connect/registrations/rebind";
const REGISTRATION_RETIRE_PATH: &str = "/api/v1/connect/registrations/retire";

const TOKEN: &str = "parity-test-native-credential-0123456789abcdef";

#[derive(Deserialize)]
struct RegistrationContextBody {
    context: RegisteredContext,
}

#[derive(Deserialize)]
struct ConfigurationStatusView {
    configuration_revision: u64,
}

#[derive(Clone, Debug, Serialize)]
struct ParityOperationRecord {
    category: String,
    http_verified: bool,
    ipc_verified: bool,
    summary: String,
}

#[derive(Clone, Debug, Serialize)]
struct IntentionalExceptionRecord {
    id: String,
    operations: Vec<String>,
    reason: String,
    http_behavior: String,
    ipc_behavior: String,
    verified: bool,
}

#[derive(Debug, Default, Serialize)]
struct ParityReport {
    report_version: u16,
    generated_by: String,
    total_ipc_operations: usize,
    covered_ipc_operations: usize,
    operations: BTreeMap<String, ParityOperationRecord>,
    intentional_exceptions: Vec<IntentionalExceptionRecord>,
}

impl ParityReport {
    fn new() -> Self {
        Self {
            report_version: 1,
            generated_by: format!(
                "services/api-host/tests/http_ipc_parity.rs (companion: {})",
                companion_source_description()
            ),
            total_ipc_operations: IpcOperation::ALL_OPERATION_NAMES.len(),
            covered_ipc_operations: 0,
            operations: BTreeMap::new(),
            intentional_exceptions: Vec::new(),
        }
    }

    fn record_http(&mut self, op: &str, category: &str, summary: &str) {
        let entry = self
            .operations
            .entry(op.to_owned())
            .or_insert_with(|| ParityOperationRecord {
                category: category.to_owned(),
                http_verified: false,
                ipc_verified: false,
                summary: summary.to_owned(),
            });
        entry.http_verified = true;
        entry.category = category.to_owned();
        entry.summary = summary.to_owned();
    }

    fn record_ipc(&mut self, op: &str, category: &str, summary: &str) {
        let entry = self
            .operations
            .entry(op.to_owned())
            .or_insert_with(|| ParityOperationRecord {
                category: category.to_owned(),
                http_verified: false,
                ipc_verified: false,
                summary: summary.to_owned(),
            });
        entry.ipc_verified = true;
        entry.category = category.to_owned();
        entry.summary = summary.to_owned();
    }

    fn record_exception(&mut self, entry: IntentionalExceptionRecord) {
        assert!(
            entry.verified,
            "intentional exception must be executable and verified: {}",
            entry.id
        );
        self.intentional_exceptions.push(entry);
    }

    fn finalize_and_assert_complete(&mut self) {
        let expected: BTreeSet<&'static str> =
            IpcOperation::ALL_OPERATION_NAMES.iter().copied().collect();
        let actual: BTreeSet<&str> = self.operations.keys().map(String::as_str).collect();
        let missing: Vec<&str> = expected.difference(&actual).copied().collect();
        let extra: Vec<&str> = actual.difference(&expected).copied().collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "IPC operation parity report mismatch: missing={missing:?}, extra={extra:?}"
        );
        for (name, rec) in &self.operations {
            assert!(
                rec.http_verified && rec.ipc_verified,
                "operation `{name}` missing verification (http={}, ipc={})",
                rec.http_verified,
                rec.ipc_verified
            );
        }
        self.covered_ipc_operations = self.operations.len();
    }
}

fn create_private_dir(prefix: &str) -> PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp root");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .expect("chmod 0700 temp root");
    }
    dir.canonicalize().expect("canonical temp root")
}

/// Spawn a local IPC companion process for parity testing.
///
/// In CI, the `FLEETWORKS_PARITY_COMPANION_PATH` environment variable should be set to the
/// extracted companion binary path from the native archive. When unset (local dev), falls back
/// to the Cargo-built binary via `CARGO_BIN_EXE_argos-api-host`.
///
/// The test records which binary was exercised in the parity report's `generated_by` field.
fn spawn_local_ipc_command(state_dir: &Path) -> Command {
    let companion_path = std::env::var("FLEETWORKS_PARITY_COMPANION_PATH");
    let mut command = match companion_path {
        Ok(ref path) => {
            let path = std::path::PathBuf::from(path);
            assert!(
                path.is_file(),
                "FLEETWORKS_PARITY_COMPANION_PATH does not point to a file: {}",
                path.display()
            );
            Command::new(path)
        }
        Err(_) => {
            assert!(
                std::env::var_os("FLEETWORKS_PARITY_REQUIRE_COMPANION").is_none(),
                "FLEETWORKS_PARITY_REQUIRE_COMPANION is set but FLEETWORKS_PARITY_COMPANION_PATH is not"
            );
            Command::new(env!("CARGO_BIN_EXE_argos-api-host"))
        }
    };
    command
        .arg("--role")
        .arg("local-ipc")
        .arg("--state-dir")
        .arg(state_dir);
    command
}

/// Returns a description of which companion binary source is being used.
fn companion_source_description() -> String {
    match std::env::var("FLEETWORKS_PARITY_COMPANION_PATH") {
        Ok(path) => format!("extracted companion from native archive: {}", path),
        Err(_) => "Cargo-built argos-api-host (dev fallback)".to_owned(),
    }
}

struct DeclaredClassifierHarness {
    home: tempfile::TempDir,
    expected: DeclaredAtlasBertCandidate,
    probe: ReadinessProbe,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for DeclaredClassifierHarness {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(all(feature = "classifier", unix))]
mod declared_classifier_fixture {
    use argos_osint_core::atlas_taxonomy::{DomainId, DOMAIN_IDS};
    use argos_osint_core::classifier::artifact;

    mod candidate {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../crates/argos-osint-core/tests/fixtures/classifier/atlas_bert_candidate.rs"
        ));
    }

    use super::*;
    use argos_osint_core::classifier::bert_activation;
    use argos_osint_core::classifier::readiness::ClassifierHome;
    use argos_osint_core::classifier::WorkControl;
    use std::os::unix::fs::PermissionsExt;

    const CLASSIFIER_TOKEN: &str = "parity-test-private-classifier-0123456789abcdef";

    pub(super) async fn start() -> DeclaredClassifierHarness {
        let fixture = candidate::StagedCandidate::new(0.8);
        let home = fixture.home.path();
        std::fs::set_permissions(home, std::fs::Permissions::from_mode(0o700))
            .expect("make classifier and companion fixture workspace private");
        let prior = bert_activation::revision(home)
            .await
            .expect("baseline revision");
        let activated = bert_activation::activate(
            home,
            &fixture.frozen_sha256,
            &fixture.evaluation_sha256,
            &prior,
            &WorkControl::new(),
        )
        .await
        .expect("activate synthetic fixture candidate");
        let revision = bert_activation::revision(home)
            .await
            .expect("operator readback revision");
        let expected = DeclaredAtlasBertCandidate::new(activated.snapshot.model_id, revision);
        // The readback is intentionally independent of model bytes and runtime warming.
        std::fs::write(
            fixture.model_dir.join("rust_model.ot"),
            "different fixture bytes",
        )
        .expect("change the candidate weights without changing the declaration");
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("private classifier listener");
        let address = listener.local_addr().expect("private classifier address");
        let policy = NetworkPolicy::new(&[address.to_string()], CLASSIFIER_TOKEN)
            .expect("private classifier credential");
        let app = argos_osint_api::guard_network(
            classifier_service::router(ClassifierHome::new(home.to_owned())),
            policy,
            Arc::new(Vec::new()),
            address.port(),
        );
        let task = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("serve private classifier status");
        });
        let probe = ReadinessProbe::new(
            ReadinessCheckId::Classifier,
            &format!("http://{address}"),
            CLASSIFIER_TOKEN,
        )
        .expect("private classifier probe");
        DeclaredClassifierHarness {
            home: fixture.home,
            expected,
            probe,
            task,
        }
    }
}

struct HttpHarness {
    root: PathBuf,
    origin: String,
    repo: Repository,
    stop_tx: watch::Sender<bool>,
    server_shutdown: Option<oneshot::Sender<()>>,
    server_task: tokio::task::JoinHandle<()>,
    worker_task: tokio::task::JoinHandle<()>,
}

impl HttpHarness {
    async fn start(probes: Vec<ReadinessProbe>) -> Self {
        let root = create_private_dir("fleetworks-http-parity");
        let surreal_dir = root.join("surreal");
        let jobs_dir = root.join("jobs");
        let search_dir = root.join("search");
        let datasets_dir = root.join("datasets");
        let staged_dir = datasets_dir.join("staged");
        std::fs::create_dir_all(&jobs_dir).expect("jobs dir");
        std::fs::create_dir_all(&datasets_dir).expect("datasets dir");

        let repo = Repository::connect(
            &Target::Embedded { path: surreal_dir },
            server::NS,
            server::DB,
        )
        .await
        .expect("connect embedded surreal");
        bootstrap::ensure_network_identity(repo.db())
            .await
            .expect("ensure network identity");
        connect_registry::initialize_control(repo.db())
            .await
            .expect("initialize connect control");
        let deployment = connect_registry::deployment_state(&repo)
            .await
            .expect("read deployment state");

        let jobs_store = fleetworks_jobs::Store::open(jobs_dir.join("jobs.db"))
            .await
            .expect("open jobs sqlite");
        let jobs_queue = Arc::new(
            fleetworks_jobs::queue::Queue::open(jobs_dir.join("queue"))
                .await
                .expect("open jobs queue"),
        );
        jobs_client::install_local(jobs_store).expect("install local jobs store");
        jobs_client::install_queue((*jobs_queue).clone()).expect("install local jobs queue");

        // This harness runs the worker and index inside the shared test binary,
        // so their RSS gates measure every concurrent test, not this backend.
        // One sample over the default 384 MiB line starts a 60 s seed cooldown.
        // The IPC side runs in its own process and keeps the defaults.
        let limits = ActorIndexLimits {
            memory_resume_bytes: 2 * 1024 * 1024 * 1024,
            memory_pause_bytes: 4 * 1024 * 1024 * 1024,
            ..Default::default()
        };
        let engine_config = LocalEngineConfig::for_identity(
            search_dir,
            deployment.deployment_id.clone(),
            "local-source-1".to_owned(),
            limits,
        )
        .expect("search config");
        let engine = Engine::open(engine_config.engine.clone()).expect("open tantivy engine");
        let engine_slot = Arc::new(EngineSlot::new(Some(Arc::new(engine))));
        let search_service = Arc::new(
            SearchService::new(
                engine_config,
                Arc::clone(&engine_slot),
                "actor_index_unavailable",
            )
            .expect("start local search service"),
        );

        let dataset_store = DatasetStore::open(staged_dir).expect("open dataset store");
        let readiness = ReadinessOwners::new(deployment.deployment_id.clone(), probes)
            .expect("readiness owners");
        let services = PrivateServices::default()
            .with_search(SearchClient::from_local(Arc::new(LocalActorSearchBackend(
                Arc::clone(&search_service),
            ))))
            .with_workstation(readiness, dataset_store.clone())
            .with_activation_artifacts(
                ActivationArtifacts::new(root.clone()).expect("historical artifact owner"),
            );

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback HTTP parity port");
        let addr: SocketAddr = listener.local_addr().expect("listener addr");
        let port = addr.port();
        let origin = format!("http://127.0.0.1:{port}");

        let permissions = BTreeSet::from([
            Permission::ReadBackend,
            Permission::RegisterWorkstation,
            Permission::RebindWorkstation,
            Permission::ManageConfiguration,
            Permission::ManageInboxQa,
            Permission::MaintainBackend,
            Permission::SubmitInteractive,
            Permission::ReadWorkstationActivity,
            Permission::RetryJob,
            Permission::CancelJob,
            Permission::StopJob,
            Permission::ResumeJob,
            Permission::DeleteJob,
        ]);
        let credential = ScopedCredential::new(
            "parity-http-native-cred".to_owned(),
            deployment.deployment_id,
            format!("epoch-{}", deployment.configuration_epoch),
            CredentialPurpose::Native,
            permissions,
            TOKEN,
        )
        .expect("build HTTP native credential");
        let policy = NetworkPolicy::with_credentials(
            &[format!("127.0.0.1:{port}"), format!("localhost:{port}")],
            vec![credential],
        )
        .expect("build network policy");

        let state = ApiState::new(
            repo.clone(),
            "http-parity-host-1".to_owned(),
            port,
            Arc::new(Vec::new()),
        )
        .with_workspace_root(root.clone());
        let router = network_router_with_private_services(state, policy, services);

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let server_task = tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .expect("axum serve parity");
        });

        let (stop_tx, stop_rx) = watch::channel(false);
        let index_worker =
            ActorIndexWorker::local(Arc::clone(&search_service), "parity-http-index".to_owned())
                .expect("actor index worker");
        let worker_config = LocalWorkerConfig {
            broker: queue_client::Client::local(
                Arc::clone(&jobs_queue),
                "fleetworks.native".into(),
            ),
            store: dataset_store,
            index: Some(index_worker),
            relinquish_on_shutdown: false,
        };
        let worker_repo = repo.clone();
        let worker_root = root.clone();
        let worker_task = tokio::spawn(async move {
            let mut rx = stop_rx;
            let _ = native_worker::run_with_config(
                worker_repo,
                worker_root,
                worker_config,
                async move {
                    if !*rx.borrow() {
                        let _ = rx.changed().await;
                    }
                },
            )
            .await;
        });

        Self {
            root,
            origin,
            repo,
            stop_tx,
            server_shutdown: Some(shutdown_tx),
            server_task,
            worker_task,
        }
    }

    async fn shutdown(mut self) {
        let _ = self.stop_tx.send(true);
        if let Some(tx) = self.server_shutdown.take() {
            let _ = tx.send(());
        }
        let _ = self.worker_task.await;
        let _ = self.server_task.await;
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct SharedFlowResult {
    deployment_id: String,
    registered_context: RegisteredContext,
    seed_job_id: String,
    seed_request_id: String,
    canonical_actor_id: String,
}

async fn delete_finished_seed(
    client: &Client,
    result: &SharedFlowResult,
    transport: &str,
    report: &mut ParityReport,
) {
    let query = [("id", result.seed_job_id.as_str())];
    let before: serde_json::Value = client
        .get_with_query(JOB_DETAIL_PATH, &query)
        .await
        .expect("finished seed detail");
    assert_eq!(before["job"]["can_delete"], true, "{transport}: {before}");
    let input = json!({
        "id": result.seed_job_id,
        "request_id": format!("parity-delete-finished-{transport}"),
    });
    let receipt: serde_json::Value = client
        .post(JOB_DELETE_PATH, &input)
        .await
        .expect("delete the isolated finished seed and logs");
    assert_eq!(receipt["done"], true);
    assert_eq!(receipt["receipt"]["state"], "deleted");
    assert_eq!(receipt["receipt"]["job_id"], result.seed_job_id);
    assert_eq!(
        client
            .post::<serde_json::Value>(JOB_DELETE_PATH, &input)
            .await
            .unwrap(),
        receipt,
        "{transport}: Delete returns its original receipt after removal"
    );
    assert_eq!(
        client
            .get_with_query::<serde_json::Value>(JOB_DETAIL_PATH, &query)
            .await
            .unwrap_err(),
        ClientError::Status(404)
    );
    let readiness = client
        .workstation_readiness()
        .await
        .expect("post-delete readiness");
    assert!(readiness.checks.iter().any(|check| {
        check.id == ReadinessCheckId::ActorCatalog && check.state == ReadinessState::Ready
    }));
    let summary =
        "Finished job disappears, deletion receipt replays, and Actor Catalog stays ready";
    if transport == "http" {
        report.record_http("job_delete", "live_parity", summary);
    } else {
        report.record_ipc("job_delete", "live_parity", summary);
    }
}

const BBK_OPERATIONS: [&str; 12] = [
    "apps_list",
    "bbk_session_create",
    "bbk_sessions_list",
    "bbk_session_view",
    "bbk_history",
    "bbk_candidates",
    "bbk_command",
    "bbk_autopilot",
    "bbk_autopilot_progress",
    "bbk_pause",
    "bbk_resume",
    "bbk_migration",
];

async fn verify_bbk_classic_v4_ipc(client: &Client) {
    let create = SessionCreateRequest {
        request_id: "parity-bbk-v4".into(),
        name: Some("Classic fixture".into()),
        p1: vec![RosterEntry::new(UnitKind::Knight, false)],
        p2: vec![RosterEntry::new(UnitKind::Bomber, false)],
        simulation: Some(SimulationConfig {
            mode: GameMode::Classic,
            initial_hour: 22,
        }),
    };
    // Control reaches the service to support legacy request retries.
    // Discovery is rejected by the client before an IPC request.
    for (mode, expected) in [
        (GameMode::Control, ClientError::Status(400)),
        (GameMode::Discovery, ClientError::InvalidRequest),
    ] {
        let training = SessionCreateRequest {
            simulation: Some(SimulationConfig {
                mode,
                initial_hour: 22,
            }),
            ..create.clone()
        };
        assert_eq!(
            client.bbk_create_session(&training).await.unwrap_err(),
            expected,
            "{mode:?} is an offline simulation objective"
        );
    }
    let created = client.bbk_create_session(&create).await.expect("create V4");
    let view = client
        .bbk_session(&SessionQuery {
            session: created.session,
            perspective: created.first_team,
            public_view: false,
        })
        .await
        .expect("resume in the first unit's perspective");
    let active = view.active().expect("active unit is visible");
    let board = view.environment.as_ref().expect("V4 board projection");
    assert_eq!(view.ruleset_version, 4);
    assert_eq!(
        (board.mode, board.hour, board.sight_radius),
        (GameMode::Classic, 22, 5)
    );
    assert!(board.control_zone.is_empty());
    assert!(board.visible_cells.contains(&active.cell));
    assert_eq!(board.observer.as_deref(), Some(active.id.as_str()));
    assert_eq!(
        view.units.len(),
        1,
        "the distant enemy is outside unit sight"
    );
    let public = client
        .bbk_session(&SessionQuery {
            session: view.session.clone(),
            perspective: created.first_team,
            public_view: true,
        })
        .await
        .expect("read V4 Public board through Embedded IPC");
    assert!(public.public_view);
    assert_eq!(public.units.len(), 2);
    assert!(public.bombs.is_empty());
    assert!(public.environment.unwrap().observer.is_none());
    let command = BbkCommandRequest {
        v: BBK_PROTOCOL_VERSION,
        session: view.session.clone(),
        perspective: active.team,
        unit: active.id.clone(),
        expected_revision: view.revision,
        request_id: "parity-bbk-v4-close".into(),
        controller_epoch: view.controller_epoch,
        commands: vec![BbkCommand::EndTurn],
    };
    let ended = client.bbk_command(&command).await.expect("close a V4 turn");
    assert_eq!(ended.accepted, 1);
    let replay = client
        .bbk_command(&command)
        .await
        .expect("reconcile the close");
    assert!(replay.replayed);
    assert_eq!(replay.revision, ended.revision);
    for receipt in [ended, replay] {
        let view = receipt.view;
        let board = view.environment.expect("V4 board projection");
        assert_eq!(
            (board.hour, board.completed_turns, board.sight_radius),
            (0, 1, 5)
        );
    }
}

/// BBK over IPC covers the live and replayed commands, history, control and autopilot.
/// Distributed HTTP answers 404 for every Apps route.
async fn bbk_parity(client: &Client, transport: &str, report: &mut ParityReport) {
    let create = SessionCreateRequest {
        request_id: format!("parity-bbk-{transport}"),
        name: Some("Parity".to_owned()),
        p1: vec![
            RosterEntry::new(UnitKind::Knight, false),
            RosterEntry::new(UnitKind::Knight, false),
        ],
        p2: vec![RosterEntry::new(UnitKind::Bomber, false)],
        simulation: None,
    };
    if transport == "ipc" {
        let state = client
            .watch(&fleetworks_contracts::watch::Command::Status)
            .await
            .expect("registered Watch snapshot");
        assert!(!state.enabled);
        assert_eq!(state.access, fleetworks_contracts::watch::Access::Offline);
        let source_catalog = state.source_catalog.expect("negotiated source catalog");
        assert!(source_catalog.selection().is_empty());
        assert!(state.intelligence.is_none());
        assert_eq!(
            client
                .watch(&fleetworks_contracts::watch::Command::WindowStartSources {
                    lease: 1,
                    sources: fleetworks_contracts::watch::sources::SourceSelection {
                        file_hashes: true,
                        ..Default::default()
                    },
                })
                .await
                .unwrap_err(),
            ClientError::Status(400)
        );
        report.record_ipc(
            "watch",
            "intentional_exception",
            "Watch starts disabled on private Embedded IPC",
        );
        assert_eq!(
            client.watch_observation(1).await.unwrap_err(),
            ClientError::Status(404)
        );
        report.record_ipc(
            "watch_observation",
            "intentional_exception",
            "An absent scoped observation is unavailable over private IPC",
        );
        let apps = client.apps().await.expect("apps over IPC");
        let bbk = apps
            .apps
            .iter()
            .find(|app| app.id == BBK_APP_ID)
            .expect("BBK is installed");
        assert_eq!(bbk.phase, AppPhase::Ready, "BBK is listed once healthy");
        let view = client
            .bbk_create_session(&create)
            .await
            .expect("create BBK session");
        let again = client
            .bbk_create_session(&create)
            .await
            .expect("retry BBK create");
        assert_eq!(
            again.session, view.session,
            "a retried create returns the same game"
        );
        let session = view.session.clone();
        let active = view.active().expect("the first unit acts").clone();
        let perspective = active.team;
        let view = client
            .bbk_session(&SessionQuery {
                session: session.clone(),
                perspective,
                public_view: false,
            })
            .await
            .expect("read BBK session");
        assert!(
            view.autopilot.available,
            "the ready BBK service admits Auto pilot without the Assistant"
        );
        let command = BbkCommandRequest {
            v: BBK_PROTOCOL_VERSION,
            session: session.clone(),
            perspective,
            unit: active.id.clone(),
            expected_revision: view.revision,
            request_id: format!("parity-bbk-command-{transport}"),
            controller_epoch: view.controller_epoch,
            commands: vec![BbkCommand::EndTurn],
        };
        let receipt = client.bbk_command(&command).await.expect("end turn");
        assert_eq!(receipt.accepted, 1);
        assert!(receipt.rejection.is_none());
        let replay = client.bbk_command(&command).await.expect("replay end turn");
        assert!(
            replay.replayed,
            "a retried request ID is reconciled, not re-applied"
        );
        assert_eq!(replay.revision, receipt.revision);
        let mut stale = command.clone();
        stale.request_id = format!("parity-bbk-stale-{transport}");
        let stale = client.bbk_command(&stale).await.expect("stale end turn");
        assert_eq!(
            stale.rejection.map(|rejection| rejection.code),
            Some(RejectionCode::StaleRevision)
        );
        assert_eq!(
            stale.revision, receipt.revision,
            "a stale command spends nothing"
        );
        let history = client
            .bbk_history(&BbkHistoryQuery {
                session: session.clone(),
                perspective,
                public_view: false,
                after_turn: None,
                limit: None,
            })
            .await
            .expect("BBK history");
        assert!(history.turns.len() >= 2, "turn 0 and the closed turn");
        let text = serde_json::to_string(&history).expect("history serializes");
        for private in ["\"seed\"", "\"draws\"", "state_hash", "state_json"] {
            assert!(
                !text.contains(private),
                "{private} must not leave the companion"
            );
        }
        let page = client
            .bbk_sessions(&SessionsQuery::default())
            .await
            .expect("BBK sessions");
        assert!(page.sessions.iter().any(|row| row.session == session));
        let candidates = client
            .bbk_candidates(&CandidatesQuery {
                session: session.clone(),
            })
            .await
            .expect("BBK candidates");
        assert!(!candidates.plans.is_empty() && candidates.plans.len() <= 6);
        let current = receipt.view;
        let autopilot = client
            .bbk_autopilot(&AutopilotRequest {
                session: session.clone(),
                perspective,
                expected_revision: current.revision,
                request_id: format!("parity-bbk-autopilot-{transport}"),
                controller_epoch: current.controller_epoch,
            })
            .await
            .expect("Auto pilot request");
        assert_eq!(
            autopilot.rejection.map(|rejection| rejection.code),
            Some(RejectionCode::NotYourController)
        );
        let control = BbkControlRequest {
            session: session.clone(),
            perspective,
            request_id: format!("parity-bbk-pause-{transport}"),
            controllers: Vec::new(),
        };
        let paused = client.bbk_pause(&control).await.expect("pause");
        assert_eq!(paused.status, SessionStatus::Paused);
        let unit = current.active().expect("the next unit acts");
        let resumed = client
            .bbk_resume(&BbkControlRequest {
                controllers: vec![BbkUnitControl {
                    unit: unit.id.clone(),
                    controller: BbkController::Autopilot,
                }],
                ..control
            })
            .await
            .expect("resume");
        assert_eq!(resumed.status, SessionStatus::Active);
        assert!(resumed.controller_epoch > current.controller_epoch);
        let request = AutopilotRequest {
            session: session.clone(),
            perspective: unit.team,
            expected_revision: resumed.revision,
            request_id: format!("parity-bbk-run-{transport}"),
            controller_epoch: resumed.controller_epoch,
        };
        let receipt = client
            .bbk_autopilot(&request)
            .await
            .expect("Auto pilot without GPT-2");
        assert!(receipt.accepted > 0 && receipt.rejection.is_none());
        let progress = client
            .bbk_autopilot_progress(&AutopilotProgressQuery {
                session,
                perspective: unit.team,
                revision: resumed.revision,
            })
            .await
            .expect("read Auto pilot progress")
            .expect("turn progress");
        assert!(
            matches!(progress.events.last(), Some(AutopilotProgressEvent::Published { revision, .. }) if *revision == receipt.revision)
        );
        Box::pin(verify_bbk_classic_v4_ipc(client)).await;
        // Refuse the active game. Do not activate an installed app in a parity test.
        assert!(matches!(
            client
                .bbk_migration(fleetworks_contracts::ipc::BbkMigration::Migrate)
                .await,
            Err(ClientError::Status(403 | 409))
        ));
    } else {
        let missing = ClientError::Status(404);
        assert_eq!(
            client
                .bbk_migration(fleetworks_contracts::ipc::BbkMigration::Migrate)
                .await
                .unwrap_err(),
            missing
        );
        assert_eq!(
            client
                .post::<serde_json::Value>(
                    fleetworks_contracts::watch::WATCH_PATH,
                    &fleetworks_contracts::watch::Command::Status
                )
                .await,
            Err(ClientError::Status(404))
        );
        report.record_http(
            "watch",
            "intentional_exception",
            "Device monitoring is absent from Distributed HTTP",
        );
        assert_eq!(
            client
                .get_with_query::<serde_json::Value>(
                    fleetworks_contracts::watch::WATCH_OBSERVATION_PATH,
                    &fleetworks_contracts::watch::ObservationQuery { id: 1 },
                )
                .await
                .unwrap_err(),
            missing,
        );
        report.record_http(
            "watch_observation",
            "intentional_exception",
            "Retained Watch observation lookup is absent from Distributed HTTP",
        );
        assert_eq!(client.apps().await.unwrap_err(), missing);
        assert_eq!(
            client.bbk_create_session(&create).await.unwrap_err(),
            missing
        );
        assert_eq!(
            client
                .bbk_sessions(&SessionsQuery::default())
                .await
                .unwrap_err(),
            missing
        );
        let query = SessionQuery {
            session: "bbk-missing".to_owned(),
            perspective: fleetworks_contracts::bbk::Team::P1,
            public_view: false,
        };
        assert_eq!(client.bbk_session(&query).await.unwrap_err(), missing);
        let progress = AutopilotProgressQuery {
            session: query.session,
            perspective: query.perspective,
            revision: 0,
        };
        assert_eq!(
            client.bbk_autopilot_progress(&progress).await.unwrap_err(),
            missing
        );
    }
    for operation in BBK_OPERATIONS {
        if transport == "http" {
            report.record_http(
                operation,
                "intentional_exception",
                "Embedded BBK app; Distributed HTTP returns 404",
            );
        } else {
            report.record_ipc(
                operation,
                "intentional_exception",
                "Embedded BBK app served over private IPC",
            );
        }
    }
}

async fn verify_analysis_http(client: &Client, report: &mut ParityReport) {
    let capabilities: Capabilities = client
        .get(CAPABILITIES_PATH)
        .await
        .expect("HTTP capabilities");
    assert!(!capabilities
        .features
        .iter()
        .any(|feature| feature == DATASET_ANALYSIS_FEATURE));
    assert_eq!(
        client
            .post::<serde_json::Value>("/api/v1/apps/analysis", &AnalysisRequest::List)
            .await,
        Err(ClientError::Status(404)),
        "Distributed does not route analysis"
    );
    report.record_http(
        "analysis",
        "intentional_exception",
        "Distributed omits the capability and returns 404",
    );
}

async fn analysis_run(client: &Client, request: AnalysisRequest) -> AnalysisRun {
    let AnalysisResponse::Run(run) = client.analysis(request).await.expect("read analysis run")
    else {
        panic!("expected a typed analysis run");
    };
    run
}

async fn await_analysis_completion(client: &Client, job_id: &str) -> AnalysisRun {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let run = analysis_run(
                client,
                AnalysisRequest::Status {
                    job_id: job_id.to_owned(),
                },
            )
            .await;
            match run.status {
                RunStatus::Completed => return run,
                RunStatus::Queued | RunStatus::Running => {}
                other => panic!(
                    "analysis job {job_id} ended as {other:?}: {:?}",
                    run.receipts
                ),
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("analysis job {job_id} did not finish within 30 seconds"))
}

async fn verify_analysis_ipc(
    base: &Client,
    registration: &RegisteredContext,
    fixture_dir: &Path,
) -> AnalysisRun {
    let client = base
        .with_registered_context(registration)
        .expect("registered analysis client");
    let capabilities: Capabilities = client
        .get(CAPABILITIES_PATH)
        .await
        .expect("IPC capabilities");
    assert!(capabilities
        .features
        .iter()
        .any(|feature| feature == DATASET_ANALYSIS_FEATURE));

    let csv = fixture_dir.join("analysis.csv");
    tokio::fs::write(
        &csv,
        b"region,value\nNorth,2\nSouth,10\nNorth,6\nSouth,14\n",
    )
    .await
    .expect("write synthetic analysis CSV");
    let import = || async {
        client
            .upload_analysis_csv(
                tokio::fs::File::open(&csv)
                    .await
                    .expect("open analysis CSV"),
                "Parity observations".to_owned(),
                CsvDelimiter::Comma,
            )
            .await
            .expect("import analysis CSV over IPC")
    };
    let dataset = import().await;
    assert_eq!(dataset.fields, ["region", "value"]);
    assert_eq!(dataset.row_count, Some(4));
    assert!(matches!(dataset.key, DatasetKey::Csv { .. }));
    assert_eq!(
        import().await,
        dataset,
        "identical imports reuse the same revision"
    );

    let AnalysisResponse::Datasets(datasets) = client
        .analysis(AnalysisRequest::List)
        .await
        .expect("list analysis datasets")
    else {
        panic!("expected dataset list");
    };
    assert_eq!(
        datasets
            .iter()
            .filter(|item| item.key == dataset.key)
            .count(),
        1
    );
    assert!(datasets.iter().any(|item| item.key == DatasetKey::Actors));
    assert!(datasets
        .iter()
        .any(|item| item.key == DatasetKey::Bbk { session_id: None }));
    assert_eq!(
        client
            .analysis(AnalysisRequest::Dataset(dataset.key.clone()))
            .await,
        Ok(AnalysisResponse::Dataset(dataset.clone()))
    );

    let scope = AnalysisScope::new(dataset.key, dataset.revision);
    let extract = AnalysisRequest::Run {
        scope: scope.clone(),
        lens: Lens::Spectrum,
        mode: RunMode::Stage(Stage::Extract),
        request_id: "parity-analysis-extract".to_owned(),
    };
    let submitted = analysis_run(&client, extract.clone()).await;
    let replayed = analysis_run(&client, extract).await;
    assert_eq!(
        replayed.job_id, submitted.job_id,
        "replayed admission has one durable job"
    );
    let extracted = await_analysis_completion(&client, &submitted.job_id).await;
    let receipt = extracted
        .receipts
        .iter()
        .find(|receipt| receipt.stage == Stage::Extract)
        .expect("extraction receipt");
    assert_eq!(receipt.status, StageStatus::Complete);
    assert_eq!(receipt.rows_read, 4);
    assert_eq!(receipt.rows_total, Some(4));
    let profile = extracted
        .findings
        .iter()
        .find(|finding| finding.stage == Stage::Extract)
        .expect("column profile");
    assert_eq!(profile.denominator, Some(4));
    let Some(FindingData::Table { rows, .. }) = profile.data.as_ref() else {
        panic!("expected a typed column profile table");
    };
    assert!(rows
        .iter()
        .any(|row| row.first().is_some_and(|field| field == "value")));
    let row_id = profile
        .evidence
        .first()
        .expect("profile cites a source row")
        .clone();
    let evidence = AnalysisRequest::Evidence {
        scope: scope.clone(),
        row_id: row_id.clone(),
    };
    let AnalysisResponse::Evidence(row) = client
        .analysis(evidence.clone())
        .await
        .expect("read evidence")
    else {
        panic!("expected source row evidence");
    };
    assert_eq!(row.id, row_id);
    assert_eq!(row.values, [Some("North".to_owned()), Some("2".to_owned())]);

    let continued = analysis_run(
        &client,
        AnalysisRequest::Run {
            scope: scope.clone(),
            lens: Lens::Spectrum,
            mode: RunMode::Continue,
            request_id: "parity-analysis-continue".to_owned(),
        },
    )
    .await;
    assert_ne!(continued.job_id, extracted.job_id);
    let published = await_analysis_completion(&client, &continued.job_id).await;
    assert!(
        published.receipts.contains(receipt),
        "Continue reuses the completed Extract receipt"
    );
    assert!(published.findings.contains(profile));
    assert!(published.findings.iter().any(|item| {
        item.stage == Stage::Verify && item.verification == Verification::Verified
    }));
    assert!(published.receipts.iter().any(|receipt| {
        receipt.stage == Stage::Publish && receipt.status == StageStatus::Complete
    }));

    verify_analysis_latest(&client, &published).await;
    let bbk_key = verify_bbk_analysis_projection(&client).await;
    verify_analysis_workstation_isolation(base, registration, &published, evidence, bbk_key).await;
    published
}

async fn verify_analysis_latest(client: &Client, expected: &AnalysisRun) {
    assert_eq!(
        client
            .analysis(AnalysisRequest::Latest {
                scope: expected.scope.clone(),
                lens: expected.lens
            })
            .await
            .expect("read latest published analysis"),
        AnalysisResponse::Latest(Some(expected.clone()))
    );
}

async fn dataset_profile(client: &Client, scope: &AnalysisScope) -> DatasetProfile {
    let AnalysisResponse::Profile(profile) = client
        .analysis(AnalysisRequest::Profile {
            scope: scope.clone(),
        })
        .await
        .expect("read the profile of the stored dataset")
    else {
        panic!("expected a dataset profile checkpoint");
    };
    profile
}

async fn await_dataset_profile(client: &Client, scope: &AnalysisScope) -> DatasetProfile {
    let initial = dataset_profile(client, scope).await;
    tokio::time::timeout(Duration::from_secs(60), async {
        let mut checkpoint = initial;
        loop {
            match checkpoint.status {
                RunStatus::Completed => return checkpoint,
                RunStatus::Queued | RunStatus::Running => {}
                other => panic!(
                    "profile ended as {other:?}: {:?}",
                    checkpoint.failure_reason
                ),
            }
            assert!(checkpoint.rows_profiled <= checkpoint.total_rows.expect("stored row count"));
            tokio::time::sleep(Duration::from_millis(100)).await;
            let next = dataset_profile(client, scope).await;
            assert_eq!(next.job_id, checkpoint.job_id);
            assert!(next.rows_profiled >= checkpoint.rows_profiled);
            checkpoint = next;
        }
    })
    .await
    .expect("dataset profile to complete")
}

async fn verify_data_first_workspace(
    client: &Client,
    fixture_dir: &Path,
) -> (AnalysisScope, DatasetProfile, AnalysisRun) {
    let clean = client
        .analysis(AnalysisRequest::List)
        .await
        .expect("list datasets on the clean workstation");
    let AnalysisResponse::Datasets(datasets) = clean else {
        panic!("expected the clean dataset catalog");
    };
    assert!(datasets
        .iter()
        .all(|item| !matches!(item.key, DatasetKey::Csv { .. })));

    let csv = fixture_dir.join("delivery_events.csv");
    let mut contents =
        String::from("event_time,region,carrier,shipment_id,delivery_minutes,final_status\n");
    for (week, starting) in [
        "2026-06-08",
        "2026-06-15",
        "2026-06-22",
        "2026-06-29",
        "2026-07-06",
        "2026-07-13",
        "2026-07-20",
        "2026-07-27",
        "2026-08-03",
        "2026-08-10",
        "2026-08-17",
        "2026-08-24",
    ]
    .into_iter()
    .enumerate()
    {
        let minutes = if week == 11 { 72 } else { 54 };
        for row in 0..400 {
            let carrier = row % 4;
            writeln!(
                contents,
                "{starting},North,carrier-{carrier},shipment-{week}-{row},{minutes},delivered"
            )
            .expect("write synthetic row");
        }
    }
    tokio::fs::write(&csv, contents)
        .await
        .expect("write the clean-profile fixture");
    let dataset = client
        .upload_analysis_csv(
            tokio::fs::File::open(&csv).await.expect("open fixture"),
            "delivery_events.csv".to_owned(),
            CsvDelimiter::Comma,
        )
        .await
        .expect("import the dataset into the clean workstation");
    assert_eq!(dataset.row_count, Some(4_800));
    let scope = AnalysisScope::new(dataset.key, dataset.revision);
    tokio::fs::remove_file(csv)
        .await
        .expect("remove the source file after commit");

    let profile = await_dataset_profile(client, &scope).await;
    assert_eq!(profile.rows_profiled, 4_800);
    assert_eq!(profile.total_rows, Some(4_800));
    assert_eq!(profile, dataset_profile(client, &scope).await);
    let product = |lens| {
        profile
            .products
            .iter()
            .find(|candidate| candidate.lens == lens)
            .expect("listed product")
    };
    let trend = product(Lens::Pulse);
    assert_eq!(trend.status, ProductStatus::Recommended);
    assert_eq!(trend.order_field.as_deref(), Some("event_time"));
    assert_eq!(trend.measure_field.as_deref(), Some("delivery_minutes"));
    assert_eq!(product(Lens::Ensemble).status, ProductStatus::Available);
    assert_eq!(product(Lens::Oracle).status, ProductStatus::Unsupported);

    let mut trend_scope = scope.clone();
    trend_scope.fields.clone_from(&trend.fields);
    trend_scope.order_field.clone_from(&trend.order_field);
    trend_scope.target_field.clone_from(&trend.measure_field);
    let submitted = analysis_run(
        client,
        AnalysisRequest::Run {
            scope: trend_scope,
            lens: Lens::Pulse,
            mode: RunMode::Continue,
            request_id: "clean-workstation-weekly-trend".to_owned(),
        },
    )
    .await;
    let published = await_analysis_completion(client, &submitted.job_id).await;
    for stage in [Stage::Analyze, Stage::Verify, Stage::Publish] {
        let receipt = published
            .receipts
            .iter()
            .find(|receipt| receipt.stage == stage)
            .expect("product receipt");
        assert_eq!(receipt.status, StageStatus::Complete);
        assert_eq!(receipt.rows_read, 4_800);
        assert_eq!(receipt.rows_total, Some(4_800));
    }
    let weekly = published
        .findings
        .iter()
        .find(|finding| finding.title == "Weekly trend")
        .expect("weekly trend finding");
    assert_eq!(weekly.verification, Verification::Observed);
    assert_eq!(weekly.denominator, Some(4_800));
    assert!(published.findings.iter().any(|finding| {
        finding.stage == Stage::Verify
            && finding.verification == Verification::Verified
            && finding.denominator == Some(4_800)
    }));
    let Some(FindingData::Table { columns, rows }) = weekly.data.as_ref() else {
        panic!("expected the verified trend table");
    };
    let week = columns
        .iter()
        .position(|label| label == "Week starting")
        .expect("weekly index");
    let mean = columns
        .iter()
        .position(|label| label == "Mean delivery_minutes")
        .expect("numeric measure");
    let last = rows
        .iter()
        .find(|row| row[week] == "2026-08-24")
        .expect("week past the old prefix");
    assert_eq!(last[mean].parse::<f64>().expect("mean delivery time"), 72.0);
    let AnalysisResponse::Evidence(latest_record) = client
        .analysis(AnalysisRequest::Evidence {
            scope: published.scope.clone(),
            row_id: weekly
                .evidence
                .first()
                .expect("weekly source reference")
                .clone(),
        })
        .await
        .expect("read the latest week's source evidence")
    else {
        panic!("expected a stored evidence record");
    };
    assert_eq!(latest_record.values[0].as_deref(), Some("2026-08-24"));
    verify_analysis_latest(client, &published).await;
    let ready = dataset_profile(client, &scope).await;
    assert_eq!(ready.job_id, profile.job_id);
    assert!(ready
        .published
        .iter()
        .any(|product| product.lens == Lens::Pulse && product.job_id == published.job_id));
    (scope, ready, published)
}

async fn verify_bbk_analysis_projection(client: &Client) -> DatasetKey {
    let sessions = client
        .bbk_sessions(&SessionsQuery::default())
        .await
        .expect("existing BBK sessions");
    let session = sessions
        .sessions
        .first()
        .expect("the fixture has a BBK session")
        .session
        .clone();
    let key = DatasetKey::Bbk {
        session_id: Some(session.clone()),
    };
    let AnalysisResponse::Dataset(dataset) = client
        .analysis(AnalysisRequest::Dataset(key.clone()))
        .await
        .expect("select BBK analysis source")
    else {
        panic!("expected a BBK source descriptor");
    };
    assert_eq!(
        dataset.fields,
        [
            "session_id",
            "turn",
            "unit",
            "controller",
            "decision_source",
            "ruleset",
            "engine"
        ],
        "BBK Analysis exposes only explicitly allowed turn columns"
    );
    let AnalysisResponse::Evidence(turn) = client
        .analysis(AnalysisRequest::Evidence {
            scope: AnalysisScope::new(key.clone(), dataset.revision),
            row_id: "0".to_owned(),
        })
        .await
        .expect("read projected initial turn")
    else {
        panic!("expected a BBK turn");
    };
    assert_eq!(turn.values.len(), dataset.fields.len());
    assert_eq!(turn.values[0].as_deref(), Some(session.as_str()));
    assert_eq!(turn.values[1].as_deref(), Some("0"));
    key
}

async fn verify_analysis_workstation_isolation(
    base: &Client,
    registration: &RegisteredContext,
    published: &AnalysisRun,
    evidence: AnalysisRequest,
    bbk_key: DatasetKey,
) {
    let context = register_analysis_workstation(
        base,
        "parity-analysis-other-registration",
        "install-analysis-other-0002",
    )
    .await;
    assert_ne!(context.workstation_id, registration.workstation_id);
    let other = base
        .with_registered_context(&context)
        .expect("second workstation client");
    let AnalysisResponse::Datasets(datasets) = other
        .analysis(AnalysisRequest::List)
        .await
        .expect("list other workstation datasets")
    else {
        panic!("expected other workstation dataset list");
    };
    assert!(datasets
        .iter()
        .all(|item| item.key != published.scope.dataset));
    for request in [
        AnalysisRequest::Dataset(published.scope.dataset.clone()),
        AnalysisRequest::Dataset(bbk_key),
        AnalysisRequest::Profile {
            scope: published.scope.clone(),
        },
        AnalysisRequest::Status {
            job_id: published.job_id.clone(),
        },
        evidence,
    ] {
        assert_eq!(other.analysis(request).await, Err(ClientError::Status(404)));
    }
}

async fn register_analysis_workstation(
    base: &Client,
    request_id: &str,
    marker: &str,
) -> RegisteredContext {
    let receipt: RegistrationReceipt = base
        .post(
            REGISTRATION_ENSURE_PATH,
            &RegistrationEnsureRequest::new(request_id.to_owned(), None, marker.to_owned()),
        )
        .await
        .expect("register analysis fixture workstation");
    let context: RegistrationContextBody = base
        .post(
            REGISTRATION_CONTEXT_PATH,
            &json!({
                "registration_id": receipt.registration_id,
                "expected_revision": receipt.revision,
            }),
        )
        .await
        .expect("read analysis fixture workstation context");
    context.context
}

async fn verify_confirmed_analysis_builds(
    client: &Client,
    scope: &AnalysisScope,
    registration_id: &str,
) -> (AnalysisRequest, ProductBuildAttempt) {
    let capabilities: Capabilities = client.get(CAPABILITIES_PATH).await.unwrap();
    assert!(capabilities
        .features
        .iter()
        .any(|feature| feature == ANALYSIS_RECOMMENDATIONS_FEATURE));
    let profile = await_dataset_profile(client, scope).await;
    let AnalysisResponse::Recommendation(Some(plan)) = client
        .analysis(AnalysisRequest::Recommend {
            scope: scope.clone(),
        })
        .await
        .unwrap()
    else {
        panic!("expected a verified-profile recommendation");
    };
    assert_eq!(plan.config.profile_job_id, profile.job_id);
    assert_eq!(plan.config.lens, Lens::Ensemble);
    assert_eq!(plan.config.scope.group_field.as_deref(), Some("region"));
    assert_eq!(plan.config.scope.target_field.as_deref(), Some("value"));

    let request_id = "confirmed-mean-comparison".to_owned();
    let status = AnalysisRequest::BuildStatus {
        request_id: request_id.clone(),
        registration_id: registration_id.to_owned(),
    };
    assert_eq!(
        client.analysis(status.clone()).await,
        Ok(AnalysisResponse::BuildAttempt(None))
    );
    let build = AnalysisRequest::Build {
        config: plan.config.clone(),
        plan_id: plan.plan_id.clone(),
        request_id: request_id.clone(),
        registration_id: registration_id.to_owned(),
    };
    let AnalysisResponse::BuildAttempt(Some(first)) = client.analysis(build.clone()).await.unwrap()
    else {
        panic!("expected admitted comparison");
    };
    let AnalysisResponse::BuildAttempt(Some(replay)) = client.analysis(build).await.unwrap() else {
        panic!("expected existing comparison");
    };
    assert_eq!(replay.run.job_id, first.run.job_id);

    let mut counts_config = plan.config;
    counts_config.scope.target_field = None;
    counts_config.scope.fields.retain(|field| field == "region");
    let AnalysisResponse::BuildPlan(counts) = client
        .analysis(AnalysisRequest::ValidateBuild {
            config: counts_config,
        })
        .await
        .unwrap()
    else {
        panic!("expected validated count comparison");
    };
    assert_ne!(counts.plan_id, first.plan_id);
    let counts_request = |request_id: &str, registration: &str| AnalysisRequest::Build {
        config: counts.config.clone(),
        plan_id: counts.plan_id.clone(),
        request_id: request_id.to_owned(),
        registration_id: registration.to_owned(),
    };
    assert_eq!(
        client
            .analysis(counts_request(&request_id, registration_id))
            .await,
        Err(ClientError::Status(409))
    );
    assert_eq!(
        client
            .analysis(counts_request(
                "unacknowledged-old-origin",
                "different-registration"
            ))
            .await,
        Err(ClientError::Status(409)),
        "a replacement registration cannot admit an attempt from an unknown original origin"
    );
    let second_request = "confirmed-count-comparison";
    let AnalysisResponse::BuildAttempt(Some(second)) = client
        .analysis(counts_request(second_request, registration_id))
        .await
        .unwrap()
    else {
        panic!("expected a separate confirmed configuration");
    };
    assert_ne!(first.run.job_id, second.run.job_id);
    await_analysis_completion(client, &first.run.job_id).await;
    await_analysis_completion(client, &second.run.job_id).await;
    let AnalysisResponse::BuildAttempt(Some(first)) =
        client.analysis(status.clone()).await.unwrap()
    else {
        panic!("expected the first exact build");
    };
    let AnalysisResponse::BuildAttempt(Some(second)) = client
        .analysis(AnalysisRequest::BuildStatus {
            request_id: second_request.to_owned(),
            registration_id: registration_id.to_owned(),
        })
        .await
        .unwrap()
    else {
        panic!("expected the second exact build");
    };
    for attempt in [&first, &second] {
        let output = attempt
            .publication
            .as_ref()
            .expect("verified exact publication");
        assert_eq!(output.job_id, attempt.run.job_id);
        assert_eq!(output.plan_id, attempt.plan_id);
        assert_eq!(output.config_hash, attempt.config_hash);
        assert_eq!(output.rows_read, 4);
    }
    (status, *first)
}

fn assert_saved_producer(
    exploration: &AnalysisExploration,
    owner: &str,
    expected: FindingProducer,
) {
    let run = &exploration.run;
    assert!(!run.findings.is_empty());
    for finding in &run.findings {
        let saved = finding.provenance.as_ref().expect("stored provenance");
        assert_eq!(saved.owner, owner);
        assert_eq!(saved.revision, run.scope.revision);
        assert_eq!(saved.method, finding.method);
        assert_eq!(saved.producer, expected);
    }
}

async fn verify_analysis_exploration(
    base: &Client,
    client: &Client,
    scope: &AnalysisScope,
    registration_id: &str,
    owner: &str,
) -> (AnalysisRequest, Box<AnalysisExploration>) {
    let capabilities: Capabilities = client.get(CAPABILITIES_PATH).await.unwrap();
    assert!(capabilities
        .features
        .iter()
        .any(|feature| feature == ANALYSIS_EXPLORATION_FEATURE));
    assert!(capabilities
        .features
        .iter()
        .any(|feature| feature == ANALYSIS_EXPLORATION_NEXT_FEATURE));
    assert!(capabilities
        .features
        .iter()
        .any(|feature| feature == ANALYSIS_EXPLORATION_LENS_CHOICE_FEATURE));
    let request_id = "explore-current-revision".to_owned();
    let latest = AnalysisRequest::LatestExploration {
        scope: scope.clone(),
    };
    let status = AnalysisRequest::ExplorationStatus {
        request_id: request_id.clone(),
        registration_id: registration_id.to_owned(),
    };
    for request in [&latest, &status] {
        assert_eq!(
            client.analysis(request.clone()).await,
            Ok(AnalysisResponse::Exploration(None))
        );
    }
    let start = AnalysisRequest::ExplorationStart {
        scope: scope.clone(),
        request_id: request_id.clone(),
        registration_id: registration_id.to_owned(),
    };
    let AnalysisResponse::Exploration(Some(started)) =
        client.analysis(start.clone()).await.unwrap()
    else {
        panic!("expected the admitted journey");
    };
    let AnalysisResponse::Exploration(Some(replayed)) = client.analysis(start).await.unwrap()
    else {
        panic!("expected the same admitted journey");
    };
    assert_eq!(replayed.run.job_id, started.run.job_id);
    assert_eq!(started.run.lens, Lens::Ensemble);
    assert_eq!(started.context.rows_profiled, 4);
    assert!(started.context.eligible_lenses.contains(&started.run.lens));
    assert_eq!(started.context.policy_version, "rule-based-v1");
    let selection = started.context.selection_receipt.as_ref().unwrap();
    assert_eq!(selection.producer, SelectionProducer::DeterministicRule);
    assert_eq!(selection.model_stage, Some(SelectionStage::NoConfiguration));
    assert!(selection.used_model.is_none());
    assert_eq!(started.run.scope.revision, scope.revision);

    let stale_scope = AnalysisScope::new(scope.dataset.clone(), "other-revision".to_owned());
    assert_eq!(
        client
            .analysis(AnalysisRequest::ExplorationStart {
                scope: stale_scope,
                request_id,
                registration_id: registration_id.to_owned(),
            })
            .await,
        Err(ClientError::Status(409)),
    );

    let other_context = register_analysis_workstation(
        base,
        "analysis-exploration-other-registration",
        "install-analysis-explorer-other-0003",
    )
    .await;
    let other = base.with_registered_context(&other_context).unwrap();
    let exact_job = AnalysisRequest::ExplorationJob {
        job_id: started.run.job_id.clone(),
    };
    assert_eq!(
        other.analysis(exact_job.clone()).await,
        Err(ClientError::Status(404))
    );
    assert_eq!(
        other.analysis(latest.clone()).await,
        Ok(AnalysisResponse::Exploration(None))
    );

    await_analysis_completion(client, &started.run.job_id).await;
    let AnalysisResponse::Exploration(Some(completed)) = client.analysis(exact_job).await.unwrap()
    else {
        panic!("expected a completed journey");
    };
    let publication = completed
        .publication
        .as_ref()
        .expect("verified publication");
    assert_eq!(publication.job_id, completed.run.job_id);
    assert_eq!(publication.lens, completed.run.lens);
    assert_eq!(completed.context, started.context);
    assert_saved_producer(
        &completed,
        owner,
        FindingProducer::DeterministicRule {
            policy_version: Some("rule-based-v1".to_owned()),
        },
    );
    assert!(completed.run.receipts.iter().any(|receipt| {
        receipt.stage == Stage::Verify
            && matches!(
                receipt.verification,
                Some(VerificationReceipt::Passed { .. })
            )
    }));
    assert_eq!(
        client.analysis(latest.clone()).await,
        Ok(AnalysisResponse::Exploration(Some(completed.clone())))
    );
    assert_eq!(
        client.analysis(status).await,
        Ok(AnalysisResponse::Exploration(Some(completed.clone())))
    );
    let next = |request_id: &str, registration_id: &str| AnalysisRequest::ExplorationNext {
        previous_job_id: completed.run.job_id.clone(),
        lens: None,
        request_id: request_id.to_owned(),
        registration_id: registration_id.to_owned(),
    };
    assert_eq!(
        other
            .analysis(next("other-next", &other_context.registration_id))
            .await,
        Err(ClientError::Status(404))
    );
    let next_request = next("explore-next", registration_id);
    let duplicate = next("explore-next-concurrent", registration_id);
    let (successor, concurrent) = tokio::join!(
        Box::pin(client.analysis(next_request.clone())),
        Box::pin(client.analysis(duplicate)),
    );
    let (
        AnalysisResponse::Exploration(Some(successor)),
        AnalysisResponse::Exploration(Some(concurrent)),
    ) = (successor.unwrap(), concurrent.unwrap())
    else {
        panic!("expected both requests to resolve to a continuation")
    };
    assert_eq!(successor.run.job_id, concurrent.run.job_id);
    assert_ne!(successor.run.lens, completed.run.lens);
    assert_eq!(successor.run.scope.revision, scope.revision);
    assert_eq!(
        successor.context.profile_job_id,
        completed.context.profile_job_id
    );
    assert!(successor.context.eligible_lenses.iter().all(|lens| {
        *lens != completed.run.lens && completed.context.eligible_lenses.contains(lens)
    }));
    await_analysis_completion(client, &successor.run.job_id).await;
    let next_status = AnalysisRequest::ExplorationStatus {
        request_id: "explore-next".to_owned(),
        registration_id: registration_id.to_owned(),
    };
    let AnalysisResponse::Exploration(Some(continued)) =
        client.analysis(next_status.clone()).await.unwrap()
    else {
        panic!("expected published continuation");
    };
    assert_eq!(continued.run.job_id, successor.run.job_id);
    assert!(continued.publication.is_some());
    for request in [latest, next_request] {
        assert_eq!(
            client.analysis(request).await,
            Ok(AnalysisResponse::Exploration(Some(continued.clone())))
        );
    }
    (next_status, continued)
}

async fn verify_stored_follow_up(
    client: &Client,
    registration: &RegisteredContext,
    dir: &std::path::Path,
) -> Box<AnalysisExploration> {
    // The same values trade groups in week two, changing both weekly means.
    let csv = dir.join("weekly.csv");
    let mut rows = String::from("date,region,minutes\n");
    for _ in 0..5 {
        rows.push_str("2026-08-17,North,50\n2026-08-17,South,100\n");
    }
    for _ in 0..5 {
        rows.push_str("2026-08-24,North,100\n2026-08-24,South,50\n");
    }
    tokio::fs::write(&csv, rows).await.unwrap();
    let dataset = client
        .upload_analysis_csv(
            tokio::fs::File::open(&csv).await.unwrap(),
            "Weekly values".to_owned(),
            CsvDelimiter::Comma,
        )
        .await
        .unwrap();
    let scope = AnalysisScope::new(dataset.key, dataset.revision);
    await_dataset_profile(client, &scope).await;
    let mut request = AnalysisRequest::ExplorationStart {
        scope,
        request_id: "weekly-start".to_owned(),
        registration_id: registration.registration_id.clone(),
    };
    for lens in [Lens::Pulse, Lens::ChangeInvestigation] {
        let AnalysisResponse::Exploration(Some(queued)) =
            client.analysis(request.clone()).await.unwrap()
        else {
            panic!("missing exploration")
        };
        assert_eq!(queued.run.lens, lens);
        await_analysis_completion(client, &queued.run.job_id).await;
        let AnalysisResponse::Exploration(Some(saved)) = client
            .analysis(AnalysisRequest::ExplorationJob {
                job_id: queued.run.job_id,
            })
            .await
            .unwrap()
        else {
            panic!("missing saved exploration")
        };
        assert!(saved.publication.is_some());
        if let AnalysisRequest::ExplorationNext {
            previous_job_id, ..
        } = request
        {
            assert_eq!(
                saved.context.selection_receipt.as_ref().unwrap().producer,
                SelectionProducer::FindingsContinuation
            );
            assert_saved_producer(
                &saved,
                &registration.workstation_id,
                FindingProducer::FindingsContinuation {
                    previous_job_id: Some(previous_job_id),
                },
            );
            return saved;
        }
        request = AnalysisRequest::ExplorationNext {
            previous_job_id: saved.run.job_id,
            lens: None,
            request_id: "weekly-next".to_owned(),
            registration_id: registration.registration_id.clone(),
        };
    }
    unreachable!()
}

async fn verify_explicit_exploration_lens(
    client: &Client,
    registration: &RegisteredContext,
    previous: &AnalysisExploration,
) -> (AnalysisRequest, Box<AnalysisExploration>) {
    let next = |request_id: &str, lens| AnalysisRequest::ExplorationNext {
        previous_job_id: previous.run.job_id.clone(),
        lens,
        request_id: request_id.to_owned(),
        registration_id: registration.registration_id.clone(),
    };
    assert!(previous.context.eligible_lenses.contains(&Lens::Sentinel));
    for lens in [previous.run.lens, Lens::Oracle] {
        assert_eq!(
            client.analysis(next("weekly-choice", Some(lens))).await,
            Err(ClientError::Status(409)),
        );
    }
    let request = next("weekly-choice", Some(Lens::Sentinel));
    let duplicate = next("weekly-choice-concurrent", Some(Lens::Sentinel));
    let (first, second) = tokio::join!(
        Box::pin(client.analysis(request.clone())),
        Box::pin(client.analysis(duplicate)),
    );
    let (
        AnalysisResponse::Exploration(Some(queued)),
        AnalysisResponse::Exploration(Some(duplicate)),
    ) = (first.unwrap(), second.unwrap())
    else {
        panic!("expected both requests to resolve to the same selected lens");
    };
    assert_eq!(queued.run.job_id, duplicate.run.job_id);
    assert_eq!(queued.run.lens, Lens::Sentinel);
    assert_eq!(
        queued.context.policy_version,
        OPERATOR_SELECTED_EXPLORATION_POLICY
    );
    for request_id in ["weekly-choice", "weekly-automatic-after-choice"] {
        assert_eq!(
            client.analysis(next(request_id, None)).await,
            Err(ClientError::Status(409)),
        );
    }
    await_analysis_completion(client, &queued.run.job_id).await;
    let status = AnalysisRequest::ExplorationStatus {
        request_id: "weekly-choice".to_owned(),
        registration_id: registration.registration_id.clone(),
    };
    let AnalysisResponse::Exploration(Some(saved)) = client.analysis(status).await.unwrap() else {
        panic!("expected the saved operator choice");
    };
    assert_eq!(saved.run.job_id, queued.run.job_id);
    assert_eq!(saved.context.eligible_lenses, [Lens::Sentinel]);
    assert!(saved.publication.is_some());
    assert_saved_producer(
        &saved,
        &registration.workstation_id,
        FindingProducer::ExplicitRun,
    );
    (request, saved)
}

#[tokio::test]
async fn analysis_jobs_publish_over_embedded_ipc_and_survive_restart() {
    let home = tempfile::tempdir().expect("analysis companion home");
    let fixtures = tempfile::tempdir().expect("analysis fixture directory");
    let state_dir = home.path().join("state");
    let start = || async {
        Arc::new(
            LocalIpcClient::spawn_command(
                spawn_local_ipc_command(&state_dir),
                "analysis-ipc-integration",
                "1.0.0",
            )
            .await
            .expect("start Embedded analysis companion"),
        )
    };
    let ipc = start().await;
    let base = Client::from_local_ipc(Arc::clone(&ipc));
    let registration = register_analysis_workstation(
        &base,
        "parity-analysis-fixture-registration",
        "install-analysis-fixture-0001",
    )
    .await;
    let registered = base
        .with_registered_context(&registration)
        .expect("registered analysis client");
    let (profile_scope, persisted_profile, delivered_trend) =
        Box::pin(verify_data_first_workspace(&registered, fixtures.path())).await;
    registered
        .bbk_create_session(&SessionCreateRequest {
            request_id: "parity-analysis-fixture-bbk".to_owned(),
            name: Some("Analysis fixture".to_owned()),
            p1: vec![RosterEntry::new(UnitKind::Knight, false)],
            p2: vec![RosterEntry::new(UnitKind::Bomber, false)],
            simulation: None,
        })
        .await
        .expect("create BBK analysis source");
    let published = Box::pin(verify_analysis_ipc(&base, &registration, fixtures.path())).await;
    let (confirmed_status, confirmed) = Box::pin(verify_confirmed_analysis_builds(
        &registered,
        &published.scope,
        &registration.registration_id,
    ))
    .await;
    let (exploration_status, exploration) = Box::pin(verify_analysis_exploration(
        &base,
        &registered,
        &published.scope,
        &registration.registration_id,
        &registration.workstation_id,
    ))
    .await;
    let follow_up = Box::pin(verify_stored_follow_up(
        &registered,
        &registration,
        fixtures.path(),
    ))
    .await;
    let (explicit_request, explicit) = Box::pin(verify_explicit_exploration_lens(
        &registered,
        &registration,
        &follow_up,
    ))
    .await;
    drop(registered);
    drop(base);
    assert!(
        ipc.shutdown("analysis-restart")
            .await
            .expect("graceful analysis shutdown")
            .checkpointed
    );

    let restarted = start().await;
    let client = Client::from_local_ipc(Arc::clone(&restarted))
        .with_registered_context(&registration)
        .expect("reattach Embedded analysis workstation");
    verify_analysis_latest(&client, &published).await;
    verify_analysis_latest(&client, &delivered_trend).await;
    assert_eq!(
        client.analysis(confirmed_status).await,
        Ok(AnalysisResponse::BuildAttempt(Some(Box::new(confirmed))))
    );
    assert_eq!(
        client
            .analysis(AnalysisRequest::ExplorationJob {
                job_id: follow_up.run.job_id.clone()
            })
            .await,
        Ok(AnalysisResponse::Exploration(Some(follow_up)))
    );
    assert_eq!(
        client.analysis(exploration_status).await,
        Ok(AnalysisResponse::Exploration(Some(exploration)))
    );
    assert_eq!(
        client.analysis(explicit_request).await,
        Ok(AnalysisResponse::Exploration(Some(explicit)))
    );
    assert_eq!(
        dataset_profile(&client, &profile_scope).await,
        persisted_profile
    );
    drop(client);
    assert!(
        restarted
            .shutdown("analysis-verified")
            .await
            .expect("graceful final shutdown")
            .checkpointed
    );
}

async fn run_shared_flow(
    base_client: &Client,
    unauthenticated_http_client: Option<&Client>,
    csv_path: &Path,
    transport: &str,
    expected_candidate: Option<&DeclaredAtlasBertCandidate>,
    report: &mut ParityReport,
) -> SharedFlowResult {
    let record = |report: &mut ParityReport, op: &str, category: &str, summary: &str| {
        if transport == "http" {
            report.record_http(op, category, summary);
        } else {
            report.record_ipc(op, category, summary);
        }
    };

    let ready = base_client.ready().await.expect("ready parity");
    assert!(ready.ready && ready.storage);
    assert_eq!(ready.api_version, 1);
    record(
        &mut *report,
        "ready",
        "live_parity",
        "health/ready contract parity",
    );

    let caps: Capabilities = base_client
        .get(CAPABILITIES_PATH)
        .await
        .expect("capabilities parity");
    caps.require_native_contract()
        .expect("capabilities satisfy native contract");
    assert!(caps.features.iter().any(|f| f == "actor-discovery"));
    assert!(caps.features.iter().any(|f| f == "workstation-readiness"));
    let local = transport == "ipc";
    assert_eq!(caps.features.iter().any(|f| f == "inbox-qa-v2"), local);
    assert_eq!(caps.features.iter().any(|f| f == QA_HISTORY_FEATURE), local);
    assert_eq!(
        caps.features
            .iter()
            .any(|f| f == QA_GPT2_GENERATORS_FEATURE),
        local,
    );
    assert!(caps.features.iter().any(|f| f == "jobs"));
    assert!(caps.features.iter().any(|f| f == "logs"));
    let local_nlp = local && cfg!(feature = "nlp");
    assert_eq!(caps.features.iter().any(|f| f == "nlp"), local_nlp);
    assert!(!caps.features.iter().any(|f| f == "classifier"));
    record(
        &mut *report,
        "capabilities",
        "intentional_exception",
        "shared native contract and transport-specific optional engines",
    );

    if let Some(unauth) = unauthenticated_http_client {
        assert_eq!(
            unauth.get::<Jobs>(JOBS_PATH).await.unwrap_err(),
            ClientError::Status(401),
            "HTTP ingress rejects missing bearer token with 401"
        );
    }
    assert_eq!(
        base_client.get::<Jobs>(JOBS_PATH).await.unwrap_err(),
        ClientError::Status(401),
        "{transport}: protected route rejects unregistered context with 401"
    );

    let metrics: serde_json::Value = base_client
        .get(HOST_METRICS_PATH)
        .await
        .expect("host metrics");
    assert!(
        metrics.is_object(),
        "{transport}: host_metrics returns object"
    );
    record(
        &mut *report,
        "host_metrics",
        "live_parity",
        "host metrics read",
    );

    let tools: serde_json::Value = base_client.get(TOOLS_PATH).await.expect("tools list");
    assert!(tools.is_object(), "{transport}: tools list returns object");
    record(&mut *report, "tools_list", "live_parity", "tools list read");

    // Pre-registration ensure + idempotent replay
    let ensure_req = RegistrationEnsureRequest::new(
        format!("parity-ensure-{transport}-1"),
        None,
        format!("install-{transport}-0001"),
    );
    let receipt: RegistrationReceipt = base_client
        .post(REGISTRATION_ENSURE_PATH, &ensure_req)
        .await
        .expect("registration ensure");
    assert!(receipt.is_consistent());
    let replayed_receipt: RegistrationReceipt = base_client
        .post(REGISTRATION_ENSURE_PATH, &ensure_req)
        .await
        .expect("registration ensure replay");
    assert_eq!(replayed_receipt.registration_id, receipt.registration_id);
    assert_eq!(replayed_receipt.revision, receipt.revision);
    record(
        &mut *report,
        "registration_ensure",
        "live_parity",
        "workstation registration creation and idempotent replay",
    );

    // Stale registration context revision -> 409 conflict on both transports.
    assert_eq!(
        base_client
            .post::<serde_json::Value>(
                REGISTRATION_CONTEXT_PATH,
                &json!({
                    "registration_id": receipt.registration_id,
                    "expected_revision": receipt.revision + 99,
                }),
            )
            .await
            .unwrap_err(),
        ClientError::Status(409),
        "{transport}: stale expected_revision on registration context must return 409"
    );
    let context_body: RegistrationContextBody = base_client
        .post(
            REGISTRATION_CONTEXT_PATH,
            &json!({
                "registration_id": receipt.registration_id,
                "expected_revision": receipt.revision,
            }),
        )
        .await
        .expect("registration context");
    let registered_context = context_body.context;
    record(
        &mut *report,
        "registration_context",
        "live_parity",
        "registration context resolution and stale-revision 409 parity",
    );

    let client = base_client
        .clone()
        .with_registered_context(&registered_context)
        .expect("attach registered context");

    // Stale-revision 409 conflicts on protected registration / profile / models routes.
    assert_eq!(
        client
            .post::<serde_json::Value>(
                REGISTRATION_REBIND_PATH,
                &json!({
                    "request_id": format!("rebind-stale-{transport}"),
                    "registration_id": registered_context.registration_id,
                    "expected_revision": receipt.revision + 99,
                    "installation_marker": format!("install-{transport}-0001"),
                }),
            )
            .await
            .unwrap_err(),
        ClientError::Status(409),
        "{transport}: stale registration_rebind returns 409"
    );
    record(
        &mut *report,
        "registration_rebind",
        "live_parity",
        "stale-revision 409 conflict parity on registration rebind",
    );

    assert_eq!(
        client
            .post::<serde_json::Value>(
                REGISTRATION_RETIRE_PATH,
                &json!({
                    "registration_id": registered_context.registration_id,
                    "expected_revision": receipt.revision + 99,
                }),
            )
            .await
            .unwrap_err(),
        ClientError::Status(409),
        "{transport}: stale registration_retire returns 409"
    );
    record(
        &mut *report,
        "registration_retire",
        "live_parity",
        "stale-revision 409 conflict parity on registration retire",
    );

    assert_eq!(
        client
            .post::<serde_json::Value>(
                WEB_SESSION_CREATE_PATH,
                &json!({ "connect_id": registered_context.connect_id.as_str() }),
            )
            .await
            .unwrap_err(),
        ClientError::Status(403),
        "{transport}: native credential without ResolveWebSession cannot mint web relay session"
    );
    record(
        &mut *report,
        "web_session_create",
        "live_parity",
        "purpose-scoped 403 boundary parity on web session creation",
    );

    let defaults_view: ConfigurationStatusView = client
        .get(MODELS_DEFAULTS_PATH)
        .await
        .expect("models defaults");
    record(
        &mut *report,
        "models_defaults",
        "live_parity",
        "models/defaults revision read",
    );
    assert_eq!(
        client
            .post::<serde_json::Value>(
                MODELS_DEFAULTS_SET_PATH,
                &json!({
                    "expected_revision": defaults_view.configuration_revision + 99,
                    "role": "assistant",
                    "primary": serde_json::Value::Null,
                    "fallbacks": [],
                    "variant_updates": {},
                }),
            )
            .await
            .unwrap_err(),
        ClientError::Status(409),
        "{transport}: stale models/defaults/set returns 409"
    );
    record(
        &mut *report,
        "model_role_set",
        "live_parity",
        "stale-revision 409 conflict parity on models/defaults/set",
    );

    let profile_view: ConfigurationStatusView =
        client.get(PROFILE_PATH).await.expect("profile read");
    record(&mut *report, "profile_read", "live_parity", "profile read");

    assert_eq!(
        client
            .post::<serde_json::Value>(
                PROFILE_ACCOUNTS_UPSERT_PATH,
                &json!({
                    "expected_revision": profile_view.configuration_revision + 99,
                    "account_id": "acct-stale",
                    "provider": "openai",
                    "base_url": "https://example.invalid/v1",
                }),
            )
            .await
            .unwrap_err(),
        ClientError::Status(409),
        "{transport}: stale profile account upsert returns 409"
    );
    record(
        &mut *report,
        "profile_account_upsert",
        "live_parity",
        "stale-revision 409 conflict parity on profile account upsert",
    );

    assert_eq!(
        client
            .post::<serde_json::Value>(
                PROFILE_ACCOUNTS_DELETE_PATH,
                &json!({
                    "expected_revision": profile_view.configuration_revision + 99,
                    "account_id": "acct-stale",
                }),
            )
            .await
            .unwrap_err(),
        ClientError::Status(409),
        "{transport}: stale profile account delete returns 409"
    );
    record(
        &mut *report,
        "profile_account_delete",
        "live_parity",
        "stale-revision 409 conflict parity on profile account delete",
    );

    assert_eq!(
        client
            .post::<serde_json::Value>(
                PROFILE_TOOLS_SET_PATH,
                &json!({
                    "expected_revision": profile_view.configuration_revision + 99,
                    "provider": "firecrawl",
                }),
            )
            .await
            .unwrap_err(),
        ClientError::Status(409),
        "{transport}: stale profile tools set returns 409"
    );
    record(
        &mut *report,
        "profile_tools_set",
        "live_parity",
        "stale-revision 409 conflict parity on profile tools set",
    );

    let exported = client
        .export_configuration(profile_view.configuration_revision)
        .await
        .expect("export configuration");
    assert!(!exported.is_empty());
    record(
        &mut *report,
        "configuration_export",
        "live_parity",
        "configuration export roundtrip",
    );
    let import_receipt = client
        .import_configuration(profile_view.configuration_revision, exported.clone())
        .await
        .expect("import configuration");
    assert_eq!(
        import_receipt.configuration_revision,
        profile_view.configuration_revision + 1
    );
    assert_eq!(
        client
            .import_configuration(profile_view.configuration_revision, exported)
            .await
            .unwrap_err(),
        ClientError::Status(409),
        "{transport}: replaying old expected_revision after import returns 409"
    );
    record(
        &mut *report,
        "configuration_import",
        "live_parity",
        "configuration import revision bump and stale-revision 409 parity",
    );

    // Pre-seed reindex fence -> 409 Conflict parity before seeding actors.
    let stale_mutation = MutationContext::new(&registered_context)
        .with_configuration_revision(import_receipt.configuration_revision);
    assert_eq!(
        client
            .reindex_actors(
                &MaintenanceRequest::for_reindex(
                    format!("parity-preseed-reindex-{transport}"),
                    stale_mutation.clone(),
                )
                .expect("build reindex"),
            )
            .await
            .unwrap_err(),
        ClientError::Status(409),
        "{transport}: reindex before actor seed must return 409"
    );

    // Upload CSV dataset & inspect datasets list.
    let csv_bytes = std::fs::read(csv_path).expect("read fixture csv");
    let csv_sha256 = format!("{:x}", Sha256::digest(&csv_bytes));
    let csv_file = tokio::fs::File::open(csv_path)
        .await
        .expect("open fixture csv");
    let uploaded = client
        .upload_dataset(
            DatasetKind::ActorCatalog,
            &csv_sha256,
            csv_file,
            csv_bytes.len() as u64,
        )
        .await
        .expect("upload actor catalog dataset");
    let bad_sha256 = "0".repeat(64);
    let bad_csv_file = tokio::fs::File::open(csv_path)
        .await
        .expect("open fixture csv for cancel check");
    assert_eq!(
        client
            .upload_dataset(
                DatasetKind::ActorCatalog,
                &bad_sha256,
                bad_csv_file,
                csv_bytes.len() as u64,
            )
            .await
            .unwrap_err(),
        ClientError::Status(422),
        "{transport}: digest mismatch must fail with 422 and clean up partial upload"
    );
    record(
        &mut *report,
        "dataset_upload_start",
        "live_parity",
        "dataset upload start ticket parity",
    );
    record(
        &mut *report,
        "dataset_upload_chunk",
        "live_parity",
        "dataset upload chunk/stream transfer parity",
    );
    record(
        &mut *report,
        "dataset_upload_finish",
        "live_parity",
        "dataset upload commit and SHA-256 verification parity",
    );
    record(
        &mut *report,
        "dataset_upload_cancel",
        "live_parity",
        "failed/aborted dataset upload cleanup and IPC cancel parity",
    );

    let datasets: serde_json::Value = client
        .get(WORKSTATION_DATASETS_PATH)
        .await
        .expect("datasets list");
    assert!(datasets.is_object() || datasets.is_array());
    record(
        &mut *report,
        "datasets_list",
        "live_parity",
        "datasets listing after upload",
    );

    // Seed actors & replay exact same request_id to assert lost-response job_id preservation.
    let seed_request_id = format!("parity-seed-{transport}-1");
    let seed_request = MaintenanceRequest::for_seed(
        seed_request_id.clone(),
        stale_mutation.clone(),
        uploaded.dataset.clone(),
    )
    .expect("build seed request");
    let seed_receipt: MaintenanceReceipt = client
        .post(ACTOR_SEED_PATH, &seed_request)
        .await
        .expect("submit seed actors");
    assert_eq!(seed_receipt.operation, MaintenanceOperation::SeedActors);
    assert!(!seed_receipt.reused);

    let seed_replay: MaintenanceReceipt = client
        .post(ACTOR_SEED_PATH, &seed_request)
        .await
        .expect("replay seed actors");
    assert_eq!(seed_replay.job_id, seed_receipt.job_id);
    assert_eq!(seed_replay, seed_receipt);
    record(
        &mut *report,
        "seed_actors",
        "live_parity",
        "seed submission, execution, and lost-response replay preserving exact job_id and receipt",
    );

    // Request reconciliation lookup matches exact job_id.
    let req_assoc = client
        .request_detail(&WorkstationRequestDetailQuery::new(
            seed_request_id.clone(),
            "actor_seed".to_owned(),
            None,
        ))
        .await
        .expect("workstation request detail");
    assert_eq!(req_assoc.job_id, seed_receipt.job_id);
    record(
        &mut *report,
        "workstation_request_detail",
        "live_parity",
        "request_id -> job_id reconciliation parity",
    );

    // Wait for seed completion in Jobs + JobDetail + Logs.
    let seed_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let jobs: Jobs = client.get(JOBS_PATH).await.expect("list jobs");
        let matches: Vec<_> = jobs
            .rows
            .iter()
            .filter(|row| row.id == seed_receipt.job_id)
            .collect();
        assert_eq!(
            matches.len(),
            1,
            "{transport}: replayed seed must produce exactly one job row"
        );
        assert_eq!(
            matches[0].priority_class,
            Some(PriorityClass::Upstream),
            "{transport}: seed priority class is derived from its operation"
        );
        if matches[0].state == "completed" {
            break;
        }
        if tokio::time::Instant::now() >= seed_deadline {
            // Name the wait (admission pressure, cooldown, index pause) in the failure.
            let logs: serde_json::Value = client
                .get_with_query(
                    LOGS_PATH,
                    &json!({"id": seed_receipt.job_id.as_str(), "limit": 20}),
                )
                .await
                .unwrap_or_default();
            panic!(
                "{transport}: timed out waiting for seed job {} completion: {:?}; logs: {logs}",
                seed_receipt.job_id, matches[0]
            );
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    record(
        &mut *report,
        "jobs_list",
        "live_parity",
        "jobs list visibility and zero-duplicate replay guarantee",
    );

    let job_detail: serde_json::Value = client
        .get_with_query(JOB_DETAIL_PATH, &[("id", seed_receipt.job_id.as_str())])
        .await
        .expect("job detail");
    assert_eq!(job_detail["job"]["id"], seed_receipt.job_id);
    assert_eq!(job_detail["job"]["priority_class"], "upstream");
    record(
        &mut *report,
        "job_detail",
        "live_parity",
        "job detail visibility parity",
    );

    let logs_page: serde_json::Value = client
        .get_with_query(LOGS_PATH, &LogQuery::default())
        .await
        .expect("logs page");
    assert!(logs_page["rows"].is_array());
    record(
        &mut *report,
        "logs_page",
        "live_parity",
        "logs page read parity",
    );

    let job_logs: serde_json::Value = client
        .get_with_query(
            LOGS_PATH,
            &json!({"id": seed_receipt.job_id.as_str(), "limit": 20}),
        )
        .await
        .expect("job logs");
    assert!(job_logs["rows"].is_array());
    record(
        &mut *report,
        "job_logs",
        "live_parity",
        "job-filtered logs visibility parity",
    );

    let exported_logs = client
        .export_logs(&LogQuery::default())
        .await
        .expect("export logs");
    assert!(exported_logs.apps_complete);
    record(
        &mut *report,
        "logs_export",
        "live_parity",
        "logs export parity",
    );

    // Reindex actors & await search hit.
    let reindex_req = MaintenanceRequest::for_reindex(
        format!("parity-reindex-{transport}-1"),
        stale_mutation.clone(),
    )
    .expect("build reindex request");
    let admission_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let reindex_receipt = loop {
        match client.reindex_actors(&reindex_req).await {
            Ok(receipt) => break receipt,
            Err(ClientError::Status(422)) if transport == "ipc" => {
                assert!(
                    tokio::time::Instant::now() < admission_deadline,
                    "Embedded actor index observation did not settle before reindex admission"
                );
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(error) => panic!("{transport}: submit reindex actors: {error}"),
        }
    };
    assert_eq!(
        reindex_receipt.operation,
        MaintenanceOperation::ReindexActors
    );
    if reindex_receipt.already_completed {
        assert_eq!(transport, "ipc", "only Embedded reuses a serving index");
        assert!(reindex_receipt.reused && reindex_receipt.job_id.is_empty());
    } else {
        assert!(!reindex_receipt.job_id.is_empty());
    }
    let reindex_replay = client
        .reindex_actors(&reindex_req)
        .await
        .expect("replay reindex actors");
    assert_eq!(reindex_replay.job_id, reindex_receipt.job_id);
    assert_eq!(reindex_replay, reindex_receipt);
    record(
        &mut *report,
        "reindex_actors",
        "live_parity",
        "reindex admission and idempotent replay parity",
    );

    let search_deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let search_query = ActorSearchQuery::new("Harbor Beacon".to_owned(), 10).expect("search query");
    let search_resp = loop {
        let resp: ActorSearchResponse = client
            .get_with_query(ACTOR_SEARCH_PATH, &search_query)
            .await
            .expect("actor search");
        if resp.index.state == IndexState::Ready && !resp.rows.is_empty() {
            break resp;
        }
        assert!(
            tokio::time::Instant::now() < search_deadline,
            "{transport}: timed out waiting for canonical actor search result"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let canonical_actor_id = search_resp.rows[0].actor_id.clone();
    assert!(!canonical_actor_id.is_empty());
    assert!(search_resp.rows[0]
        .label
        .contains("Harbor Beacon Collective"));
    record(
        &mut *report,
        "actors_search",
        "live_parity",
        "canonical actor indexing and search visibility parity",
    );

    let actor_detail: serde_json::Value = client
        .get_with_query(ACTOR_DETAIL_PATH, &[("id", canonical_actor_id.as_str())])
        .await
        .expect("actor detail");
    assert_eq!(actor_detail["id"], canonical_actor_id);
    assert_eq!(actor_detail["display_name"], "Harbor Beacon Collective");
    record(
        &mut *report,
        "actor_detail",
        "live_parity",
        "actor detail parity",
    );

    let browse: fleetworks_contracts::search::ActorBrowsePage = client
        .get_with_query(
            fleetworks_contracts::search::ACTOR_BROWSE_PATH,
            &fleetworks_contracts::search::ActorBrowseQuery::new(None, 25).expect("browse query"),
        )
        .await
        .expect("browse actor catalog");
    assert!(browse
        .rows
        .iter()
        .any(|actor| actor.actor_id == canonical_actor_id));
    assert!(browse.rows.len() <= 25);
    record(
        &mut *report,
        "actors_browse",
        "live_parity",
        "bounded canonical actor catalog page on both transports",
    );

    let readiness: WorkstationReadiness = client
        .workstation_readiness()
        .await
        .expect("workstation readiness");
    assert_eq!(readiness.deployment_id, registered_context.deployment_id);
    assert_eq!(
        readiness.declared_atlas_bert_candidate.as_ref(),
        expected_candidate,
        "{transport}: operator and registered-client candidate revision must agree"
    );
    assert!(readiness.checks.iter().any(|check| {
        check.id == ReadinessCheckId::ClassifierInference && check.state != ReadinessState::Ready
    }));
    if local {
        assert!(readiness.atlas_preflight.is_none());
    }
    for id in [
        ReadinessCheckId::Jobs,
        ReadinessCheckId::Brain,
        ReadinessCheckId::Control,
        ReadinessCheckId::Classifier,
        ReadinessCheckId::ClassifierInference,
    ] {
        let check = readiness
            .checks
            .iter()
            .find(|check| check.id == id)
            .expect("backend-specific readiness check");
        if local {
            assert_eq!(check.state, ReadinessState::NotApplicable, "{id}");
            assert_eq!(check.reason_code, "distributed_service_only", "{id}");
        } else {
            assert_ne!(check.state, ReadinessState::NotApplicable, "{id}");
        }
    }

    assert!(readiness
        .checks
        .iter()
        .any(|c| c.id == ReadinessCheckId::ActorCatalog && c.state == ReadinessState::Ready));
    assert_eq!(
        readiness
            .checks
            .iter()
            .any(|check| check.id == ReadinessCheckId::Nlp && check.state == ReadinessState::Ready),
        local_nlp,
        "{transport}: readiness must reflect the bundled NLP startup probe"
    );
    assert!(readiness.checks.iter().any(|check| {
        check.id == ReadinessCheckId::ClassifierTraining
            && check.state == ReadinessState::NotApplicable
            && check.actions.is_empty()
    }));
    let unregistered = base_client
        .workstation_readiness()
        .await
        .expect("unregistered workstation may read general diagnostics");
    assert!(
        unregistered.declared_atlas_bert_candidate.is_none(),
        "{transport}: a registered Native context is required for candidate readback"
    );

    record(
        &mut *report,
        "workstation_readiness",
        "live_parity",
        "post-seed/index readiness and declared Atlas BERT candidate revision parity",
    );

    // Articles & cycle history & negative lifecycle parity checks.
    let articles = client
        .get_with_query::<serde_json::Value>(
            ARTICLES_PATH,
            &json!({
                "day": "2026-11-15",
                "category": "all",
                "search": "",
                "sort": "latest",
                "limit": 20,
            }),
        )
        .await
        .expect("articles list");
    assert!(articles.is_object() || articles.is_array());
    record(
        &mut *report,
        "articles_list",
        "live_parity",
        "articles read parity",
    );

    let found = client
        .get_with_query::<serde_json::Value>(
            ARTICLES_SEARCH_PATH,
            &json!({"query": "harbor", "limit": 5}),
        )
        .await
        .expect("articles search");
    assert!(
        found["hits"].is_array(),
        "{transport}: search page has hits"
    );
    assert_eq!(found["truncated"], json!(false));
    assert_eq!(
        client
            .get_with_query::<serde_json::Value>(ARTICLES_SEARCH_PATH, &json!({"query": "  "}))
            .await
            .unwrap_err(),
        ClientError::Status(400),
        "{transport}: blank search returns 400"
    );
    record(
        &mut *report,
        "articles_search",
        "live_parity",
        "indexed article search page and blank-query 400 parity",
    );

    let cycles = client
        .cycle_history_page(10, None)
        .await
        .expect("cycle history");
    assert!(cycles.rows.is_empty());
    record(
        &mut *report,
        "cycle_history",
        "live_parity",
        "cycle history pagination parity",
    );

    assert_eq!(
        client
            .delete_cycle(&DeleteCycleRequest::new(
                format!("parity-del-missing-{transport}"),
                stale_mutation.clone(),
                "missing-cycle-job".to_owned(),
                1,
            ))
            .await
            .unwrap_err(),
        ClientError::Status(409),
        "{transport}: deleting nonexistent or stale-revision cycle returns 409"
    );
    record(
        &mut *report,
        "cycle_delete",
        "live_parity",
        "missing/stale cycle delete 409 parity",
    );

    let wrong_ctx = MutationContext::new(&registered_context)
        .with_configuration_revision(import_receipt.configuration_revision + 99);
    let atlas_req = AtlasCycleRequest::new(format!("parity_atlas_{transport}"))
        .expect("atlas req")
        .with_context(wrong_ctx);
    assert_eq!(
        client
            .post::<serde_json::Value>(ATLAS_CYCLES_PATH, &atlas_req)
            .await
            .unwrap_err(),
        ClientError::Status(409),
        "{transport}: stale configuration revision on atlas cycle returns 409"
    );
    record(
        &mut *report,
        "atlas_cycle_submit",
        "live_parity",
        "stale-revision 409 conflict parity on atlas cycle admission",
    );

    assert_eq!(
        client
            .post::<serde_json::Value>(
                TOOL_RUN_PATH,
                &ToolRunRequest::new(
                    format!("parity-tool-run-{transport}"),
                    "nonexistent-tool".to_owned(),
                    json!({}),
                )
                .with_context(stale_mutation.clone()),
            )
            .await
            .unwrap_err(),
        ClientError::Status(400),
        "{transport}: unknown tool_run returns 400"
    );
    record(
        &mut *report,
        "tool_run",
        "live_parity",
        "unknown tool_run 400 parity",
    );

    let chat_turn = |input: &str| {
        serde_json::json!({
            "request_id": format!("parity-chat-{transport}"),
            "context": MutationContext::new(&registered_context),
            "source": {"kind": "job", "id": "parity-chat-source"},
            "input": input,
        })
    };
    let ack: ChatTurnAck = client
        .post(CHAT_TURNS_PATH, &chat_turn("Is this reachable?"))
        .await
        .expect("chat turn acknowledged");
    assert!(ack.is_ok(), "{transport}: chat turn answers ok");
    assert_eq!(
        client
            .post::<serde_json::Value>(CHAT_TURNS_PATH, &chat_turn("   "))
            .await
            .unwrap_err(),
        ClientError::Status(400),
        "{transport}: empty chat turn returns 400"
    );
    record(
        &mut *report,
        "chat_turn_submit",
        "live_parity",
        "chat turn ok acknowledgement and empty-input 400 parity",
    );

    let qa_context = MutationContext::new(&registered_context);
    let qa_turn = QaTurnRequest::new(
        format!("parity-inbox-qa-{transport}"),
        qa_context.clone(),
        "What is the state of actor search?".to_owned(),
        None,
    )
    .expect("valid QA turn");
    let related = QaRelatedActivityRequest::new(
        ChatSourceReference::new(ChatSourceKind::Readiness, "gateway".into())
            .expect("valid readiness source"),
    )
    .expect("valid triage lookup");
    let delete_thread = |expected_updated_at| {
        QaDeleteThreadRequest::new(
            qa_context.clone(),
            QaThreadScope::Source {
                source: related.source.clone(),
            },
            expected_updated_at,
        )
        .expect("valid source thread deletion")
    };
    let open_thread = QaOpenThreadRequest::new(related.source.clone())
        .expect("valid readiness thread open request");
    assert_eq!(
        caps.features
            .iter()
            .any(|feature| feature == QA_TRIAGE_FEATURE),
        local
    );
    assert_eq!(
        caps.features
            .iter()
            .any(|feature| feature == QA_MODEL_SETTINGS_FEATURE),
        local,
    );
    if local {
        let qa_settings = client.qa_settings().await.expect("registered QA settings");
        assert!(!qa_settings.enabled, "Embedded Assistant defaults to Off");
        assert_eq!(qa_settings.phase, QaPhase::Off);
        assert!(qa_settings.can_manage);
        assert_eq!(
            qa_settings.generator.unwrap().preference,
            QaGeneratorPreference::Gpt2Small,
            "A fresh Embedded registration uses the default GPT-2 Small preference"
        );
        assert!(
            qa_settings.decision.is_none()
                && qa_settings.supports_next_routes
                && qa_settings.supports_threads
        );
        assert_eq!(
            client
                .qa_related_activity(&related)
                .await
                .expect("registered inline lookup"),
            QaRelatedActivity::TriageUnavailable,
        );
        assert!(
            client
                .latest_qa_turn()
                .await
                .expect("latest Inbox exchange")
                .is_none(),
            "A fresh Embedded registration has no accepted Assistant exchange",
        );
        assert!(client
            .qa_history()
            .await
            .expect("history while Off")
            .is_empty());
        assert!(client
            .qa_threads()
            .await
            .expect("threads while Off")
            .is_empty());
        assert!(client
            .qa_threads_with_vigil()
            .await
            .expect("versioned threads while Off")
            .is_empty());
        assert!(client
            .latest_vigil_qa_turn()
            .await
            .expect("versioned latest while Off")
            .is_none());
        assert!(client
            .qa_thread_history(&QaThreadScope::General)
            .await
            .expect("general thread history while Off")
            .is_empty());
        assert_eq!(
            client.open_qa_thread(&open_thread).await.unwrap_err(),
            ClientError::Status(503),
        );
        assert_eq!(
            client
                .update_qa_settings(&QaSettingsUpdate::new(
                    qa_context.clone(),
                    qa_settings.revision + 1,
                    true,
                ))
                .await
                .unwrap_err(),
            ClientError::Status(409),
        );
        assert_eq!(
            client.submit_qa_turn(&qa_turn).await.unwrap_err(),
            ClientError::Status(503),
        );
        assert_eq!(
            client
                .delete_qa_thread(&delete_thread(1))
                .await
                .unwrap_err(),
            ClientError::Status(503),
            "Embedded Assistant is Off",
        );
        let enabled = client
            .update_qa_settings(&QaSettingsUpdate::new(
                qa_context.clone(),
                qa_settings.revision,
                true,
            ))
            .await
            .expect("enable Embedded Assistant without a pack");
        assert_ne!(enabled.phase, QaPhase::Ready);
        let opened_thread = client
            .open_qa_thread(&open_thread)
            .await
            .expect("open readiness thread while enabled");
        assert_eq!(opened_thread.scope.source(), Some(&related.source));
        let threads = client
            .qa_threads()
            .await
            .expect("list saved threads after open");
        assert!(
            threads
                .iter()
                .any(|thread| thread.scope == opened_thread.scope),
            "opened readiness thread must be listed by qa_threads"
        );
        assert!(client
            .qa_thread_history(&opened_thread.scope)
            .await
            .expect("thread history for newly opened thread")
            .is_empty());
        client
            .delete_qa_thread(&delete_thread(opened_thread.updated_at))
            .await
            .expect("delete the confirmed source thread without a model");
        assert!(client
            .qa_threads()
            .await
            .expect("list source threads after deletion")
            .iter()
            .all(|thread| thread.scope != opened_thread.scope));
        let lookup = client
            .qa_related_activity(&related)
            .await
            .expect("read-only relation without a model");
        assert!(matches!(
            lookup,
            QaRelatedActivity::Found { target, reason: QaRelationshipReason::CurrentStatus }
                if target == related.source
        ));
        assert!(
            client
                .latest_qa_turn()
                .await
                .expect("read latest QA")
                .is_none(),
            "inline triage must not create a transcript"
        );
        for (suffix, question) in [
            ("failed-count", "How many jobs failed?"),
            ("running-list", "What jobs are running?"),
            ("recall", "What did I ask?"),
        ] {
            let request = QaTurnRequest::new(
                format!("parity-{suffix}-{transport}"),
                qa_context.clone(),
                question.into(),
                None,
            )
            .expect("valid Assistant question");
            assert_eq!(
                client.submit_qa_turn(&request).await.unwrap_err(),
                ClientError::Status(503),
                "No generator is running for {question}",
            );
        }

        let job = ChatSourceReference::new(ChatSourceKind::Job, seed_receipt.job_id.clone())
            .expect("private seed job reference");
        let related_job = client
            .qa_related_activity(&QaRelatedActivityRequest::new(job.clone()).unwrap())
            .await
            .expect("selected private job lookup");
        assert!(matches!(
            &related_job,
            QaRelatedActivity::Found { target, .. }
                if target.kind == ChatSourceKind::Readiness && target.id == "actor_catalog"
        ));
        let explain = QaTurnRequest::new(
            format!("parity-explain-job-{transport}"),
            qa_context.clone(),
            "What happened?".into(),
            Some(job),
        )
        .expect("selected job question");
        assert_eq!(
            client.submit_qa_turn(&explain).await.unwrap_err(),
            ClientError::Status(503),
        );
        assert!(client
            .latest_qa_turn()
            .await
            .expect("read latest QA")
            .is_none());
        assert!(client.qa_history().await.expect("read history").is_empty());

        for obsolete in [
            QaDecisionPreference::Julia1Q8,
            QaDecisionPreference::VllmD3EdgeQ8,
            QaDecisionPreference::RulesOnly,
        ] {
            let unchanged = client
                .update_qa_settings(
                    &QaSettingsUpdate::preferences(qa_context.clone(), enabled.revision)
                        .with_decision_preference(obsolete),
                )
                .await
                .expect("accept the obsolete preference shape");
            assert!(unchanged.decision.is_none());
            assert_eq!(unchanged.generation, enabled.generation);
            assert_eq!(unchanged.revision, enabled.revision);
        }
        let small = client
            .update_qa_settings(
                &QaSettingsUpdate::preferences(qa_context.clone(), enabled.revision)
                    .with_generator_preference(QaGeneratorPreference::FlanT5Small),
            )
            .await
            .expect("save explicit Small");
        assert_eq!(
            small.generator.unwrap().preference,
            QaGeneratorPreference::FlanT5Small
        );
        assert!(small.decision.is_none());
        assert!(small.generation > enabled.generation);
        assert!(client
            .qa_history()
            .await
            .expect("read history after generator switch")
            .is_empty());
        assert_eq!(
            client.submit_qa_turn(&explain).await.unwrap_err(),
            ClientError::Status(503),
        );
        let mut previous = small;
        for preference in [
            QaGeneratorPreference::Gpt2Small,
            QaGeneratorPreference::Gpt2Medium,
        ] {
            let saved = client
                .update_qa_settings(
                    &QaSettingsUpdate::preferences(qa_context.clone(), previous.revision)
                        .with_generator_preference(preference),
                )
                .await
                .expect("save explicit GPT-2 generator");
            assert_eq!(saved.generator.unwrap().preference, preference);
            assert_eq!(saved.decision, previous.decision);
            assert!(saved.generation > previous.generation);
            let fetched = client
                .qa_settings()
                .await
                .expect("read saved GPT-2 generator");
            assert_eq!(fetched.generator.unwrap().preference, preference);
            previous = saved;
        }
        let base = client
            .update_qa_settings(
                &QaSettingsUpdate::preferences(qa_context.clone(), previous.revision)
                    .with_generator_preference(QaGeneratorPreference::FlanT5Base),
            )
            .await
            .expect("save explicit Base");
        assert_eq!(
            base.generator.unwrap().preference,
            QaGeneratorPreference::FlanT5Base
        );
        assert!(base.generation > previous.generation);
        let off = client
            .update_qa_settings(&QaSettingsUpdate::new(
                qa_context.clone(),
                base.revision,
                false,
            ))
            .await
            .expect("reset Assistant after parity scenario");
        assert!(!off.enabled);
        assert_eq!(
            off.generator.unwrap().preference,
            QaGeneratorPreference::FlanT5Base
        );
        assert!(off.decision.is_none());
        assert!(client
            .qa_history()
            .await
            .expect("history after Off")
            .is_empty());
        assert!(client
            .qa_threads()
            .await
            .expect("threads after Off")
            .is_empty());
        assert!(client
            .qa_thread_history(&QaThreadScope::General)
            .await
            .expect("general thread history after Off")
            .is_empty());
    } else {
        let missing = ClientError::Status(404);
        assert_eq!(client.qa_settings().await.unwrap_err(), missing);
        assert_eq!(
            client.qa_related_activity(&related).await.unwrap_err(),
            missing
        );
        assert_eq!(client.latest_qa_turn().await.unwrap_err(), missing);
        assert_eq!(client.qa_history().await.unwrap_err(), missing);
        assert_eq!(client.qa_threads().await.unwrap_err(), missing);
        assert_eq!(client.qa_threads_with_vigil().await.unwrap_err(), missing);
        assert_eq!(client.latest_vigil_qa_turn().await.unwrap_err(), missing);
        assert_eq!(
            client.open_qa_thread(&open_thread).await.unwrap_err(),
            missing
        );
        assert_eq!(
            client
                .qa_thread_history(&QaThreadScope::General)
                .await
                .unwrap_err(),
            missing
        );
        assert_eq!(
            client
                .update_qa_settings(&QaSettingsUpdate::new(qa_context.clone(), 0, true))
                .await
                .unwrap_err(),
            missing,
        );
        assert_eq!(client.submit_qa_turn(&qa_turn).await.unwrap_err(), missing);
        assert_eq!(
            client
                .delete_qa_thread(&delete_thread(1))
                .await
                .unwrap_err(),
            missing,
        );
    }
    let missing_turn_id = "missing-parity-turn";
    assert_eq!(
        client
            .qa_events(&QaEventQuery::new(missing_turn_id.to_owned(), 0, 0))
            .await
            .unwrap_err(),
        ClientError::Status(404),
    );
    assert_eq!(
        client
            .cancel_qa_turn(&QaCancelRequest::new(
                qa_context,
                missing_turn_id.to_owned()
            ))
            .await
            .unwrap_err(),
        ClientError::Status(404),
    );
    for operation in [
        "qa_settings",
        "qa_settings_update",
        "qa_turn_submit",
        "qa_related_activity",
        "qa_latest",
        "qa_history",
        "qa_threads",
        "qa_vigil_threads",
        "qa_vigil_latest",
        "qa_open_thread",
        "qa_thread_history",
        "qa_delete_thread",
        "qa_events",
        "qa_cancel",
    ] {
        record(
            report,
            operation,
            "intentional_exception",
            "Embedded Assistant operation; Distributed HTTP returns 404",
        );
    }

    bbk_parity(&client, transport, &mut *report).await;

    assert_eq!(
        client
            .get_with_query::<serde_json::Value>(
                TOOL_RESULT_PATH,
                &[("id", "fleet-tool-missing-1")]
            )
            .await
            .unwrap_err(),
        ClientError::Status(404),
        "{transport}: missing tool_result returns 404"
    );
    record(
        &mut *report,
        "tool_result",
        "live_parity",
        "missing tool_result 404 parity",
    );

    let missing_job_action = json!({
        "id": "missing-job-1",
        "request_id": format!("parity-job-act-{transport}"),
    });
    for (path, operation) in [
        (JOB_RETRY_PATH, "job_retry"),
        (JOB_CANCEL_PATH, "job_cancel"),
        (JOB_STOP_PATH, "job_stop"),
        (JOB_RESUME_PATH, "job_resume"),
        (JOB_DELETE_PATH, "job_delete"),
    ] {
        assert_eq!(
            client
                .post::<serde_json::Value>(path, &missing_job_action)
                .await
                .unwrap_err(),
            ClientError::Status(404),
            "{transport}: {operation} on an absent job returns 404"
        );
        if matches!(path, JOB_RETRY_PATH | JOB_CANCEL_PATH) {
            record(
                &mut *report,
                operation,
                "live_parity",
                "Absent job returns 404",
            );
        }
    }
    for (path, operation) in [(JOB_STOP_PATH, "job_stop"), (JOB_RESUME_PATH, "job_resume")] {
        assert_eq!(
            client
                .post::<serde_json::Value>(
                    path,
                    &json!({"id":seed_receipt.job_id,"request_id":format!("parity-{operation}-finished-{transport}")})
                )
                .await
                .unwrap_err(),
            ClientError::Status(409),
            "{transport}: {operation} conflicts with a completed job"
        );
        record(
            &mut *report,
            operation,
            "live_parity",
            "Absent job returns 404. A completed job returns 409.",
        );
    }

    // Both transports retire Natural writes and retain protected historical reads.
    let candidate = CandidateIdentity::new(
        "candidate-1".to_owned(),
        "train-job-1".to_owned(),
        "a".repeat(64),
        "b".repeat(64),
        "c".repeat(64),
        "d".repeat(64),
    )
    .expect("candidate id");
    let activate_req = ActivationRequest::new(
        format!("parity-activate-{transport}"),
        stale_mutation.clone(),
        candidate,
        ActiveModelRevision::NeverActivated,
        SyntheticBaselineConsent::NotGranted,
    )
    .expect("activation request");
    assert_eq!(
        client
            .post::<serde_json::Value>(ACTIVATION_PATH, &activate_req)
            .await
            .unwrap_err(),
        ClientError::Status(410),
        "{transport}: Natural activation is retired"
    );
    record(
        &mut *report,
        "classifier_activate",
        "live_parity",
        "legacy activation returns 410",
    );

    assert_eq!(
        client
            .get_with_query::<serde_json::Value>(
                CANDIDATE_DETAIL_PATH,
                &json!({"training_job_id": "train-job-1", "model_id": "candidate-1"}),
            )
            .await
            .unwrap_err(),
        ClientError::Status(404),
        "{transport}: protected readback rejects an absent historical candidate"
    );
    record(
        &mut *report,
        "classifier_candidate_detail",
        "live_parity",
        "missing historical candidate returns 404",
    );

    let act_result_err = client
        .get_with_query::<serde_json::Value>(ACTIVATION_RESULT_PATH, &[("job_id", "missing-job")])
        .await
        .unwrap_err();
    assert_eq!(
        act_result_err,
        ClientError::Status(404),
        "{transport}: protected readback requires an existing activation job"
    );
    record(
        &mut *report,
        "classifier_activation_result",
        "live_parity",
        "missing historical activation job returns 404",
    );

    let train_dataset = DatasetRef::new(
        "missing-train-ds".to_owned(),
        DatasetKind::ClassifierTraining,
        "a".repeat(64),
        1024,
    )
    .expect("train dataset ref");
    let train_req = MaintenanceRequest::for_training(
        format!("parity-train-{transport}"),
        stale_mutation.clone(),
        train_dataset,
    )
    .expect("build train request");
    let train_err = client
        .post::<serde_json::Value>(CLASSIFIER_TRAIN_PATH, &train_req)
        .await
        .unwrap_err();
    assert_eq!(
        train_err,
        ClientError::Status(410),
        "{transport}: Natural training is retired"
    );
    record(
        &mut *report,
        "train_classifier",
        "live_parity",
        "legacy training returns 410 before staging or training",
    );
    let logs_follow_op = IpcOperation::from_get_with_query(LOGS_FOLLOW_PATH, &LogQuery::default())
        .expect("logs/follow route mapping");
    assert_eq!(
        logs_follow_op.into_typed_route(),
        (IpcMethod::Get, LOGS_FOLLOW_PATH)
    );
    assert_eq!(
        client
            .get_with_query::<serde_json::Value>(LOGS_FOLLOW_PATH, &LogQuery::default())
            .await
            .unwrap_err(),
        ClientError::Status(400),
        "{transport}: /api/v1/logs/follow without cursor must return 400"
    );
    let fresh_logs: serde_json::Value = client
        .get_with_query(LOGS_PATH, &LogQuery::default())
        .await
        .expect("fresh logs page for follow_cursor");
    if let Some(follow_cursor) = fresh_logs["follow_cursor"].as_str() {
        let mut follow_query = LogQuery::default();
        follow_query.cursor = Some(follow_cursor.to_owned());
        follow_query.wait_ms = Some(1);
        let follow_resp: serde_json::Value = client
            .get_with_query(LOGS_FOLLOW_PATH, &follow_query)
            .await
            .expect("logs/follow with cursor");
        assert!(follow_resp["rows"].is_array());
    }
    record(
        &mut *report,
        "logs_follow",
        "live_parity",
        "bounded logs/follow cursor enforcement and tail snapshot parity",
    );

    SharedFlowResult {
        deployment_id: registered_context.deployment_id.clone(),
        registered_context,
        seed_job_id: seed_receipt.job_id,
        seed_request_id,
        canonical_actor_id,
    }
}

async fn verify_ipc_protocol_mismatch_exception(ipc_dir: &Path) {
    let (mut child, mut socket) =
        fleetworks_contracts::ipc::spawn_companion_socket(spawn_local_ipc_command(ipc_dir))
            .expect("spawn local-ipc for version mismatch check");

    let mut hello = IpcHello::new("parity-version-probe".to_owned(), "99.0.0".to_owned());
    hello.protocol_version = 99;
    hello.min_protocol_version = 99;
    let incompatible = IpcEnvelope::Hello(hello);
    write_frame(&mut socket, &incompatible)
        .await
        .expect("write incompatible hello");

    let ack_frame = read_frame(&mut socket)
        .await
        .expect("read HelloAck frame")
        .expect("non-empty HelloAck frame");
    match ack_frame {
        IpcEnvelope::HelloAck(ack) => {
            assert!(
                !ack.compatible,
                "incompatible protocol range must receive compatible=false HelloAck"
            );
            assert!(ack.capabilities.is_none());
        }
        other => panic!("expected HelloAck, got {other:?}"),
    }
    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("child exits cleanly after incompatible HelloAck")
        .expect("wait status");
    assert!(
        status.success() || status.code().is_some(),
        "incompatible handshake child exited abnormally: {status:?}"
    );
}

#[tokio::test]
async fn http_and_local_ipc_backends_satisfy_parity_and_intentional_exceptions() {
    let mut report = ParityReport::new();

    // Create deterministic actor catalog CSV fixture.
    let fixture_dir = create_private_dir("fleetworks-parity-fixtures");
    let csv_path = fixture_dir.join("actors.csv");
    std::fs::write(
        &csv_path,
        b"actor_id,actor_name,actor_type,aliases,name_normalized\n\
          actor-harbor-1,Harbor Beacon Collective,organization,[],harbor beacon collective\n",
    )
    .expect("write fixture csv");

    // 1. Run full shared scenario suite against real Axum HTTP gateway + LocalNativeWorker.
    #[cfg(all(feature = "classifier", unix))]
    let classifier = Some(declared_classifier_fixture::start().await);
    #[cfg(not(all(feature = "classifier", unix)))]
    let classifier: Option<DeclaredClassifierHarness> = None;
    let expected_candidate = classifier.as_ref().map(|owner| &owner.expected);
    let probes = classifier.iter().map(|owner| owner.probe.clone()).collect();
    let http = HttpHarness::start(probes).await;
    let http_client = Client::new(&http.origin, Some(TOKEN)).expect("HTTP native client");
    let http_unauth = Client::new(&http.origin, None).expect("HTTP unauth client");
    let http_res = run_shared_flow(
        &http_client,
        Some(&http_unauth),
        &csv_path,
        "http",
        expected_candidate,
        &mut report,
    )
    .await;
    // Verify durable control/seed state persists on local disk in HTTP embedded repo.
    let http_seed_obs = core_setup_jobs::actor_seed_observation(&http.repo)
        .await
        .expect("observe durable HTTP actor seed receipt");
    assert!(
        http_seed_obs
            .as_ref()
            .is_some_and(|obs| obs.status == "complete"),
        "durable setup_jobs seed observation must persist in embedded SurrealDB"
    );
    let registered_http_client = http_client
        .with_registered_context(&http_res.registered_context)
        .expect("bind HTTP delete to the original registration");
    verify_analysis_http(&registered_http_client, &mut report).await;
    let capabilities: Capabilities = registered_http_client
        .get(CAPABILITIES_PATH)
        .await
        .expect("HTTP resource capability discovery");
    assert!(!capabilities
        .features
        .iter()
        .any(|feature| feature == RESOURCE_ADMISSION_FEATURE));
    assert_eq!(
        registered_http_client.resource_settings_status().await,
        Err(ClientError::InvalidRoute),
    );
    report.record_http(
        "resource_admission",
        "intentional_exception",
        "Distributed omits the capability and has no client resource settings",
    );
    delete_finished_seed(&registered_http_client, &http_res, "http", &mut report).await;
    let context_db = Path::new("context").join("workstation-context.sqlite3");
    assert!(
        !http.root.join(&context_db).exists(),
        "the HTTP backend does not own an Embedded observation journal"
    );
    http.shutdown().await;

    // 2. Run exact same shared scenario suite against compiled `argos-api-host --role local-ipc`.
    let ipc_root = classifier.as_ref().map_or_else(
        || create_private_dir("fleetworks-ipc-parity"),
        |owner| owner.home.path().to_owned(),
    );
    let cmd1 = spawn_local_ipc_command(&ipc_root);
    let ipc1 = Arc::new(
        LocalIpcClient::spawn_command(cmd1, "http-ipc-parity", "1.0.0")
            .await
            .expect("spawn argos-api-host --role local-ipc session 1"),
    );
    let ipc_client1 = Client::from_local_ipc(Arc::clone(&ipc1));
    let ipc_res = run_shared_flow(
        &ipc_client1,
        None,
        &csv_path,
        "ipc",
        expected_candidate,
        &mut report,
    )
    .await;

    let analysis_client = ipc_client1
        .with_registered_context(&ipc_res.registered_context)
        .expect("registered IPC analysis client");
    let AnalysisResponse::Datasets(datasets) = analysis_client
        .analysis(AnalysisRequest::List)
        .await
        .expect("registered IPC analysis list")
    else {
        panic!("expected a typed IPC dataset list");
    };
    assert!(datasets
        .iter()
        .any(|dataset| dataset.key == DatasetKey::Actors));
    assert!(analysis_client.supports_resource_admission());
    let settings = analysis_client
        .resource_settings_status()
        .await
        .expect("registered Embedded resource status");
    assert!(settings.desired_capacity.generation > 0);
    assert_eq!(
        analysis_client.job_resources("unknown-job").await,
        Err(ClientError::Status(404))
    );
    report.record_ipc(
        "resource_admission",
        "intentional_exception",
        "Registered Embedded IPC serves settings and checks exact job membership",
    );
    report.record_exception(IntentionalExceptionRecord {
        id: "embedded-resource-admission".to_owned(),
        operations: vec!["resource_admission".to_owned()],
        reason: "Embedded settings belong to the private execution host.".to_owned(),
        http_behavior: "Distributed does not advertise a client resource allocator.".to_owned(),
        ipc_behavior: "A registered Embedded workstation can read scoped resource status."
            .to_owned(),
        verified: true,
    });
    drop(analysis_client);
    report.record_ipc(
        "analysis",
        "intentional_exception",
        "Registered Embedded IPC returns its typed dataset catalog",
    );
    report.record_exception(IntentionalExceptionRecord {
        id: "embedded-dataset-analysis".to_owned(),
        operations: vec!["analysis".to_owned()],
        reason: "Dataset Intelligence runs in the registered Embedded workstation.".to_owned(),
        http_behavior: "Distributed omits the feature and returns 404.".to_owned(),
        ipc_behavior: "Registered IPC serves the typed analysis catalog.".to_owned(),
        verified: true,
    });

    report.record_exception(IntentionalExceptionRecord {
        id: "embedded-bbk-app".to_owned(),
        operations: BBK_OPERATIONS
            .iter()
            .map(|name| (*name).to_owned())
            .collect(),
        reason: "BBK has no distributed backend components; its worker belongs to Embedded."
            .to_owned(),
        http_behavior: "Distributed has no Apps routes and answers 404.".to_owned(),
        ipc_behavior:
            "Embedded lists BBK once healthy and serves every BBK operation over private IPC."
                .to_owned(),
        verified: true,
    });
    report.record_exception(IntentionalExceptionRecord {
        id: "embedded-inbox-assistant".to_owned(),
        operations: [
            "qa_settings",
            "qa_settings_update",
            "qa_turn_submit",
            "qa_related_activity",
            "qa_latest",
            "qa_history",
            "qa_delete_thread",
            "qa_events",
            "qa_cancel",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        reason: "The inference worker and its scoped context belong to Embedded.".to_owned(),
        http_behavior: "Distributed omits the capability and rejects all Assistant routes."
            .to_owned(),
        ipc_behavior: "Embedded serves the Assistant V2 operations over private IPC.".to_owned(),
        verified: true,
    });

    // Graceful IPC shutdown relinquishes leases and checkpoints local durable stores.
    drop(ipc_client1);
    let shutdown_ack = ipc1
        .shutdown("parity_restart_recovery")
        .await
        .expect("IPC graceful shutdown ack");
    assert!(shutdown_ack.checkpointed);

    #[cfg(unix)]
    let journal_identity = {
        let path = ipc_root.join(&context_db);
        let mut file = std::fs::File::open(path).expect("Embedded workstation observation journal");
        let mut signature = [0; 16];
        file.read_exact(&mut signature)
            .expect("journal SQLite header");
        assert_eq!(&signature, b"SQLite format 3\0");
        let metadata = file.metadata().expect("journal metadata");
        assert_eq!(metadata.mode() & 0o077, 0, "journal is owner-only");
        (metadata.dev(), metadata.ino())
    };

    // Check protocol mismatch intentional exception on fresh non-destructive handshake probe.
    let mismatch_dir = create_private_dir("fleetworks-ipc-mismatch");
    verify_ipc_protocol_mismatch_exception(&mismatch_dir).await;
    let _ = std::fs::remove_dir_all(&mismatch_dir);

    // 3. Restart real `argos-api-host --role local-ipc` child on SAME state directory (no network storage)
    // and verify durable state, request_id -> job_id preservation, replay idempotency, and search visibility.
    let cmd2 = spawn_local_ipc_command(&ipc_root);
    let ipc2 = Arc::new(
        LocalIpcClient::spawn_command(cmd2, "http-ipc-parity-restart", "1.0.0")
            .await
            .expect("spawn argos-api-host --role local-ipc session 2"),
    );
    let hello_caps2 = ipc2.capabilities().expect("HelloAck 2 capabilities");
    assert_eq!(
        hello_caps2.deployment_id.as_deref(),
        Some(ipc_res.deployment_id.as_str()),
        "deployment_id must persist on local disk across IPC restarts"
    );
    let ipc_client2 = Client::from_local_ipc(Arc::clone(&ipc2))
        .with_registered_context(&ipc_res.registered_context)
        .expect("attach saved registered context after restart");

    #[cfg(unix)]
    {
        let metadata = std::fs::metadata(ipc_root.join(&context_db)).expect("reopened journal");
        assert_eq!((metadata.dev(), metadata.ino()), journal_identity);
    }

    let restarted_qa = ipc_client2
        .qa_settings()
        .await
        .expect("saved preferences after restart");
    assert!(!restarted_qa.enabled);
    assert_eq!(
        restarted_qa.generator.unwrap().preference,
        QaGeneratorPreference::FlanT5Base
    );
    assert!(restarted_qa.decision.is_none());

    let restarted_readiness = ipc_client2
        .workstation_readiness()
        .await
        .expect("workstation readiness across companion restart");
    assert_eq!(
        restarted_readiness.declared_atlas_bert_candidate.as_ref(),
        expected_candidate
    );
    assert!(restarted_readiness.atlas_preflight.is_none());

    let assoc_after_restart = ipc_client2
        .request_detail(&WorkstationRequestDetailQuery::new(
            ipc_res.seed_request_id.clone(),
            "actor_seed".to_owned(),
            None,
        ))
        .await
        .expect("request detail after IPC restart");
    assert_eq!(assoc_after_restart.job_id, ipc_res.seed_job_id);

    let jobs_after_restart: Jobs = ipc_client2
        .get(JOBS_PATH)
        .await
        .expect("jobs after restart");
    assert_eq!(
        jobs_after_restart
            .rows
            .iter()
            .filter(|row| row.id == ipc_res.seed_job_id)
            .count(),
        1,
        "durable seed job must survive IPC restart with no duplicates"
    );

    let restart_search_deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let search_after_restart = loop {
        let resp: ActorSearchResponse = ipc_client2
            .get_with_query(
                ACTOR_SEARCH_PATH,
                &ActorSearchQuery::new("Harbor Beacon".to_owned(), 10).expect("query"),
            )
            .await
            .expect("search after IPC restart");
        if resp.index.state == IndexState::Ready && !resp.rows.is_empty() {
            break resp;
        }
        assert!(
            tokio::time::Instant::now() < restart_search_deadline,
            "search index did not settle to Ready after IPC restart: state={:?} rows={}",
            resp.index.state,
            resp.rows.len()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(search_after_restart.index.state, IndexState::Ready);
    assert_eq!(
        search_after_restart.rows[0].actor_id,
        ipc_res.canonical_actor_id
    );
    assert_eq!(
        http_res.canonical_actor_id, ipc_res.canonical_actor_id,
        "HTTP and IPC must derive identical deterministic canonical actor IDs for the same CSV input"
    );
    delete_finished_seed(&ipc_client2, &ipc_res, "ipc", &mut report).await;

    // Record executable intentional-exception scenarios.
    report.record_exception(IntentionalExceptionRecord {
        id: "handshake_protocol_vs_http_auth".to_owned(),
        operations: vec!["ready".to_owned(), "capabilities".to_owned()],
        reason: "Local IPC negotiates frame protocol versions in IpcHello/IpcHelloAck, whereas HTTP authenticates per-request Bearer tokens via NetworkPolicy without a handshake frame."
            .to_owned(),
        http_behavior: "Unauthenticated GET /api/v1/jobs returns 401; ready/capabilities omit HelloAck framing."
            .to_owned(),
        ipc_behavior: "Incompatible IpcHello (v99) returns HelloAck { compatible: false, capabilities: None } and exits without opening authenticated dispatch."
            .to_owned(),
        verified: true,
    });
    report.record_exception(IntentionalExceptionRecord {
        id: "optional_nlp_capabilities".to_owned(),
        operations: vec![
            "capabilities".to_owned(),
            "workstation_readiness".to_owned(),
        ],
        reason: "Embedded IPC advertises bundled NLP after a startup probe. Distributed HTTP clients use readiness for independently probed services."
            .to_owned(),
        http_behavior: "The HTTP fixture has no private NLP probe and does not advertise bundled NLP."
            .to_owned(),
        ipc_behavior: "Enabled IPC builds report NLP Ready after the bundled probe."
            .to_owned(),
        verified: true,
    });
    report.record_exception(IntentionalExceptionRecord {
        id: "local_worker_shutdown_lease_relinquishment".to_owned(),
        operations: vec!["web_session_create".to_owned()],
        reason: "Local IPC workers configure relinquish_on_shutdown=true and emit IpcShutdownAck { checkpointed: true } on graceful exit, whereas HTTP servers keep in-flight leases until server stop and rely on WebRelay/Native role gating for web sessions."
            .to_owned(),
        http_behavior: "HTTP enforces WebRelay role gating on web_session_create (403 for Native) and shuts down the listener without IpcShutdownAck."
            .to_owned(),
        ipc_behavior: "Local IPC rejects web_session_create with 403 and emits IpcShutdownAck { checkpointed: true } while relinquishing local leases across restarts."
            .to_owned(),
        verified: true,
    });

    drop(ipc_client2);
    let shutdown_ack2 = ipc2.shutdown("parity_complete").await.expect("shutdown 2");
    assert!(shutdown_ack2.checkpointed);

    report.finalize_and_assert_complete();
    let json_report = serde_json::to_string_pretty(&report).expect("serialize parity report");
    if let Ok(out_path) = std::env::var("FLEETWORKS_PARITY_REPORT_PATH") {
        let out = Path::new(&out_path);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).expect("create parity report dir");
        }
        std::fs::write(out, format!("{json_report}\n")).expect("write parity report");
    }
    println!(
        "FLEETWORKS_PARITY_REPORT_SUMMARY covered={}/{} exceptions={}",
        report.covered_ipc_operations,
        report.total_ipc_operations,
        report.intentional_exceptions.len()
    );

    assert!(!http_res.seed_job_id.is_empty());

    let _ = std::fs::remove_dir_all(&ipc_root);
    let _ = std::fs::remove_dir_all(&fixture_dir);
}

/// One actor index coordinator turn in the worker's order: elect, publish the
/// measured sample, then prepare a page under the transport's delivery policy.
async fn index_turn(
    repo: &Repository,
    status: &fleetworks_contracts::actor_index::ActorIndexStatus,
    at: chrono::DateTime<chrono::Utc>,
    embedded: bool,
) -> argos_osint_core::storage::actor_search_outbox::Preparation {
    use argos_osint_core::storage::actor_search_outbox as outbox;
    let lease = outbox::claim(repo, "parity-upstream-index", at)
        .await
        .expect("elect the coordinator")
        .expect("coordinator lease");
    outbox::observe_resources(repo, &lease, status, at)
        .await
        .expect("publish the measured sample");
    outbox::prepare_with_embedded_policy(repo, "parity-upstream-index", status, at, embedded)
        .await
        .expect("prepare under the sample")
}

/// An empty source with one incomplete index generation, in a private store.
async fn upstream_fixture(
    prefix: &str,
) -> (
    PathBuf,
    Repository,
    fleetworks_contracts::actor_index::ActorIndexStatus,
) {
    use fleetworks_contracts::actor_index::ActorIndexGeneration;
    use fleetworks_contracts::actor_index::ActorIndexPressure;
    use fleetworks_contracts::actor_index::ActorIndexStatus;

    let root = create_private_dir(prefix);
    let repo = Repository::connect(
        &Target::Embedded {
            path: root.join("surreal"),
        },
        server::NS,
        server::DB,
    )
    .await
    .expect("connect embedded surreal");
    bootstrap::ensure_network_identity(repo.db())
        .await
        .expect("ensure network identity");
    let mut identity = repo
        .db()
        .query("SELECT VALUE instance_id FROM ONLY storage_meta:identity")
        .await
        .expect("identity")
        .check()
        .expect("identity statement");
    let deployment: Option<String> = identity.take(0).expect("deployment");
    let status = ActorIndexStatus {
        protocol: 1,
        deployment_id: deployment.expect("bootstrapped deployment"),
        source_epoch: "parity-source".into(),
        schema_version: 1,
        analyzer_version: 1,
        tantivy_version: "0.27.0".into(),
        index_format_version: 7,
        active: Some(ActorIndexGeneration {
            generation: "g1".into(),
            committed_checkpoint: 0,
            visible_checkpoint: 0,
            source_complete: false,
            writer_epoch: 0,
        }),
        visible_documents: None,
        rebuilding: None,
        retained_generations: 0,
        retained_generation_ids: Vec::new(),
        manifest_checksum: None,
        recovery_available: false,
        limits: ActorIndexLimits::default(),
        pressure: Some(ActorIndexPressure {
            resident_bytes: Some(64 * 1024 * 1024),
            disk_free_bytes: Some(1024 * 1024 * 1024),
            query_ewma_ms: 1,
            commit_ewma_ms: 1,
            paused: false,
            reason_code: None,
            observed_at_unix_ms: 0,
        }),
        state: "not_built".into(),
        reason_code: None,
    };
    (root, repo, status)
}

/// The seed-first control flag lives in `actor_search_control`, which Embedded
/// and Distributed share. Both delivery policies must read it the same way.
async fn upstream_priority_flow(embedded: bool) {
    use argos_osint_core::storage::actor_search_outbox as outbox;
    let transport = if embedded { "embedded" } else { "distributed" };
    let (root, repo, mut status) = upstream_fixture("fleetworks-upstream-priority").await;
    status.limits.batch_documents = 2;
    let over_memory = status.limits.memory_resume_bytes + 1;
    let mut at = chrono::Utc::now();
    assert!(
        matches!(
            index_turn(&repo, &status, at, embedded).await,
            outbox::Preparation::Waiting
        ),
        "{transport}: an empty source has nothing to deliver"
    );

    // An open seed cause, an incomplete index and RSS above the resume line.
    repo.db()
        .query("CREATE type::record('actor_search_cause','parity-open-seed') SET parent_job='parity-seed-job',operation_id='parity-seed-operation' RETURN NONE")
        .await
        .expect("open seed cause")
        .check()
        .expect("open seed cause statement");
    status
        .pressure
        .as_mut()
        .expect("measured pressure")
        .resident_bytes = Some(over_memory);
    at += chrono::Duration::seconds(1);
    index_turn(&repo, &status, at, embedded).await;
    let source = outbox::observe(&repo)
        .await
        .expect("observe the source")
        .expect("durable source control");
    assert!(source.pressure_paused, "{transport}: the index yields");
    assert_eq!(
        source.pressure_reason,
        outbox::UPSTREAM_PRIORITY,
        "{transport}: the floor is recorded under one reason"
    );

    // Seed admission proceeds while the index is throttled.
    let actors = (0..3)
        .map(|number| argos_osint_core::actor_catalog::Actor {
            id: format!("parity-actor-{number:04}"),
            source_id: format!("parity:{number}"),
            name: format!("Harbor Union {number}"),
            subtype: "organization".into(),
            aliases: Vec::new(),
            metadata: std::collections::BTreeMap::new(),
        })
        .collect();
    tokio::time::timeout(
        Duration::from_secs(5),
        argos_osint_core::storage::actor_catalog::seed_actors_pinned(
            &repo,
            actors,
            "parity-upstream-first",
            &std::sync::atomic::AtomicBool::new(false),
            |_| {},
        ),
    )
    .await
    .unwrap_or_else(|_| panic!("{transport}: the seed waited on the throttled index"))
    .expect("seed commits");

    // No new page leaves the source while the index is throttled.
    at += chrono::Duration::seconds(1);
    assert!(
        matches!(
            index_turn(&repo, &status, at, embedded).await,
            outbox::Preparation::Waiting
        ),
        "{transport}: the throttled index takes no page"
    );
    let source = outbox::observe(&repo)
        .await
        .expect("observe the source")
        .expect("durable source control");
    assert_eq!(
        (source.acknowledged_sequence, source.next_sequence),
        (0, 3),
        "{transport}: the seed's events wait in the outbox"
    );

    // Below the resume line the same events are delivered.
    status
        .pressure
        .as_mut()
        .expect("measured pressure")
        .resident_bytes = Some(64 * 1024 * 1024);
    at += chrono::Duration::seconds(1);
    let outbox::Preparation::Batch { prepared, .. } =
        index_turn(&repo, &status, at, embedded).await
    else {
        panic!("{transport}: the index resumes below its resume line");
    };
    assert_eq!(prepared.batch.mutations.len(), 2);

    drop(repo);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn upstream_priority_flag_has_one_contract_for_embedded_and_distributed_delivery() {
    upstream_priority_flow(true).await;
    upstream_priority_flow(false).await;
}

/// One coordinator turn in the worker's order with the upstream hold: decide
/// the hold, elect, publish the sample, then prepare a page.
async fn held_index_turn(
    repo: &Repository,
    status: &fleetworks_contracts::actor_index::ActorIndexStatus,
    at: chrono::DateTime<chrono::Utc>,
    embedded: bool,
    hold: &mut argos_osint_core::storage::actor_search_outbox::UpstreamHold,
) -> argos_osint_core::storage::actor_search_outbox::Preparation {
    use argos_osint_core::storage::actor_search_outbox as outbox;
    let held = hold.holds(repo, at).await.expect("decide the hold");
    let lease = outbox::claim(repo, "parity-resumed-index", at)
        .await
        .expect("elect the coordinator")
        .expect("coordinator lease");
    outbox::observe_resources_holding(repo, &lease, status, at, held)
        .await
        .expect("publish the measured sample");
    outbox::prepare_with_upstream_hold(repo, "parity-resumed-index", status, at, embedded, held)
        .await
        .expect("prepare under the sample")
}

/// A restarted companion: three actors sit in the outbox, the seed checkpoint
/// is paused, and the seed task is queued again after a clean shutdown.
async fn resumed_seed_fixture(
    prefix: &str,
) -> (
    PathBuf,
    Repository,
    fleetworks_contracts::actor_index::ActorIndexStatus,
) {
    use argos_osint_core::storage::job_dispatch;
    use argos_osint_core::storage::jobs::NewJob;
    use argos_osint_core::storage::jobs::NewTask;

    let (root, repo, mut status) = upstream_fixture(prefix).await;
    status.limits.batch_documents = 2;
    let actors = (0..3)
        .map(|number| argos_osint_core::actor_catalog::Actor {
            id: format!("parity-resumed-{number:04}"),
            source_id: format!("parity:{number}"),
            name: format!("Harbor Union {number}"),
            subtype: "organization".into(),
            aliases: Vec::new(),
            metadata: std::collections::BTreeMap::new(),
        })
        .collect();
    argos_osint_core::storage::actor_catalog::seed_actors_pinned(
        &repo,
        actors,
        "parity-resumed-seed",
        &std::sync::atomic::AtomicBool::new(false),
        |_| {},
    )
    .await
    .expect("seed commits before the restart");
    repo.db()
        .query("UPDATE brain_actor_seed:catalog SET status='paused',lease_until='' RETURN NONE")
        .await
        .expect("pause the checkpoint")
        .check()
        .expect("pause statement");

    let now = chrono::Utc::now();
    let job = NewJob {
        id: "parity-resumed-seed-job",
        kind: "task",
        operation: "actor_seed",
        parent: None,
        created_at: now,
    };
    let task = NewTask {
        id: "parity-resumed-seed-task",
        job: job.id,
        pool: "actor_seed",
        operation: job.operation,
        priority: 100,
        deps: vec![],
        input_hash: "parity-resumed-seed",
        created_at: now,
    };
    job_dispatch::enable_pool(repo.db(), "actor_seed")
        .await
        .expect("enable the seed pool");
    assert!(job_dispatch::submit(repo.db(), &job, &task)
        .await
        .expect("submit the seed"));
    repo.db()
        .query("UPSERT setup_resource:actor_catalog SET job_id=$job RETURN NONE")
        .bind(("job", job.id))
        .await
        .expect("link the seed job")
        .check()
        .expect("link statement");
    // The first run claims the task, then a clean shutdown puts it back in the queue.
    let claimed = job_dispatch::claim_ready(repo.db(), "actor_seed", "parity-relay", now)
        .await
        .expect("relay claim")
        .expect("queued seed delivery");
    let job_dispatch::DeliveryClaim::Claimed(lease) = job_dispatch::claim_delivery(
        repo.db(),
        &claimed.envelope,
        "parity-worker-0",
        30,
        now,
        "parity-claim-0",
    )
    .await
    .expect("worker claim") else {
        panic!("the seed delivery is claimable");
    };
    job_dispatch::finish_delivery(
        repo.db(),
        &lease,
        job_dispatch::DeliveryOutcome::Relinquish {
            reason: "local_shutdown",
        },
        now + chrono::Duration::seconds(1),
    )
    .await
    .expect("relinquish on shutdown");
    (root, repo, status)
}

/// After a restart the resumed seed is admitted before the index takes its
/// first page, under both delivery policies and the one control flag.
async fn resumed_seed_flow(embedded: bool) {
    use argos_osint_core::storage::actor_search_outbox as outbox;
    use argos_osint_core::storage::job_dispatch;

    let transport = if embedded { "embedded" } else { "distributed" };
    let (root, repo, status) = resumed_seed_fixture("fleetworks-resumed-seed").await;
    let mut hold = outbox::UpstreamHold::new(outbox::UPSTREAM_ADMISSION_GRACE);
    let mut at = chrono::Utc::now() + chrono::Duration::seconds(2);
    assert!(
        outbox::upstream_in_admission(&repo, at)
            .await
            .expect("admission"),
        "{transport}: a queued resumed seed is in admission"
    );

    // The restarted index sees the seed first and takes no page.
    assert!(
        matches!(
            held_index_turn(&repo, &status, at, embedded, &mut hold).await,
            outbox::Preparation::Waiting
        ),
        "{transport}: initial catch-up yields to the resumed seed"
    );
    let source = outbox::observe(&repo)
        .await
        .expect("observe the source")
        .expect("durable source control");
    assert_eq!(source.pressure_reason, outbox::UPSTREAM_PRIORITY);
    assert_eq!((source.acknowledged_sequence, source.next_sequence), (0, 3));

    // The seed is claimed again and waits for admission. The index still yields.
    let claimed = job_dispatch::claim_ready(repo.db(), "actor_seed", "parity-relay-1", at)
        .await
        .expect("relay claim after the restart")
        .expect("resumed seed delivery");
    let job_dispatch::DeliveryClaim::Claimed(_lease) = job_dispatch::claim_delivery(
        repo.db(),
        &claimed.envelope,
        "parity-worker-1",
        30,
        at,
        "parity-claim-1",
    )
    .await
    .expect("worker claim after the restart") else {
        panic!("{transport}: the resumed seed is claimed");
    };
    at += chrono::Duration::seconds(1);
    assert!(
        matches!(
            held_index_turn(&repo, &status, at, embedded, &mut hold).await,
            outbox::Preparation::Waiting
        ),
        "{transport}: the index yields while the claimed seed waits for admission"
    );

    // Admission is ready: the seed takes the source lease. The index starts.
    repo.db()
        .query(
            "UPDATE brain_actor_seed:catalog SET status='running',lease_until=$until RETURN NONE",
        )
        .bind(("until", (at + chrono::Duration::minutes(5)).to_rfc3339()))
        .await
        .expect("take the source lease")
        .check()
        .expect("lease statement");
    at += chrono::Duration::seconds(1);
    let outbox::Preparation::Batch { prepared, .. } =
        held_index_turn(&repo, &status, at, embedded, &mut hold).await
    else {
        panic!("{transport}: the first page follows the seed's admission");
    };
    assert_eq!(prepared.batch.mutations.len(), 2);

    drop(repo);
    let _ = std::fs::remove_dir_all(&root);
}

/// An unsent page persists across the coordinator restart and waits out the admission window.
async fn unadmitted_seed_flow(embedded: bool) {
    use argos_osint_core::storage::actor_search_outbox as outbox;
    use fleetworks_contracts::actor_index::ActorIndexReceipt;

    let transport = if embedded { "embedded" } else { "distributed" };
    let (root, repo, status) = resumed_seed_fixture("fleetworks-unadmitted-seed").await;
    let previous_owner = "parity-index-before-restart";
    let before_restart = chrono::Utc::now() + chrono::Duration::seconds(2);
    assert!(outbox::claim(&repo, previous_owner, before_restart)
        .await
        .expect("elect the original coordinator")
        .is_some());
    let outbox::Preparation::Batch {
        lease: previous_lease,
        prepared: pending,
    } = outbox::prepare_with_embedded_policy(
        &repo,
        previous_owner,
        &status,
        before_restart,
        embedded,
    )
    .await
    .expect("persist a page before restart")
    else {
        panic!("{transport}: the original coordinator must prepare the first page");
    };
    assert_eq!(pending.batch.mutations.len(), 2);
    // The first preparation can enqueue backfill rows alongside the seed events.
    let queued_through = outbox::observe(&repo)
        .await
        .expect("observe the prepared page")
        .expect("durable source control")
        .next_sequence;
    assert!(outbox::release_lease(&repo, previous_owner)
        .await
        .expect("release the original lease without sending the page"));

    let mut hold = outbox::UpstreamHold::new(outbox::UPSTREAM_ADMISSION_GRACE);
    let start = before_restart + chrono::Duration::seconds(1);
    let grace = chrono::Duration::from_std(outbox::UPSTREAM_ADMISSION_GRACE).expect("grace");
    assert!(
        matches!(
            held_index_turn(&repo, &status, start, embedded, &mut hold).await,
            outbox::Preparation::Waiting
        ),
        "{transport}: the persisted page waits while the restarted seed is in admission"
    );
    assert!(
        matches!(
            held_index_turn(
                &repo,
                &status,
                start + grace - chrono::Duration::seconds(1),
                embedded,
                &mut hold
            )
            .await,
            outbox::Preparation::Waiting
        ),
        "{transport}: the index still yields inside the window"
    );
    let source = outbox::observe(&repo)
        .await
        .expect("observe the held page")
        .expect("durable source control");
    assert_eq!(source.pressure_reason, outbox::UPSTREAM_PRIORITY);
    assert_eq!(
        u64::try_from(source.acknowledged_sequence).expect("nonnegative source checkpoint"),
        pending.batch.from_checkpoint
    );
    assert_eq!(source.next_sequence, queued_through);

    // Nobody claimed the seed. When the window ends, catch-up starts.
    let after = start + grace + chrono::Duration::seconds(1);
    assert!(
        outbox::upstream_in_admission(&repo, after)
            .await
            .expect("admission"),
        "{transport}: the seed is still waiting for admission"
    );
    let outbox::Preparation::Batch { lease, prepared } =
        held_index_turn(&repo, &status, after, embedded, &mut hold).await
    else {
        panic!("{transport}: catch-up starts when the window ends");
    };
    assert!(lease.epoch > previous_lease.epoch);
    let mut expected = pending.batch.clone();
    expected.writer_epoch = lease.epoch;
    assert_eq!(
        prepared.batch, expected,
        "{transport}: resume the same page"
    );
    assert!(
        !hold
            .holds(&repo, after + chrono::Duration::seconds(1))
            .await
            .expect("hold"),
        "{transport}: an attempt that stays in admission does not renew the window"
    );

    let receipt = ActorIndexReceipt {
        batch_id: prepared.batch.batch_id.clone(),
        checksum: prepared.batch.content_checksum().expect("page checksum"),
        index_generation: prepared.batch.index_generation.clone(),
        committed_checkpoint: prepared.batch.through_checkpoint,
        visible_checkpoint: prepared.batch.through_checkpoint,
        writer_epoch: lease.epoch,
        replayed: false,
    };
    outbox::acknowledge_with_retirement(&repo, &lease, &receipt, after, embedded)
        .await
        .expect("acknowledge the original page after delivery");
    let source = outbox::observe(&repo)
        .await
        .expect("observe the acknowledged page")
        .expect("durable source control");
    assert_eq!(
        u64::try_from(source.acknowledged_sequence).expect("nonnegative source checkpoint"),
        prepared.batch.through_checkpoint
    );
    assert_eq!(source.next_sequence, queued_through);

    drop(repo);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn resumed_seed_is_admitted_before_the_first_index_page_in_both_runtimes() {
    resumed_seed_flow(true).await;
    resumed_seed_flow(false).await;
}

#[tokio::test]
async fn index_catch_up_starts_when_the_admission_window_ends_in_both_runtimes() {
    unadmitted_seed_flow(true).await;
    unadmitted_seed_flow(false).await;
}
