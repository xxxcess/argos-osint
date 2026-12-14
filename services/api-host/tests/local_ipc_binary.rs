#![cfg(feature = "embedded")]

use std::fmt::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use fleetworks_contracts::analysis::AnalysisCoverage;
use fleetworks_contracts::analysis::AnalysisRequest;
use fleetworks_contracts::analysis::AnalysisResponse;
use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::CoverageMethod;
use fleetworks_contracts::analysis::CsvDelimiter;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ProductStatus;
use fleetworks_contracts::analysis::RunMode;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::capabilities::Capabilities;
use fleetworks_contracts::connect::RegistrationEnsureRequest;
use fleetworks_contracts::connect::RegistrationReceipt;
use fleetworks_contracts::connect::REGISTRATION_ENSURE_PATH;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::ipc::{IpcOperation, LocalIpcClient};
use fleetworks_contracts::Client;
use fleetworks_contracts::Jobs;
use fleetworks_contracts::JOBS_PATH;
use tokio::process::Command;

const BINARY: &str = env!("CARGO_BIN_EXE_argos-api-host");
const REGISTRATION_CONTEXT_PATH: &str = "/api/v1/connect/registrations/context";

#[derive(serde::Deserialize)]
struct RegistrationContextBody {
    context: RegisteredContext,
}

#[test]
fn built_api_host_shows_role_help() {
    let output = std::process::Command::new(BINARY)
        .arg("--help")
        .output()
        .expect("run the built service host with --help");
    assert!(output.status.success(), "service help failed: {output:?}");
    let help = std::str::from_utf8(&output.stdout).expect("UTF-8 service help");
    assert!(help.contains("--role <ROLE>"), "{help}");
    assert!(help.contains("bootstrap:"), "{help}");
    assert!(help.contains("--state-dir <STATE_DIR>"), "{help}");
    assert!(help.contains("--ipc-fd <LOCAL_IPC_FD>"), "{help}");
}

#[tokio::test]
async fn built_local_ipc_binary_advertises_valid_contract_survives_restart_and_releases_lock_on_drop(
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let state_dir = dir.path().canonicalize().expect("canonical").join("state");
    std::fs::create_dir_all(&state_dir).expect("create state_dir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700))
            .expect("chmod state_dir 700");
    }

    // Session 1: boot real binary, validate HelloAck capabilities against production native
    // contract and transport-neutral Client endpoints, then shut down cleanly.
    let mut cmd1 = Command::new(BINARY);
    cmd1.args(["--role", "local-ipc", "--state-dir"])
        .arg(&state_dir);
    let ipc1 = LocalIpcClient::spawn_command(cmd1, "fleetworks-desktop-test", "0.2.1")
        .await
        .expect("spawn session 1 local-ipc binary");
    let hello_caps1 = ipc1
        .capabilities()
        .expect("HelloAck must include capabilities")
        .clone();
    hello_caps1
        .require_native_contract()
        .expect("HelloAck capabilities must satisfy production native contract");
    let deployment_id = hello_caps1
        .deployment_id
        .clone()
        .expect("non-empty deployment_id");
    let config_epoch = hello_caps1
        .configuration_epoch
        .clone()
        .expect("non-empty configuration_epoch");

    let client1 = Client::from_local_ipc(std::sync::Arc::new(ipc1.clone()));
    assert_eq!(client1.capabilities(), Some(&hello_caps1));
    let fetched_caps1: Capabilities = ipc1
        .request_json(None, IpcOperation::Capabilities)
        .await
        .expect("capabilities RPC over local IPC");
    fetched_caps1
        .require_native_contract()
        .expect("RPC capabilities satisfy native contract");
    assert_eq!(
        fetched_caps1.deployment_id.as_deref(),
        Some(deployment_id.as_str())
    );
    assert_eq!(
        fetched_caps1.configuration_epoch.as_deref(),
        Some(config_epoch.as_str())
    );

    let ack = ipc1.shutdown("restart_test").await.expect("shutdown 1");
    assert!(ack.checkpointed);
    drop(client1);
    drop(ipc1);

    // Session 2: immediately reopen on the exact same --state-dir, assert stable deployment_id
    // and lock availability right after shutdown, then drop without calling shutdown().
    let mut cmd2 = Command::new(BINARY);
    cmd2.args(["--role", "local-ipc", "--state-dir"])
        .arg(&state_dir);
    let ipc2 = LocalIpcClient::spawn_command(cmd2, "fleetworks-desktop-test", "0.2.1")
        .await
        .expect("reopen session 2 on same state_dir after shutdown");
    let hello_caps2 = ipc2
        .capabilities()
        .expect("HelloAck 2 capabilities")
        .clone();
    hello_caps2
        .require_native_contract()
        .expect("HelloAck 2 capabilities satisfy native contract");
    assert_eq!(
        hello_caps2.deployment_id.as_deref(),
        Some(deployment_id.as_str())
    );
    assert_eq!(
        hello_caps2.configuration_epoch.as_deref(),
        Some(config_epoch.as_str())
    );
    drop(ipc2);

    // Session 3: immediately reopen after dropping last LocalIpcClient without shutdown();
    // broken Arc cycle + child kill/reap must have already released state.lock / RocksDB LOCK.
    let mut cmd3 = Command::new(BINARY);
    cmd3.args(["--role", "local-ipc", "--state-dir"])
        .arg(&state_dir);
    let ipc3 = LocalIpcClient::spawn_command(cmd3, "fleetworks-desktop-test", "0.2.1")
        .await
        .expect("reopen session 3 immediately after last LocalIpcClient drop");
    let hello_caps3 = ipc3
        .capabilities()
        .expect("HelloAck 3 capabilities")
        .clone();
    hello_caps3
        .require_native_contract()
        .expect("HelloAck 3 capabilities satisfy native contract");
    assert_eq!(
        hello_caps3.deployment_id.as_deref(),
        Some(deployment_id.as_str())
    );
    let _ = ipc3.shutdown("binary_test_done").await;
}

