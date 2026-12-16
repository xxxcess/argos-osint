#[path = "evidence_audit.rs"]
mod evidence_audit;

use super::*;
use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::AnalysisRow;

pub(super) struct StudioSnapshot {
    pub runs: Vec<AnalysisRun>,
    pub submission: AnalysisRequest,
    pub published: Box<AnalysisExploration>,
    pub evidence: Vec<(AnalysisRequest, AnalysisRow)>,
}

const DELIVERY: &[u8] = include_bytes!("delivery_events.csv.gz");
const SUPPLIERS: &[u8] = include_bytes!("suppliers.csv");
const CHURN: &[u8] = include_bytes!("churn.csv");

pub(super) async fn run(
    client: &Client,
    directory: &Path,
    registration_id: &str,
) -> StudioSnapshot {
    // These tests run in Linux native CI, which provides gzip. Store the original
    // fixture bytes in compressed form to keep the repository fixture small.
    let compressed = directory.join("handoff-delivery.csv.gz");
    tokio::fs::write(&compressed, DELIVERY).await.unwrap();
    let delivery = tokio::process::Command::new("gzip")
        .arg("-dc")
        .arg(compressed)
        .output()
        .await
        .expect("decompress the shipping fixture");
    assert!(delivery.status.success());

    let mut results = Vec::new();
    let mut delivery_attempt = None;
    let mut evidence = Vec::new();
    for (name, csv, count, lens) in [
        (
            "delivery_events",
            delivery.stdout.as_slice(),
            48_000,
            Lens::ChangeInvestigation,
        ),
        ("suppliers", SUPPLIERS, 8, Lens::EntityLinkReview),
        ("churn", CHURN, 1_200, Lens::ModelReadiness),
    ] {
        let path = directory.join(format!("handoff-{name}.csv"));
        tokio::fs::write(&path, csv).await.unwrap();
        let dataset = client
            .upload_analysis_csv(
                tokio::fs::File::open(&path).await.unwrap(),
                format!("Handoff {name}"),
                CsvDelimiter::Comma,
            )
            .await
            .unwrap_or_else(|error| panic!("import {name}: {error:?}"));
        assert_eq!(dataset.row_count, Some(count), "{name} import");
        tokio::fs::remove_file(&path).await.unwrap();
        let mut scope = AnalysisScope::new(dataset.key, dataset.revision);
        let profile = await_dataset_profile(client, &scope).await;
        assert_eq!(profile.rows_profiled, count, "{name} profile");
        assert_eq!(profile.total_rows, Some(count));
        match lens {
            Lens::ChangeInvestigation => {
                // Do not supply a recipe to this first run. Check the packaged
                // policy independently of the explicit computation test below.
                let request = AnalysisRequest::ExplorationStart {
                    scope: scope.clone(),
                    registration_id: registration_id.to_owned(),
                    request_id: "studio-sampled-delivery".to_owned(),
                };
                let AnalysisResponse::Exploration(Some(started)) =
                    client.analysis(request.clone()).await.unwrap()
                else {
                    panic!("expected sampled delivery exploration");
                };
                assert!(started
                    .context
                    .policy_version
                    .starts_with("deep-sets-sample-v1:"));
                assert_eq!(started.run.lens, Lens::ChangeInvestigation);
                assert_eq!(started.context.rows_profiled, count);
                assert!(started.context.selection_reason.contains("256-row sample"));
                let selection = started.context.selection_receipt.as_ref().unwrap();
                assert_eq!(selection.producer, SelectionProducer::NeuralPolicy);
                assert_eq!(selection.model_stage, Some(SelectionStage::Selected));
                assert_eq!(
                    selection.used_model.as_deref(),
                    Some(started.context.policy_version.as_str())
                );
                assert_eq!(
                    selection.model.as_ref().unwrap().loaded,
                    selection.used_model
                );
                let funnel = selection.model_funnel.as_ref().unwrap();
                assert_eq!(funnel.sample_count, 256);
                assert!(funnel.counts.score_calls > 0);
                let checked = await_analysis_with_timeout(
                    client,
                    &started.run.job_id,
                    Duration::from_secs(180),
                )
                .await;
                assert!(checked
                    .receipts
                    .iter()
                    .any(|receipt| receipt.stage == Stage::Verify
                        && receipt.status == StageStatus::Complete
                        && matches!(
                            receipt.verification,
                            Some(VerificationReceipt::Passed { .. })
                        )
                        && receipt.rows_read == count));
                let lookup = AnalysisRequest::ExplorationJob {
                    job_id: checked.job_id.clone(),
                };
                let AnalysisResponse::Exploration(Some(completed)) =
                    client.analysis(lookup).await.unwrap()
                else {
                    panic!("expected the saved sampled delivery exploration");
                };
                assert_eq!(
                    completed.context.selection_receipt,
                    started.context.selection_receipt
                );
                assert_eq!(
                    completed.publication.as_ref().unwrap().job_id,
                    checked.job_id
                );
                delivery_attempt = Some((request, completed));
                scope.fields = ["event_time", "region", "delivery_minutes", "carrier"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
                scope.order_field = Some("event_time".to_owned());
                scope.group_field = Some("region".to_owned());
                scope.target_field = Some("delivery_minutes".to_owned());
            }
            Lens::EntityLinkReview => {
                scope.fields = ["address", "contact_domain", "tax_id"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
            }
            Lens::ModelReadiness => {
                scope.order_field = Some("snapshot_date".to_owned());
                scope.target_field = Some("churn_next_30d".to_owned());
                scope.fields = ["tenure_months", "usage_30d", "cancellation_date"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
            }
            _ => unreachable!(),
        }
        let accepted = analysis_run(
            client,
            AnalysisRequest::Run {
                scope,
                lens,
                mode: RunMode::Continue,
                request_id: format!("studio-handoff-{name}"),
            },
        )
        .await;
        let run =
            await_analysis_with_timeout(client, &accepted.job_id, Duration::from_secs(180)).await;
        for stage in [Stage::Analyze, Stage::Verify, Stage::Publish] {
            assert!(
                run.receipts.iter().any(|receipt| {
                    receipt.stage == stage
                        && receipt.status == StageStatus::Complete
                        && receipt.rows_read == count
                        && receipt.rows_total == Some(count)
                }),
                "{name} {stage:?} coverage: {:?}",
                run.receipts
            );
        }
        let actual_coverage = run
            .receipts
            .iter()
            .find(|receipt| receipt.stage == Stage::Analyze)
            .and_then(|receipt| receipt.coverage)
            .expect("typed scan coverage");
        assert_eq!(actual_coverage.rows_examined, count);
        assert_eq!(actual_coverage.total_rows, Some(count));
        assert_eq!(
            actual_coverage.method,
            if matches!(lens, Lens::ChangeInvestigation) {
                fleetworks_contracts::analysis::CoverageMethod::FullScan
            } else {
                fleetworks_contracts::analysis::CoverageMethod::Window
            }
        );
        assert!(run.findings.iter().all(|finding| finding.id.is_some()));
        match lens {
            Lens::ChangeInvestigation => {
                evidence_audit::delivery(csv, &run);
                let north = run
                    .findings
                    .iter()
                    .filter_map(|finding| finding.chart.as_ref())
                    .find(|chart| chart.x_label.as_deref() == Some("region"))
                    .expect("region comparison")
                    .marks
                    .iter()
                    .find(|mark| mark.label == "North" && mark.comparison.is_some())
                    .expect("North comparison across two weeks");
                assert_eq!(
                    north
                        .comparison
                        .as_ref()
                        .and_then(serde_json::Number::as_f64),
                    Some(54.0)
                );
                assert_eq!(north.value.as_f64(), Some(72.0));
                assert_eq!(north.count, Some(12_000));
                for id in &north.evidence {
                    let request = AnalysisRequest::Evidence {
                        scope: run.scope.clone(),
                        row_id: id.clone(),
                    };
                    let AnalysisResponse::Evidence(row) =
                        client.analysis(request.clone()).await.unwrap()
                    else {
                        panic!("expected stored North row");
                    };
                    assert_eq!(row.values[2].as_deref(), Some("North"));
                    evidence.push((request, row));
                }
                assert_eq!(north.evidence.len(), 2);
                let carriers = run
                    .findings
                    .iter()
                    .find(|finding| finding.title == "Change in mean delivery_minutes within North")
                    .expect("carrier breakdown of the North change");
                assert_eq!(
                    carriers
                        .chart
                        .as_ref()
                        .and_then(|chart| chart.x_label.as_deref()),
                    Some("carrier")
                );
                let Some(FindingData::Table { rows, .. }) = &carriers.data else {
                    panic!("expected typed carrier contributions");
                };
                for (carrier, before, after, contribution) in
                    [("A", 50.0, 60.0, 5.0), ("B", 58.0, 84.0, 13.0)]
                {
                    let row = rows
                        .iter()
                        .find(|row| row[0] == carrier)
                        .expect("carrier row");
                    let metric = |column: usize| row[column].parse::<f64>().unwrap();
                    assert_eq!(
                        (metric(1), metric(2), metric(7)),
                        (before, after, contribution)
                    );
                }
            }
            Lens::EntityLinkReview => {
                evidence_audit::suppliers(client, csv, &run).await;
                let candidates: Vec<_> = run
                    .findings
                    .iter()
                    .filter(|finding| {
                        finding.stage == Stage::Analyze
                            && matches!(finding.data, Some(FindingData::Graph { .. }))
                    })
                    .collect();
                assert!(!candidates.is_empty());
                assert!(candidates
                    .iter()
                    .all(|finding| finding.verification != Verification::Verified));
                let mut north_pier_ids = BTreeSet::new();
                for candidate in candidates {
                    for id in &candidate.evidence {
                        let AnalysisResponse::Evidence(row) = client
                            .analysis(AnalysisRequest::Evidence {
                                scope: run.scope.clone(),
                                row_id: id.clone(),
                            })
                            .await
                            .unwrap()
                        else {
                            panic!("expected stored supplier row");
                        };
                        if row.values[4].as_deref() == Some("pier.example") {
                            north_pier_ids.insert(row.values[3].clone().unwrap());
                        }
                    }
                }
                assert_eq!(
                    north_pier_ids,
                    BTreeSet::from(["T-101".to_owned(), "T-208".to_owned()])
                );
            }
            Lens::ModelReadiness => {
                evidence_audit::churn(csv, &run);
                let finding = run
                    .findings
                    .iter()
                    .find(|finding| {
                        finding.stage == Stage::Analyze
                            && finding.title == "Features unavailable at prediction time"
                    })
                    .expect("detect cancellation_date after the prediction snapshot");
                let Some(FindingData::Table { rows, .. }) = &finding.data else {
                    panic!("expected typed leakage evidence");
                };
                let counts = |label: &str| {
                    let row = rows
                        .iter()
                        .find(|row| row[0] == "cancellation_date" && row[1] == label)
                        .expect("per-label feature availability");
                    (
                        row[2].parse::<u64>().unwrap(),
                        row[3].parse::<u64>().unwrap(),
                    )
                };
                assert_eq!(counts("1"), (240, 240));
                assert_eq!(counts("0"), (0, 960));
                assert_eq!(counts("All scanned rows"), (240, 1_200));
                assert!(run.findings.iter().any(|finding| {
                    finding.title == "Evaluation eligibility"
                        && finding.verification == Verification::Unsupported
                }));
            }
            _ => unreachable!(),
        }
        verify_analysis_latest(client, &run).await;
        eprintln!("Dataset Studio regression passed: {name} · {count} stored rows");
        results.push(run);
    }
    results.push(Box::pin(opaque_link_review(client, directory, registration_id)).await);
    let (submission, published) = delivery_attempt.expect("completed sampled delivery");
    StudioSnapshot {
        runs: results,
        submission,
        published,
        evidence,
    }
}

async fn opaque_link_review(
    client: &Client,
    directory: &Path,
    registration_id: &str,
) -> AnalysisRun {
    use std::fmt::Write;
    let path = directory.join("opaque-links.csv");
    let mut csv = String::from("a,b,c,d,e\n");
    for i in 0..384 {
        writeln!(csv, "{i},G{},{}.25,E{},C{}", i % 3, i % 13, i / 3, i / 3).unwrap();
    }
    tokio::fs::write(&path, csv).await.unwrap();
    let dataset = client
        .upload_analysis_csv(
            tokio::fs::File::open(&path).await.unwrap(),
            "Opaque fields".into(),
            CsvDelimiter::Comma,
        )
        .await
        .unwrap();
    tokio::fs::remove_file(&path).await.unwrap();
    let scope = AnalysisScope::new(dataset.key, dataset.revision);
    let profile = await_dataset_profile(client, &scope).await;
    let link = profile
        .products
        .iter()
        .find(|p| p.lens == Lens::EntityLinkReview)
        .unwrap();
    assert_eq!(link.fields, ["d", "e"]);
    let request = AnalysisRequest::ExplorationStart {
        scope,
        registration_id: registration_id.to_owned(),
        request_id: "studio-opaque-links".to_owned(),
    };
    let AnalysisResponse::Exploration(Some(started)) = client.analysis(request).await.unwrap()
    else {
        panic!("no exploration for opaque identifiers")
    };
    assert!(started
        .context
        .policy_version
        .starts_with("deep-sets-sample-v1:"));
    let run =
        await_analysis_with_timeout(client, &started.run.job_id, Duration::from_secs(180)).await;
    assert_eq!(run.lens, Lens::EntityLinkReview);
    assert_eq!(run.scope.fields, link.fields);
    assert!(run
        .receipts
        .iter()
        .any(|r| r.stage == Stage::Verify && r.status == StageStatus::Complete));
    assert!(run.findings.iter().any(|f| {
        f.title == "Highest-ranked candidate"
            && f.verification == Verification::Inferred
            && f.evidence.len() == 2
    }));
    verify_analysis_latest(client, &run).await;
    eprintln!("Dataset Studio opaque link review passed with 384 rows");
    run
}
