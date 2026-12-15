#![cfg(feature = "embedded")]

#[path = "fixtures/dataset-studio/regression.rs"]
mod studio_regression;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use fleetworks_contracts::analysis::{
    AnalysisRequest, AnalysisResponse, AnalysisRun, AnalysisScope, CsvDelimiter, DatasetProfile,
    FindingData, Lens, RunMode, RunStatus, SelectionProducer, SelectionStage, Stage, StageStatus,
    Verification, VerificationReceipt,
};
use fleetworks_contracts::connect::RegistrationEnsureRequest;
use fleetworks_contracts::connect::RegistrationReceipt;
use fleetworks_contracts::connect::REGISTRATION_ENSURE_PATH;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::ipc::LocalIpcClient;
use fleetworks_contracts::Client;
use fleetworks_contracts::ClientError;
use serde_json::json;
use tokio::process::Command;

const REGISTRATION_CONTEXT_PATH: &str = "/api/v1/connect/registrations/context";

#[derive(serde::Deserialize)]
struct RegistrationContextBody {
    context: RegisteredContext,
}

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

async fn analysis_run(client: &Client, request: AnalysisRequest) -> AnalysisRun {
    let AnalysisResponse::Run(run) = client.analysis(request).await.expect("read analysis run")
    else {
        panic!("expected a typed analysis run");
    };
    run
}

async fn await_analysis_with_timeout(
    client: &Client,
    job_id: &str,
    timeout: Duration,
) -> AnalysisRun {
    tokio::time::timeout(timeout, async {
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
    .unwrap_or_else(|_| panic!("analysis job {job_id} did not finish within {timeout:?}"))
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
    tokio::time::timeout(Duration::from_secs(180), async {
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

async fn verify_delivery_recovery(
    base: &Client,
    client: &Client,
    registration: &RegisteredContext,
    snapshot: studio_regression::StudioSnapshot,
) {
    // Recover with only the original request, as if the caller lost the acknowledgement.
    // A newer explicit run has already inspected the same revision.
    let studio_regression::StudioSnapshot {
        runs,
        submission,
        published,
        evidence,
    } = snapshot;
    let job = AnalysisRequest::ExplorationJob {
        job_id: published.run.job_id.clone(),
    };
    let mut stale = submission.clone();
    let AnalysisRequest::ExplorationStart { scope, .. } = &mut stale else {
        panic!("expected the initial delivery submission");
    };
    scope.revision = "other-revision".to_owned();
    assert_eq!(client.analysis(stale).await, Err(ClientError::Status(409)));
    let expected = AnalysisResponse::Exploration(Some(published));
    for request in [submission, job.clone()] {
        assert_eq!(client.analysis(request).await.unwrap(), expected);
    }
    for run in &runs {
        verify_analysis_latest(client, run).await;
    }

    let context = register_analysis_workstation(
        base,
        "dataset-studio-other-registration",
        "install-dataset-studio-other-0002",
    )
    .await;
    assert_ne!(context.workstation_id, registration.workstation_id);
    let other = base.with_registered_context(&context).unwrap();
    assert_eq!(other.analysis(job).await, Err(ClientError::Status(404)));
    assert_eq!(evidence.len(), 2);
    for (request, row) in evidence {
        assert_eq!(
            other.analysis(request.clone()).await,
            Err(ClientError::Status(404))
        );
        assert_eq!(
            client.analysis(request).await.unwrap(),
            AnalysisResponse::Evidence(row)
        );
    }
}

#[tokio::test]
async fn dataset_studio_csv_products_survive_restart() {
    let home = tempfile::tempdir().expect("isolated companion home");
    let data = tempfile::tempdir().expect("isolated fixtures");
    let state_dir = home.path().join("state");
    let start = || async {
        Arc::new(
            LocalIpcClient::spawn_command(
                spawn_local_ipc_command(&state_dir),
                "dataset-studio-regression",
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
        "dataset-studio-fixture-registration",
        "install-dataset-studio-fixture-0001",
    )
    .await;
    let client = base.with_registered_context(&registration).unwrap();
    let snapshot = Box::pin(studio_regression::run(
        &client,
        data.path(),
        &registration.registration_id,
    ))
    .await;
    drop(client);
    drop(base);
    assert!(ipc.shutdown("studio-restart").await.unwrap().checkpointed);

    let restarted = start().await;
    let base = Client::from_local_ipc(Arc::clone(&restarted));
    let client = base.with_registered_context(&registration).unwrap();
    Box::pin(verify_delivery_recovery(
        &base,
        &client,
        &registration,
        snapshot,
    ))
    .await;
    drop(client);
    drop(base);
    assert!(
        restarted
            .shutdown("studio-verified")
            .await
            .unwrap()
            .checkpointed
    );
}