#[tokio::test]
async fn dataset_visual_products_publish_and_reopen_after_restart() {
    let home = tempfile::tempdir().expect("isolated Embedded test home");
    let state_dir = home.path().join("state");
    let start = || async {
        let mut command = Command::new(BINARY);
        command
            .args(["--role", "local-ipc", "--state-dir"])
            .arg(&state_dir);
        let ipc = LocalIpcClient::spawn_command(command, "dataset-visuals-test", "1.0.0")
            .await
            .expect("start the Embedded companion");
        Arc::new(ipc)
    };
    let mut ipc = start().await;
    let base = Client::from_local_ipc(Arc::clone(&ipc));
    let receipt: RegistrationReceipt = base
        .post(
            REGISTRATION_ENSURE_PATH,
            &RegistrationEnsureRequest::new(
                "register-visual-fixture".to_owned(),
                None,
                "visual-fixture-installation".to_owned(),
            ),
        )
        .await
        .expect("register the new workstation");
    let registration: RegistrationContextBody = base
        .post(
            REGISTRATION_CONTEXT_PATH,
            &serde_json::json!({
                "registration_id": receipt.registration_id,
                "expected_revision": receipt.revision,
            }),
        )
        .await
        .expect("read the workstation context");
    let attach = |ipc| {
        Client::from_local_ipc(ipc)
            .with_registered_context(&registration.context)
            .expect("bind workstation scope")
    };
    let mut client = attach(Arc::clone(&ipc));
    drop(base);
    let AnalysisResponse::Datasets(datasets) = client
        .analysis(AnalysisRequest::List)
        .await
        .expect("list stored datasets")
    else {
        panic!("expected the clean dataset catalog");
    };
    assert!(datasets
        .iter()
        .all(|dataset| !matches!(dataset.key, DatasetKey::Csv { .. })));

    let source = home.path().join("delivery.csv");
    let dataset_scope = import_visual_fixture(&client, &source, 72).await;
    let profile = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let AnalysisResponse::Profile(profile) = client
                .analysis(AnalysisRequest::Profile {
                    scope: dataset_scope.clone(),
                })
                .await
                .expect("read the stored profile")
            else {
                panic!("expected a dataset profile");
            };
            match profile.status {
                RunStatus::Completed => return profile,
                RunStatus::Queued | RunStatus::Running => {
                    tokio::time::sleep(Duration::from_millis(100)).await
                }
                _ => panic!("profiling stopped: {:?}", profile.failure_reason),
            }
        }
    })
    .await
    .expect("complete the profile");
    assert_eq!(profile.rows_profiled, 4_800);

    let mut saved = Vec::new();
    for (lens, status, shape, label, count, earlier) in [
        (
            Lens::Pulse,
            ProductStatus::Recommended,
            ChartKind::Line,
            "2026-08-24",
            400,
            None,
        ),
        (
            Lens::ChangeInvestigation,
            ProductStatus::Available,
            ChartKind::Paired,
            "All eligible groups",
            800,
            Some(54.0),
        ),
    ] {
        let product = profile
            .products
            .iter()
            .find(|product| product.lens == lens)
            .expect("suggested product");
        assert_eq!(product.status, status);
        let mut scope = dataset_scope.clone();
        scope.fields.clone_from(&product.fields);
        scope.group_field.clone_from(&product.group_field);
        scope.order_field.clone_from(&product.order_field);
        scope.target_field.clone_from(&product.measure_field);
        let request = AnalysisRequest::Run {
            scope,
            lens,
            mode: RunMode::Continue,
            request_id: format!("visual-fixture-{}", lens.id()),
        };
        let accepted = visual_job(&client, request.clone()).await;
        if lens == Lens::ChangeInvestigation {
            // Reconnect after admission and before waiting for any product.
            assert!(
                ipc.shutdown("visual-submit-reconnect")
                    .await
                    .expect("checkpoint the admitted job")
                    .checkpointed
            );
            drop(client);
            drop(ipc);
            ipc = start().await;
            client = attach(Arc::clone(&ipc));
            let replayed = visual_job(&client, request).await;
            assert_eq!(
                replayed.job_id, accepted.job_id,
                "replay must reuse admission"
            );
        }
        let run = await_visual_job(&client, &accepted.job_id).await;
        for stage in [Stage::Analyze, Stage::Verify, Stage::Publish] {
            assert!(run.receipts.iter().any(|receipt| receipt.stage == stage
                && receipt.status == StageStatus::Complete
                && receipt.rows_read == 4_800));
        }
        if lens == Lens::ChangeInvestigation {
            assert!(run
                .receipts
                .iter()
                .any(|receipt| receipt.stage == Stage::Analyze
                    && receipt.coverage
                        == Some(AnalysisCoverage::new(
                            CoverageMethod::FullScan,
                            4_800,
                            Some(4_800),
                        ))));
        }
        let mark = visual_mark(&run, shape, label);
        assert_eq!(mark.value.as_f64(), Some(72.0));
        assert_eq!(
            mark.comparison
                .as_ref()
                .and_then(serde_json::Number::as_f64),
            earlier
        );
        assert_eq!(mark.count, Some(count));
        let mut evidence = Vec::new();
        for row_id in &mark.evidence {
            evidence.push(visual_evidence(&client, &run.scope, row_id).await);
        }
        assert!(evidence
            .iter()
            .any(|row| row.values[0].as_deref() == Some("2026-08-24")));
        assert_eq!(run.scope.revision, dataset_scope.revision);
        saved.push((run, evidence));
    }

    assert!(
        ipc.shutdown("visual-profile-restart")
            .await
            .expect("checkpoint before restart")
            .checkpointed
    );
    drop(client);
    drop(ipc);
    let restarted = start().await;
    let client = attach(Arc::clone(&restarted));
    let AnalysisResponse::Profile(reopened) = client
        .analysis(AnalysisRequest::Profile {
            scope: dataset_scope,
        })
        .await
        .expect("list ready products after restart")
    else {
        panic!("expected persisted profile");
    };
    let jobs: Jobs = client
        .get_with_query(JOBS_PATH, &[("operation", "dataset_analysis")])
        .await
        .expect("read the workstation's analysis jobs");
    assert_eq!(
        jobs.rows.len(),
        saved.len(),
        "retry must not enqueue another analysis"
    );
    for (run, evidence) in &saved {
        assert!(jobs.rows.iter().any(|job| job.id == run.job_id));
        assert!(reopened
            .published
            .iter()
            .any(|product| product.lens == run.lens && product.job_id == run.job_id));
        verify_visual_publication(&client, run).await;
        for row in evidence {
            assert_eq!(visual_evidence(&client, &run.scope, &row.id).await, *row);
        }
    }

    // Imports are content-addressed. A changed file with the same name is a
    // distinct source, and cannot replace an existing product or its evidence.
    let (original, original_evidence) = saved
        .iter()
        .find(|(run, _)| run.lens == Lens::ChangeInvestigation)
        .expect("original change investigation");
    let revised = import_visual_fixture(&client, &source, 82).await;
    assert_ne!(revised.dataset, original.scope.dataset);
    assert_ne!(revised.revision, original.scope.revision);
    let mut scope = original.scope.clone();
    scope.dataset = revised.dataset;
    scope.revision = revised.revision;
    let accepted = visual_job(
        &client,
        AnalysisRequest::Run {
            scope,
            lens: original.lens,
            mode: RunMode::Continue,
            request_id: "visual-fixture-revised".to_owned(),
        },
    )
    .await;
    let revised_run = await_visual_job(&client, &accepted.job_id).await;
    let revised_mark = visual_mark(&revised_run, ChartKind::Paired, "All eligible groups");
    assert_eq!(revised_mark.value.as_f64(), Some(82.0));
    verify_visual_publication(&client, &revised_run).await;
    verify_visual_publication(&client, original).await;
    for row in original_evidence {
        assert_eq!(
            visual_evidence(&client, &original.scope, &row.id).await,
            *row
        );
    }

    assert!(
        restarted
            .shutdown("visual-profile-verified")
            .await
            .expect("checkpoint after verification")
            .checkpointed
    );
}

