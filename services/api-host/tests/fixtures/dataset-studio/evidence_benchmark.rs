//! EVD-4 measurement through the registered Embedded companion over local IPC.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::BufWriter;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use fleetworks_contracts::analysis::AnalysisRequest;
use fleetworks_contracts::analysis::AnalysisResponse;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::CsvDelimiter;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::RunMode;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::ipc::LocalIpcClient;
use fleetworks_contracts::Client;
use fleetworks_contracts::ClientError;

use super::analysis_run;
use super::await_analysis_with_timeout;
use super::register_analysis_workstation;
use super::spawn_local_ipc_command;
use super::verify_analysis_latest;

const BASELINE: &str = "1ad266162ed77597ac8ef3e1fa0a1ba170afb47c";
const WORKLOAD: &str = "embedded-csv-spectrum-48k-x2-50-refs-v1";
const DATASETS: usize = 2;
const ROWS: u64 = 48_000;
const BUCKET_FIELDS: usize = 10;
const RARE_VALUES: usize = 5;
const REFERENCES_PER_DATASET: usize = BUCKET_FIELDS * RARE_VALUES;
const REFERENCE_STRIDE: u64 = ROWS / (REFERENCES_PER_DATASET as u64 + 1);

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Report {
    workload: String,
    source_revision: String,
    target: String,
    rows_per_dataset: u64,
    restarts: usize,
    samples: Vec<Sample>,
    p95_ns: u64,
    baseline_p95_ns: Option<u64>,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    dataset: usize,
    row: u64,
    elapsed_ns: u64,
}

fn reference_rows() -> impl Iterator<Item = u64> {
    (1..=REFERENCES_PER_DATASET as u64).map(|slot| slot * REFERENCE_STRIDE)
}

fn fields() -> Vec<String> {
    ["sample_id".to_owned(), "measurement".to_owned()]
        .into_iter()
        .chain((0..BUCKET_FIELDS).map(|field| format!("bucket_{field}")))
        .collect()
}

fn fixture_values(dataset: usize, row: u64) -> Vec<String> {
    let mut values = vec![
        format!("source-{dataset}-{row:06}"),
        (row % 997).to_string(),
    ];
    let mut buckets = vec!["common".to_owned(); BUCKET_FIELDS];
    let slot = row / REFERENCE_STRIDE;
    if row.is_multiple_of(REFERENCE_STRIDE) && (1..=REFERENCES_PER_DATASET as u64).contains(&slot) {
        let index = (slot - 1) as usize;
        buckets[index / RARE_VALUES] = format!("rare-{}", index % RARE_VALUES);
    }
    values.extend(buckets);
    values
}

fn write_fixture(path: &Path, dataset: usize) {
    let mut output = BufWriter::new(File::create(path).expect("create isolated EVD-4 fixture"));
    writeln!(output, "{}", fields().join(",")).unwrap();
    for row in 1..=ROWS {
        writeln!(output, "{}", fixture_values(dataset, row).join(",")).unwrap();
    }
    output.flush().expect("flush EVD-4 fixture");
}

fn evidence_request(run: &AnalysisRun, row: u64) -> AnalysisRequest {
    AnalysisRequest::Evidence {
        scope: run.scope.clone(),
        row_id: row.to_string(),
    }
}

fn verify_saved_references(run: &AnalysisRun) {
    let saved: BTreeSet<_> = run
        .findings
        .iter()
        .filter(|finding| finding.stage == Stage::Extract)
        .flat_map(|finding| finding.collected_evidence_ids())
        .collect();
    for row in reference_rows() {
        assert!(
            saved.contains(&row.to_string()),
            "published distribution lacks pinned evidence row {row}"
        );
    }
}

fn p95_ns(samples: &[Sample]) -> u64 {
    let expected: Vec<_> = reference_rows()
        .flat_map(|row| (0..DATASETS).map(move |dataset| (dataset, row)))
        .collect();
    assert!(samples
        .iter()
        .map(|sample| (sample.dataset, sample.row))
        .eq(expected));
    assert!(samples.iter().all(|sample| sample.elapsed_ns > 0));
    let mut sorted: Vec<_> = samples.iter().map(|sample| sample.elapsed_ns).collect();
    sorted.sort_unstable();
    sorted[(95 * sorted.len()).div_ceil(100) - 1]
}

