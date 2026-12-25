#![cfg(feature = "embedded")]

#[path = "fixtures/dataset-studio/evidence_audit.rs"]
mod evidence_audit;
#[path = "fixtures/dataset-studio/evidence_benchmark.rs"]
mod evidence_benchmark;
#[path = "fixtures/dataset-studio/mixed_briefs.rs"]
mod mixed_briefs;
#[path = "fixtures/dataset-studio/regression.rs"]
mod studio_regression;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use argos_osint_core::storage::open::Target;
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::server;
use fleetworks_contracts::analysis::StudioDecoding;
use fleetworks_contracts::analysis::{
    AnalysisRequest, AnalysisResponse, AnalysisRun, AnalysisScope, CsvDelimiter, DatasetKey,
    DatasetProfile, EvidenceUnavailableReason, ExplorationContext, FindingData, FindingProducer,
    FindingRole, Lens, ProductBuildPlan, RunMode, RunStatus, SelectionProducer, SelectionStage,
    Stage, StageStatus, Verification, VerificationReceipt,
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
const REGISTRATION_RETIRE_PATH: &str = "/api/v1/connect/registrations/retire";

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

#[tokio::test]
async fn registered_studio_proposal_mode_switch_uses_a_fresh_profile() {
    use std::fmt::Write;

    async fn recommend(client: &Client, scope: &AnalysisScope) -> Box<ProductBuildPlan> {
        let AnalysisResponse::Recommendation(Some(plan)) = client
            .analysis(AnalysisRequest::Recommend {
                scope: scope.clone(),
            })
            .await
            .unwrap()
        else {
            panic!("expected a recommendation for the completed profile");
        };
        plan
    }

    fn configuration_count(plan: &ProductBuildPlan) -> usize {
        plan.selection_receipt
            .as_ref()
            .unwrap()
            .model_funnel
            .as_ref()
            .unwrap()
            .counts
            .configurations
    }

    let home = tempfile::tempdir().unwrap();
    let state_dir = home.path().join("state");
    let start = |proposals: Option<&str>| {
        let mut command = spawn_local_ipc_command(&state_dir);
        if let Some(limit) = proposals {
            command.args(["--studio-proposals", limit]);
        }
        async move {
            Arc::new(
                LocalIpcClient::spawn_command(command, "studio-proposals", "1.0.0")
                    .await
                    .unwrap(),
            )
        }
    };
    let ipc = start(None).await;
    let base = Client::from_local_ipc(Arc::clone(&ipc));
    let registration = register_analysis_workstation(
        &base,
        "studio-proposal-mode-registration",
        "studio-proposal-mode-installation",
    )
    .await;
    let client = base.with_registered_context(&registration).unwrap();
    let mut csv = String::from("date,site,amount,cost,price,volume\n");
    for row in 0..400 {
        let date = if row < 200 {
            "2026-10-19"
        } else {
            "2026-10-26"
        };
        writeln!(
            csv,
            "{date},site-{},{},{},{},{}",
            row % 3,
            row % 31,
            row % 23,
            row % 17,
            row % 19
        )
        .unwrap();
    }
    let path = home.path().join("proposals.csv");
    tokio::fs::write(&path, csv).await.unwrap();
    let dataset = client
        .upload_analysis_csv(
            tokio::fs::File::open(&path).await.unwrap(),
            "Proposal mode fixture".to_owned(),
            CsvDelimiter::Comma,
        )
        .await
        .unwrap();
    let scope = AnalysisScope::new(dataset.key, dataset.revision);
    let original_profile = await_dataset_profile(&client, &scope).await;
    let original_plan = recommend(&client, &scope).await;
    assert_eq!(configuration_count(&original_plan), 1);
    assert_eq!(original_plan.config.profile_job_id, original_profile.job_id);

    let submission = AnalysisRequest::ExplorationStart {
        scope: scope.clone(),
        request_id: "studio-proposals-original".to_owned(),
        registration_id: registration.registration_id.clone(),
    };
    let AnalysisResponse::Exploration(Some(attempt)) =
        client.analysis(submission.clone()).await.unwrap()
    else {
        panic!("expected a committed exploration");
    };
    await_analysis_with_timeout(&client, &attempt.run.job_id, Duration::from_secs(180)).await;
    let saved = client
        .analysis(AnalysisRequest::ExplorationJob {
            job_id: attempt.run.job_id,
        })
        .await
        .unwrap();
    drop(client);
    drop(base);
    assert!(
        ipc.shutdown("switch-studio-proposals")
            .await
            .unwrap()
            .checkpointed
    );

    let expanded = start(Some("3")).await;
    let base = Client::from_local_ipc(Arc::clone(&expanded));
    let client = base.with_registered_context(&registration).unwrap();
    assert_eq!(client.analysis(submission).await.unwrap(), saved);
    assert_eq!(
        client
            .analysis(AnalysisRequest::Recommend {
                scope: scope.clone()
            })
            .await
            .unwrap(),
        AnalysisResponse::Recommendation(None)
    );
    let expanded_profile = await_dataset_profile(&client, &scope).await;
    assert_ne!(expanded_profile.job_id, original_profile.job_id);
    let expanded_plan = recommend(&client, &scope).await;
    assert_eq!(expanded_plan.config.profile_job_id, expanded_profile.job_id);
    assert_eq!(configuration_count(&expanded_plan), 3);
    assert!(matches!(
        client
            .analysis(AnalysisRequest::ValidateBuild {
                config: original_plan.config
            })
            .await
            .unwrap(),
        AnalysisResponse::BuildInvalid(_)
    ));
    drop(client);
    drop(base);
    assert!(
        expanded
            .shutdown("studio-proposal-mode-verified")
            .await
            .unwrap()
            .checkpointed
    );
}

#[tokio::test]
async fn registered_studio_decoding_switch_reprofiles_the_same_source_revision() {
    fn counts(profile: &DatasetProfile, field: &str) -> (u64, u64, u64) {
        let column = profile
            .columns
            .iter()
            .find(|column| column.name == field)
            .unwrap_or_else(|| panic!("missing profiled field {field}"));
        (column.numeric, column.temporal, column.missing)
    }

    let home = tempfile::tempdir().unwrap();
    let state_dir = home.path().join("state");
    let start = |mode: &str| {
        let mut command = spawn_local_ipc_command(&state_dir);
        command.args(["--studio-decoding", mode]);
        async move {
            Arc::new(
                LocalIpcClient::spawn_command(command, "studio-decoding", "1.0.0")
                    .await
                    .unwrap(),
            )
        }
    };
    let baseline = start("baseline").await;
    let base = Client::from_local_ipc(Arc::clone(&baseline));
    let registration = register_analysis_workstation(
        &base,
        "studio-decoding-registration",
        "studio-decoding-installation",
    )
    .await;
    let client = base.with_registered_context(&registration).unwrap();
    let csv = home.path().join("typed.csv");
    tokio::fs::write(
        &csv,
        concat!(
            "amount,recorded_at,ambiguous_date\n",
            "12.50,2026-10-19,03/04/2026\n",
            "\"1,234.50\",2026-10-20 08:15:00,04/05/2026\n",
        ),
    )
    .await
    .unwrap();
    let dataset = client
        .upload_analysis_csv(
            tokio::fs::File::open(&csv).await.unwrap(),
            "Studio decoding fixture".to_owned(),
            CsvDelimiter::Comma,
        )
        .await
        .unwrap();
    let scope = AnalysisScope::new(dataset.key, dataset.revision);
    let original_profile = await_dataset_profile(&client, &scope).await;
    assert_eq!(original_profile.total_rows, Some(2));
    assert_eq!(original_profile.rows_profiled, 2);
    assert_eq!(counts(&original_profile, "amount"), (1, 0, 0));
    assert_eq!(counts(&original_profile, "recorded_at"), (0, 1, 0));
    assert_eq!(counts(&original_profile, "ambiguous_date"), (0, 0, 0));

    let extract = |request_id: &str| AnalysisRequest::Run {
        scope: scope.clone(),
        lens: Lens::Spectrum,
        mode: RunMode::Stage(Stage::Extract),
        request_id: request_id.to_owned(),
    };
    let original_request = extract("studio-decoding-baseline");
    let run = analysis_run(&client, original_request.clone()).await;
    let original_run =
        await_analysis_with_timeout(&client, &run.job_id, Duration::from_secs(180)).await;
    assert_eq!(original_run.decoding, StudioDecoding::Baseline);

    drop(client);
    drop(base);
    assert!(
        baseline
            .shutdown("switch-studio-decoding")
            .await
            .unwrap()
            .checkpointed
    );

    let extended = start("calendar-numeric").await;
    let base = Client::from_local_ipc(Arc::clone(&extended));
    let client = base.with_registered_context(&registration).unwrap();
    assert_eq!(analysis_run(&client, original_request).await, original_run);
    let extended_profile = await_dataset_profile(&client, &scope).await;
    assert_ne!(extended_profile.job_id, original_profile.job_id);
    assert_eq!(extended_profile.total_rows, Some(2));
    assert_eq!(extended_profile.rows_profiled, 2);
    assert_eq!(counts(&extended_profile, "amount"), (2, 0, 0));
    assert_eq!(counts(&extended_profile, "recorded_at"), (0, 2, 0));
    assert_eq!(counts(&extended_profile, "ambiguous_date"), (0, 0, 0));

    let run = analysis_run(&client, extract("studio-decoding-calendar-numeric")).await;
    let extended_run =
        await_analysis_with_timeout(&client, &run.job_id, Duration::from_secs(180)).await;
    assert_ne!(extended_run.job_id, original_run.job_id);
    assert_eq!(extended_run.scope, original_run.scope);
    assert_eq!(extended_run.decoding, StudioDecoding::CalendarNumeric);

    drop(client);
    drop(base);
    assert!(
        extended
            .shutdown("studio-decoding-verified")
            .await
            .unwrap()
            .checkpointed
    );
}

fn expected_roles(scope: &AnalysisScope) -> Vec<FindingRole> {
    let mut roles = Vec::new();
    if let Some(order) = &scope.order_field {
        roles.push(FindingRole::new("order".to_owned(), order.clone()));
    }
    if let Some(group) = &scope.group_field {
        roles.push(FindingRole::new("group".to_owned(), group.clone()));
    }
    if let Some(target) = &scope.target_field {
        roles.push(FindingRole::new("target".to_owned(), target.clone()));
    }
    for field in &scope.fields {
        roles.push(FindingRole::new("field".to_owned(), field.clone()));
    }
    roles
}

fn recorded_selector(context: &ExplorationContext) -> FindingProducer {
    let receipt = context.selection_receipt.as_ref().expect("saved selector");
    assert_eq!(receipt.producer, SelectionProducer::NeuralPolicy);
    let model = receipt.used_model.as_ref().expect("used model");
    assert!(!model.trim().is_empty());
    FindingProducer::NeuralPolicy {
        model: Some(model.clone()),
    }
}

fn assert_finding_provenance(run: &AnalysisRun, owner: &str, selector: &FindingProducer) {
    let roles = expected_roles(&run.scope);
    assert!(
        !run.findings.is_empty(),
        "expected findings for {}",
        run.job_id
    );
    for finding in &run.findings {
        let provenance = finding
            .provenance
            .as_ref()
            .unwrap_or_else(|| panic!("missing provenance on finding {}", finding.title));
        assert_eq!(provenance.owner, owner);
        assert_eq!(provenance.revision, run.scope.revision);
        assert_eq!(provenance.method, finding.method);
        // Derive the ordered union independently of the production collector.
        let mut ids = Vec::new();
        for id in finding.evidence.iter().chain(
            finding
                .chart
                .iter()
                .flat_map(|chart| &chart.marks)
                .flat_map(|mark| &mark.evidence),
        ) {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
        assert_eq!(provenance.evidence_ids, ids);
        assert!(!provenance.method.trim().is_empty());
        assert_eq!(provenance.coverage, finding.coverage);
        // A model may have selected this run while a different engine
        // calculated a specific finding. These fixtures bind the inputs
        // in source-column order, independent of the requested order.
        match finding.method.as_str() {
            "Field-value Jaccard over blocked candidate pairs v1"
            | "Ranked Jaccard candidates v1"
            | "Bipartite attribute membership v1"
            | "SurrealDB one-hop directed graph degree" => {
                let fields: &[&str] = if run.scope.fields == ["d", "e"] {
                    &["d", "e"]
                } else {
                    assert_eq!(run.scope.fields, ["address", "contact_domain", "tax_id"]);
                    // Only the two shared attributes seed the top-pair neighborhood.
                    if matches!(
                        finding.method.as_str(),
                        "Bipartite attribute membership v1"
                            | "SurrealDB one-hop directed graph degree"
                    ) {
                        &["address", "contact_domain"]
                    } else {
                        &["address", "tax_id", "contact_domain"]
                    }
                };
                let attributes: Vec<_> = fields
                    .iter()
                    .map(|name| FindingRole::new("attribute".into(), (*name).into()))
                    .collect();
                assert_eq!(provenance.roles, attributes);
                let expected = if finding.method == "SurrealDB one-hop directed graph degree" {
                    FindingProducer::SurrealDbGraph
                } else {
                    FindingProducer::DeterministicAnalysis
                };
                assert_eq!(provenance.producer, expected);
                continue;
            }
            "MiniLM cosine similarity v1" | "Text token Jaccard v1" => {
                let [role] = provenance.roles.as_slice() else {
                    panic!("one text input required")
                };
                assert_eq!(role.role, "text");
                assert!(run.scope.fields.contains(&role.field));
                let expected = if finding.method == "MiniLM cosine similarity v1" {
                    FindingProducer::MiniLmTextEmbedding
                } else {
                    FindingProducer::DeterministicAnalysis
                };
                assert_eq!(provenance.producer, expected);
                continue;
            }
            _ => assert_eq!(provenance.roles, roles),
        }
        assert_eq!(&provenance.producer, selector, "{}", finding.method);
    }
}

async fn verify_delivery_recovery(
    base: &Client,
    client: &Client,
    registration: &RegisteredContext,
    snapshot: studio_regression::StudioSnapshot,
    expired: AnalysisRequest,
) {
    // Recover with only the original request, as if the caller lost the acknowledgement.
    // A newer explicit run has already inspected the same revision.
    let studio_regression::StudioSnapshot {
        runs,
        submission,
        published,
        evidence,
    } = snapshot;
    assert_finding_provenance(
        &published.run,
        &registration.workstation_id,
        &recorded_selector(&published.context),
    );
    for run in &runs {
        let selector = if run.lens == Lens::EntityLinkReview && run.scope.fields == ["d", "e"] {
            let AnalysisResponse::Exploration(Some(saved)) = client
                .analysis(AnalysisRequest::ExplorationJob {
                    job_id: run.job_id.clone(),
                })
                .await
                .unwrap()
            else {
                panic!("missing saved link review")
            };
            assert_eq!(saved.run, *run);
            recorded_selector(&saved.context)
        } else {
            FindingProducer::ExplicitRun
        };
        assert_finding_provenance(run, &registration.workstation_id, &selector);
    }

    let job = AnalysisRequest::ExplorationJob {
        job_id: published.run.job_id.clone(),
    };
    let lookup = fleetworks_contracts::analysis::ExplorationRoadmapRequest::Job {
        job_id: published.run.job_id.clone(),
    };
    let AnalysisResponse::Exploration(Some(mut roadmap_snapshot)) = client
        .analysis(AnalysisRequest::ExplorationRoadmap(lookup))
        .await
        .unwrap()
    else {
        panic!("the versioned lookup must read the original exploration");
    };
    let roadmap = roadmap_snapshot
        .context
        .roadmap
        .take()
        .expect("saved roadmap");
    if let Some(receipt) = &mut roadmap_snapshot.context.selection_receipt {
        assert!(receipt.evidence.take().is_some());
    }
    assert_eq!(&roadmap_snapshot, &published);
    assert_eq!(roadmap.selected.lens, published.run.lens);
    assert_eq!(roadmap.selected.lens_cost, 1);
    assert!(roadmap.remaining_lenses <= 2);
    assert!(roadmap.alternatives.iter().all(|step| {
        step.lens != roadmap.selected.lens && published.context.eligible_lenses.contains(&step.lens)
    }));
    let mut stale = submission.clone();
    let AnalysisRequest::ExplorationStart { scope, .. } = &mut stale else {
        panic!("expected the initial delivery submission");
    };
    scope.revision = "other-revision".to_owned();
    assert_eq!(client.analysis(stale).await, Err(ClientError::Status(409)));

    // EVD-3: Restart replay of committed submissions returns identical job,
    // finding IDs, and evidence IDs with zero duplicate publications.
    let expected_ids: Vec<_> = published
        .run
        .findings
        .iter()
        .map(|finding| (finding.id.clone(), finding.collected_evidence_ids()))
        .collect();
    let expected = AnalysisResponse::Exploration(Some(published.clone()));
    for request in [submission.clone(), job.clone()] {
        let replayed = client.analysis(request).await.unwrap();
        assert_eq!(replayed, expected);
        let AnalysisResponse::Exploration(Some(replayed)) = replayed else {
            panic!("expected replayed exploration");
        };
        let replayed_ids: Vec<_> = replayed
            .run
            .findings
            .iter()
            .map(|finding| (finding.id.clone(), finding.collected_evidence_ids()))
            .collect();
        assert_eq!(replayed_ids, expected_ids);
    }
    let latest_exploration = client
        .analysis(AnalysisRequest::LatestExploration {
            scope: AnalysisScope::new(
                published.run.scope.dataset.clone(),
                published.run.scope.revision.clone(),
            ),
        })
        .await
        .unwrap();
    assert_eq!(latest_exploration, expected);

    // Replay an explicit run request with the same request_id after restart:
    // must return the exact same job and evidence IDs without duplicating.
    let delivery_run = &runs[0];
    let replayed_run = analysis_run(
        client,
        AnalysisRequest::Run {
            scope: delivery_run.scope.clone(),
            lens: delivery_run.lens,
            mode: RunMode::Continue,
            request_id: "studio-handoff-delivery_events".to_owned(),
        },
    )
    .await;
    assert_eq!(replayed_run.job_id, delivery_run.job_id);
    assert_eq!(replayed_run.findings, delivery_run.findings);

    for run in &runs {
        verify_analysis_latest(client, run).await;
    }

    let supplier = runs
        .iter()
        .find(|run| run.lens == Lens::EntityLinkReview)
        .unwrap();
    let recovered_supplier = analysis_run(
        client,
        AnalysisRequest::Run {
            scope: supplier.scope.clone(),
            lens: supplier.lens,
            mode: RunMode::Continue,
            request_id: "studio-handoff-suppliers".to_owned(),
        },
    )
    .await;
    assert_eq!(recovered_supplier.job_id, supplier.job_id);
    assert_eq!(recovered_supplier.findings, supplier.findings);

    // A previously accessible citation now resolves to the original row's unavailable status.
    let AnalysisRequest::Evidence { scope, row_id } = &expired else {
        panic!("expected an expired evidence request");
    };
    assert_eq!(
        client
            .analysis(AnalysisRequest::Dataset(scope.dataset.clone()))
            .await,
        Err(ClientError::Status(404))
    );
    assert_eq!(
        client.analysis(expired.clone()).await,
        Ok(AnalysisResponse::EvidenceUnavailable {
            reason: EvidenceUnavailableReason::SourceExpiredOrRemoved,
            row_id: row_id.clone(),
            revision: scope.revision.clone(),
        })
    );
    assert_eq!(
        client
            .analysis(AnalysisRequest::Evidence {
                scope: scope.clone(),
                row_id: "never-cited".to_owned(),
            })
            .await,
        Err(ClientError::Status(404))
    );
    let mut adjacent = scope.clone();
    adjacent.order_field = Some("unpublished-order".to_owned());
    assert_eq!(
        client
            .analysis(AnalysisRequest::Evidence {
                scope: adjacent,
                row_id: row_id.clone(),
            })
            .await,
        Err(ClientError::Status(404))
    );

    // EVD-5: Owner switch leaks zero citations, runs, or publications.
    let context = register_analysis_workstation(
        base,
        "dataset-studio-other-registration",
        "install-dataset-studio-other-0002",
    )
    .await;
    assert_ne!(context.workstation_id, registration.workstation_id);
    let other = base.with_registered_context(&context).unwrap();
    assert_eq!(other.analysis(expired).await, Err(ClientError::Status(404)));
    assert_eq!(
        other.analysis(job.clone()).await,
        Err(ClientError::Status(404))
    );
    assert_eq!(
        other
            .analysis(AnalysisRequest::Status {
                job_id: delivery_run.job_id.clone(),
            })
            .await,
        Err(ClientError::Status(404))
    );
    assert_eq!(
        other
            .analysis(AnalysisRequest::Latest {
                scope: delivery_run.scope.clone(),
                lens: delivery_run.lens,
            })
            .await
            .unwrap(),
        AnalysisResponse::Latest(None)
    );

    assert_eq!(evidence.len(), 2);
    for (request, row) in &evidence {
        // Owner switch: zero leaked citations.
        assert_eq!(
            other.analysis(request.clone()).await,
            Err(ClientError::Status(404))
        );
        // Revision change still returns the conflict without a replacement row.
        let mut changed_rev = request.clone();
        let AnalysisRequest::Evidence { scope, .. } = &mut changed_rev else {
            panic!("expected evidence request");
        };
        scope.revision = "changed-revision-v2".to_owned();
        assert_eq!(
            client.analysis(changed_rev).await,
            Err(ClientError::Status(409))
        );
        // Authorized owner on pinned revision still resolves exact row.
        assert_eq!(
            client.analysis(request.clone()).await.unwrap(),
            AnalysisResponse::Evidence(row.clone())
        );
    }

    // EVD-5: Revoking the registration blocks subsequent evidence and run reads
    // with zero leaked citations.
    let _: serde_json::Value = base
        .post(
            REGISTRATION_RETIRE_PATH,
            &json!({
                "registration_id": registration.registration_id,
                "expected_revision": registration.registration_revision,
            }),
        )
        .await
        .expect("retire original registration");
    for (request, _) in &evidence {
        let error = client
            .analysis(request.clone())
            .await
            .expect_err("revoked registration must not read evidence");
        assert!(
            matches!(error, ClientError::Status(401 | 403 | 404)),
            "unexpected status after revocation: {error:?}"
        );
    }
    let revoked_job = client
        .analysis(job)
        .await
        .expect_err("revoked registration must not read exploration job");
    assert!(
        matches!(revoked_job, ClientError::Status(401 | 403 | 404)),
        "unexpected exploration status after revocation: {revoked_job:?}"
    );
}

#[tokio::test]
async fn dataset_studio_csv_products_survive_restart() {
    let home = tempfile::Builder::new()
        .prefix("studio-evidence-")
        .tempdir()
        .expect("isolated companion home");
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
    let supplier = snapshot
        .runs
        .iter()
        .find(|run| run.lens == Lens::EntityLinkReview)
        .expect("saved supplier publication");
    let row_id = supplier
        .findings
        .iter()
        .filter(|finding| finding.stage == Stage::Analyze)
        .find_map(|finding| finding.collected_evidence_ids().into_iter().next())
        .expect("supplier evidence citation");
    let expiry = AnalysisRequest::Evidence {
        scope: supplier.scope.clone(),
        row_id: row_id.clone(),
    };
    let AnalysisResponse::Evidence(row) = client.analysis(expiry.clone()).await.unwrap() else {
        panic!("supplier evidence must be readable before expiry");
    };
    assert_eq!(row.id, row_id);
    drop(client);
    drop(base);
    assert!(ipc.shutdown("studio-restart").await.unwrap().checkpointed);

    // Only the test owns this database. Remove the source descriptor while its
    // companion is down, leaving the committed publication and row references.
    let DatasetKey::Csv { id } = &supplier.scope.dataset else {
        panic!("expected a supplier CSV source");
    };
    // RocksDB background tasks can retain the exclusive lock after the
    // repository drops. Complete expiry in a separate process before restart.
    let before = inspect_publications(home.path(), Some((id, &registration.workstation_id))).await;
    for run in snapshot
        .runs
        .iter()
        .chain(std::iter::once(&snapshot.published.run))
    {
        assert!(
            before.contains(&run.job_id),
            "missing published run {}",
            run.job_id
        );
    }
    let restarted = start().await;
    assert_ne!(
        ipc.ready_snapshot().unwrap().instance_id,
        restarted.ready_snapshot().unwrap().instance_id
    );

    let base = Client::from_local_ipc(Arc::clone(&restarted));
    let client = base.with_registered_context(&registration).unwrap();
    Box::pin(verify_delivery_recovery(
        &base,
        &client,
        &registration,
        snapshot,
        expiry,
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
    let after = inspect_publications(home.path(), None).await;
    assert_eq!(
        before, after,
        "replay changed the full set of published runs"
    );
    eprintln!(
        "EVD-3 published_before={} published_after={} new_publications=0",
        before.len(),
        after.len()
    );
}

async fn inspect_publications(home: &Path, expiry: Option<(&str, &str)>) -> BTreeSet<String> {
    let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
    command
        .current_dir(home)
        .env_remove("STUDIO_EXPIRY_ID")
        .env_remove("STUDIO_EXPIRY_OWNER");
    if let Some((id, owner)) = expiry {
        command
            .env("STUDIO_EXPIRY_ID", id)
            .env("STUDIO_EXPIRY_OWNER", owner);
    }
    let receipt = home.join("publication-ids.json");
    assert!(!receipt.exists());
    let status = command
        .args([
            "--ignored",
            "--exact",
            "inspect_studio_store",
            "--nocapture",
        ])
        .kill_on_drop(true)
        .status()
        .await
        .unwrap();
    assert!(status.success());
    let ids = tokio::fs::read(&receipt).await.unwrap();
    tokio::fs::remove_file(receipt).await.unwrap();
    serde_json::from_slice(&ids).unwrap()
}

#[tokio::test]
#[ignore = "private inventory and expiry step run by dataset_studio_csv_products_survive_restart"]
async fn inspect_studio_store() {
    let home = std::env::current_dir().unwrap();
    assert!(home
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("studio-evidence-"));
    let state_dir = home.join("state");
    for dir in [&state_dir, &state_dir.join("surreal")] {
        assert!(tokio::fs::symlink_metadata(dir).await.unwrap().is_dir());
    }

    {
        let repo = Repository::connect(
            &Target::Embedded {
                path: state_dir.join("surreal"),
            },
            server::NS,
            server::DB,
        )
        .await
        .unwrap();
        // Check every run, including unpublished ones, to catch a duplicate
        // admission still in progress or a rewrite under an existing ID.
        let all_runs: Vec<String> = repo.db().query(
            "SELECT VALUE string::concat(record::id(id), '|', <string>saved_at, '|', <string>(published ?? false)) FROM analysis_run"
        ).await.unwrap().check().unwrap().take(0).unwrap();
        let inventory: BTreeSet<_> = all_runs.into_iter().collect();
        let record = home.join("all-runs.json");
        if std::env::var_os("STUDIO_EXPIRY_ID").is_some() {
            assert!(!record.exists());
            tokio::fs::write(record, serde_json::to_vec(&inventory).unwrap())
                .await
                .unwrap();
        } else {
            let prior: BTreeSet<String> =
                serde_json::from_slice(&tokio::fs::read(record).await.unwrap()).unwrap();
            assert_eq!(
                prior, inventory,
                "replay inserted or rewrote an analysis run"
            );
        }
        let ids: Vec<String> = repo
            .db()
            .query("SELECT VALUE record::id(id) FROM analysis_run WHERE published = true")
            .await
            .unwrap()
            .check()
            .unwrap()
            .take(0)
            .unwrap();
        let unique: BTreeSet<_> = ids.iter().collect();
        assert!(!unique.is_empty());
        assert_eq!(unique.len(), ids.len());
        tokio::fs::write(
            home.join("publication-ids.json"),
            serde_json::to_vec(&unique).unwrap(),
        )
        .await
        .unwrap();
        if let Ok(id) = std::env::var("STUDIO_EXPIRY_ID") {
            let owner = std::env::var("STUDIO_EXPIRY_OWNER").unwrap();
            repo.db()
                .query("DELETE type::record('analysis_dataset', $dataset) WHERE owner=$owner")
                .bind(("dataset", id))
                .bind(("owner", owner))
                .await
                .unwrap()
                .check()
                .unwrap();
        }
    }
}