async fn import_visual_fixture(client: &Client, source: &Path, final_mean: u64) -> AnalysisScope {
    let mut csv = String::from("event_time,carrier,shipment_id,delivery_minutes\n");
    let weeks = [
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
    ];
    for (week, date) in weeks.into_iter().enumerate() {
        for row in 0..400 {
            let carrier = row % 4;
            let minutes = if week == 11 { final_mean } else { 54 };
            writeln!(
                csv,
                "{date},carrier-{carrier},shipment-{week}-{row},{minutes}"
            )
            .expect("write synthetic row");
        }
    }
    tokio::fs::write(source, csv)
        .await
        .expect("write synthetic dataset");
    let dataset = client
        .upload_analysis_csv(
            tokio::fs::File::open(source).await.expect("open dataset"),
            "delivery.csv".to_owned(),
            CsvDelimiter::Comma,
        )
        .await
        .expect("ingest into the isolated workstation");
    assert_eq!(dataset.row_count, Some(4_800));
    tokio::fs::remove_file(source)
        .await
        .expect("remove the uploaded file after ingestion");
    AnalysisScope::new(dataset.key, dataset.revision)
}

fn visual_mark<'run>(run: &'run AnalysisRun, shape: ChartKind, label: &str) -> &'run ChartMark {
    run.findings
        .iter()
        .filter(|finding| finding.stage == Stage::Analyze)
        .filter_map(|finding| finding.chart.as_ref())
        .filter(|chart| chart.kind == shape)
        .flat_map(|chart| &chart.marks)
        .find(|mark| mark.label == label)
        .expect("published chart mark past the old analysis window")
}