#[tokio::test]
#[ignore = "EVD-4 benchmark imports two 48k-row files and restarts a real companion"]
async fn saved_evidence_open_benchmark() {
    let revision = std::env::var("FLEETWORKS_EVD4_REVISION").expect("set the measured full SHA");
    assert!(
        revision.len() == 40
            && revision
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
        "FLEETWORKS_EVD4_REVISION must be a full lower-case Git SHA"
    );
    let target = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let baseline_p95_ns = if revision == BASELINE {
        assert!(std::env::var_os("FLEETWORKS_EVD4_BASELINE_JSON").is_none());
        None
    } else {
        let path = std::env::var_os("FLEETWORKS_EVD4_BASELINE_JSON")
            .expect("candidate runs require the pinned Nightly report");
        let baseline: Report = serde_json::from_reader(File::open(path).expect("open baseline"))
            .expect("read EVD-4 baseline report");
        assert_eq!(baseline.workload, WORKLOAD);
        assert_eq!(baseline.source_revision, BASELINE);
        assert_eq!(baseline.target, target);
        assert_eq!(baseline.rows_per_dataset, ROWS);
        assert_eq!(baseline.restarts, 1);
        assert_eq!(baseline.p95_ns, p95_ns(&baseline.samples));
        assert!(baseline.baseline_p95_ns.is_none());
        Some(baseline.p95_ns)
    };

    let home = tempfile::Builder::new().prefix("evd4-").tempdir().unwrap();
    let state = home.path().join("state");
    let fixture = home.path().join("fixture.csv");
    let start = || async {
        Arc::new(
            LocalIpcClient::spawn_command(
                spawn_local_ipc_command(&state),
                "evd4-evidence-open",
                "1.0.0",
            )
            .await
            .expect("start Embedded analysis companion"),
        )
    };
    let ipc = start().await;
    let base = Client::from_local_ipc(Arc::clone(&ipc));
    let registration =
        register_analysis_workstation(&base, "evd4-owner", "install-evd4-owner-0001").await;
    let client = base.with_registered_context(&registration).unwrap();
    let mut saved = Vec::with_capacity(DATASETS);
    for index in 0..DATASETS {
        write_fixture(&fixture, index);
        let dataset = client
            .upload_analysis_csv(
                tokio::fs::File::open(&fixture).await.unwrap(),
                format!("EVD-4 fixture {index}"),
                CsvDelimiter::Comma,
            )
            .await
            .expect("import generated fixture through Embedded IPC");
        tokio::fs::remove_file(&fixture).await.unwrap();
        assert_eq!(dataset.fields, fields());
        assert_eq!(dataset.row_count, Some(ROWS));
        let scope = AnalysisScope::new(dataset.key, dataset.revision);
        let accepted = analysis_run(
            &client,
            AnalysisRequest::Run {
                scope: scope.clone(),
                lens: Lens::Spectrum,
                mode: RunMode::Continue,
                request_id: format!("evd4-publish-{index}"),
            },
        )
        .await;
        let run =
            await_analysis_with_timeout(&client, &accepted.job_id, Duration::from_secs(300)).await;
        assert_eq!(run.scope, scope);
        for stage in [Stage::Extract, Stage::Verify, Stage::Publish] {
            assert!(run.receipts.iter().any(|receipt| {
                receipt.stage == stage
                    && receipt.status == StageStatus::Complete
                    && receipt.rows_read == ROWS
                    && receipt.rows_total == Some(ROWS)
            }));
        }
        verify_analysis_latest(&client, &run).await;
        verify_saved_references(&run);
        saved.push(run);
    }
    assert_ne!(saved[0].scope.dataset, saved[1].scope.dataset);
    assert_ne!(saved[0].scope.revision, saved[1].scope.revision);
    let instance = ipc.ready_snapshot().unwrap().instance_id.clone();
    drop(client);
    drop(base);
    assert!(ipc.shutdown("evd4-restart").await.unwrap().checkpointed);

    let ipc = start().await;
    assert_ne!(instance, ipc.ready_snapshot().unwrap().instance_id);
    let base = Client::from_local_ipc(Arc::clone(&ipc));
    let client = base.with_registered_context(&registration).unwrap();
    for run in &saved {
        verify_analysis_latest(&client, run).await;
    }
    let mut samples = Vec::with_capacity(DATASETS * REFERENCES_PER_DATASET);
    for row_number in reference_rows() {
        for (dataset, run) in saved.iter().enumerate() {
            let request = evidence_request(run, row_number);
            let start = Instant::now();
            let response = client.analysis(request).await;
            let elapsed_ns = u64::try_from(start.elapsed().as_nanos()).unwrap();
            let AnalysisResponse::Evidence(row) = response.expect("open saved source reference")
            else {
                panic!("saved reference unavailable for dataset {dataset}, row {row_number}");
            };
            assert_eq!(row.id, row_number.to_string(), "dataset {dataset}");
            let expected: Vec<_> = fixture_values(dataset, row_number)
                .into_iter()
                .map(Some)
                .collect();
            assert_eq!(row.values, expected, "dataset {dataset}, row {row_number}");
            samples.push(Sample {
                dataset,
                row: row_number,
                elapsed_ns,
            });
        }
    }

    let other_registration =
        register_analysis_workstation(&base, "evd4-other", "install-evd4-other-0002").await;
    let other = base.with_registered_context(&other_registration).unwrap();
    for run in &saved {
        let row = reference_rows().next().unwrap();
        assert!(matches!(
            other.analysis(evidence_request(run, row)).await,
            Err(ClientError::Status(401 | 403 | 404))
        ));
    }
    drop(other);
    drop(client);
    drop(base);
    assert!(ipc.shutdown("evd4-verified").await.unwrap().checkpointed);

    let p95_ns = p95_ns(&samples);
    let report = Report {
        workload: WORKLOAD.to_owned(),
        source_revision: revision,
        target,
        rows_per_dataset: ROWS,
        restarts: 1,
        samples,
        p95_ns,
        baseline_p95_ns,
    };
    println!("EVD-4 {}", serde_json::to_string(&report).unwrap());
    if let Some(baseline) = baseline_p95_ns {
        assert!(
            u128::from(p95_ns) * 100 <= u128::from(baseline) * 110,
            "candidate p95 {p95_ns} ns exceeded 110% of baseline {baseline} ns"
        );
    }
}