async fn visual_evidence(client: &Client, scope: &AnalysisScope, row_id: &str) -> AnalysisRow {
    let AnalysisResponse::Evidence(row) = client
        .analysis(AnalysisRequest::Evidence {
            scope: scope.clone(),
            row_id: row_id.to_owned(),
        })
        .await
        .expect("read the mark's stored source evidence")
    else {
        panic!("expected a stored evidence record");
    };
    row
}

async fn verify_visual_publication(client: &Client, run: &AnalysisRun) {
    assert_eq!(
        client
            .analysis(AnalysisRequest::Latest {
                scope: run.scope.clone(),
                lens: run.lens,
            })
            .await
            .expect("reopen publication"),
        AnalysisResponse::Latest(Some(run.clone()))
    );
}

async fn await_visual_job(client: &Client, job_id: &str) -> AnalysisRun {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let snapshot = visual_job(
                client,
                AnalysisRequest::Status {
                    job_id: job_id.to_owned(),
                },
            )
            .await;
            match snapshot.status {
                RunStatus::Completed => return snapshot,
                RunStatus::Queued | RunStatus::Running => {
                    tokio::time::sleep(Duration::from_millis(100)).await
                }
                _ => panic!("product failed: {:?}", snapshot.receipts),
            }
        }
    })
    .await
    .expect("publish the product")
}

async fn visual_job(client: &Client, request: AnalysisRequest) -> AnalysisRun {
    let AnalysisResponse::Run(run) = client.analysis(request).await.expect("read analysis job")
    else {
        panic!("expected an analysis run");
    };
    run
}
