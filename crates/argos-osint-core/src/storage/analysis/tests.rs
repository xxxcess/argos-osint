mod jobs_recovery;

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use fleetworks_contracts::analysis::{
    AnalysisCoverage, AnalysisRequest, AnalysisRun, CoverageMethod, CsvDelimiter, CsvUploadRequest,
    EvidenceResolution, EvidenceUnavailableReason, Finding, FindingProducer, FindingRole, Lens,
    RunMode, RunStatus, Stage, StageReceipt, StageStatus, Verification, UNKNOWN_PROVENANCE,
};
use fleetworks_contracts::bbk::{Command, DecisionSource, RosterEntry, Ruleset, UnitKind};
use sha2::{Digest, Sha256};

use super::*;
use crate::bbk::perspective::SessionMeta;
use crate::bbk::rules::{Actor, GameState};
use crate::storage::{actor_catalog, bbk, bootstrap, job_dispatch, jobs, open::Target};

async fn repo(root: &std::path::Path) -> Repository {
    Repository::connect(
        &Target::Embedded {
            path: root.join("db"),
        },
        "fixture",
        "analysis",
    )
    .await
    .unwrap()
}

fn request(bytes: &[u8], delimiter: CsvDelimiter) -> CsvUploadRequest {
    CsvUploadRequest::new(
        "Synthetic shipments".to_owned(),
        format!("{:x}", Sha256::digest(bytes)),
        bytes.len() as u64,
        delimiter,
    )
    .unwrap()
}

#[tokio::test]
async fn csv_upload_is_owner_scoped_idempotent_and_keyset_paged() {
    use std::fmt::Write;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("synthetic.csv");
    let repo = repo(root.path()).await;
    let mut data = "item;amount;note\n".to_owned();
    for number in 1..=260 {
        writeln!(data, "box-{number};{number};").unwrap();
    }
    std::fs::write(&path, &data).unwrap();
    let mut request = request(data.as_bytes(), CsvDelimiter::Auto);
    let cancel = Arc::new(AtomicBool::new(false));
    let first = import_csv(&repo, "owner-a", &request, &path, cancel.clone(), None)
        .await
        .unwrap();
    assert_eq!(first.row_count, Some(260));
    assert_eq!(first.fields, ["item", "amount", "note"]);
    assert!(dataset(&repo, "owner-b", &first.key)
        .await
        .unwrap()
        .is_none());
    assert_eq!(datasets(&repo, "owner-b").await.unwrap().len(), 2);

    request.delimiter = CsvDelimiter::Semicolon;
    let repeated = import_csv(&repo, "owner-a", &request, &path, cancel.clone(), None)
        .await
        .unwrap();
    assert_eq!(first, repeated);
    let another = import_csv(&repo, "owner-b", &request, &path, cancel, None)
        .await
        .unwrap();
    assert_ne!(first.key, another.key);
    assert_eq!(first.revision, another.revision);

    let scope = AnalysisScope::new(first.key, first.revision);
    let mut cursor = None;
    let mut count = 0;
    loop {
        let page = rows(&repo, "owner-a", &scope, cursor.as_deref(), 11)
            .await
            .unwrap();
        assert_eq!(page.total_rows, Some(260));
        for row in page.rows {
            count += 1;
            assert_eq!(row.id, count.to_string());
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(count, 260);
    assert!(evidence(&repo, "owner-b", &scope, "255")
        .await
        .unwrap()
        .is_none());
    let row = evidence(&repo, "owner-a", &scope, "255")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.values[0].as_deref(), Some("box-255"));
    assert_eq!(row.values[2].as_deref(), Some(""));
    assert!(evidence(&repo, "owner-a", &scope, "0260")
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn actor_projection_uses_the_seeded_catalog_and_fences_obsolete_revisions() {
    let root = tempfile::tempdir().unwrap();
    let repo = repo(root.path()).await;
    let data = b"actor_id,actor_name,actor_type,aliases,name_normalized,country_of_origin\nfixture:island,Test Island,country,[],test island,ZZ\n";
    let expected = crate::actor_catalog::read(&data[..]).unwrap();
    let id = expected[0].id.clone();
    actor_catalog::seed_actors(
        &repo,
        expected,
        "actor-fixture-1",
        &AtomicBool::new(false),
        |_| {},
    )
    .await
    .unwrap();

    let view = dataset(&repo, "operator", &DatasetKey::Actors)
        .await
        .unwrap()
        .unwrap();
    let scope = AnalysisScope::new(view.key, view.revision);
    assert!(view.fields.contains(&"source_urls".to_owned()));
    let page = rows(&repo, "operator", &scope, None, 8).await.unwrap();
    assert_eq!(page.rows.len(), 1);
    assert!(page.next_cursor.is_none());
    assert_eq!(page.rows[0].id, id);
    assert_eq!(page.rows[0].values[3].as_deref(), Some("ZZ"));
    assert_eq!(
        evidence(&repo, "operator", &scope, &id)
            .await
            .unwrap()
            .as_ref(),
        page.rows.first()
    );

    repo.db()
        .query("UPDATE brain_actor_seed:catalog SET fingerprint='actor-fixture-2' RETURN NONE")
        .await
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(
        evidence(&repo, "operator", &scope, &id)
            .await
            .unwrap_err()
            .downcast_ref::<ScopeError>(),
        Some(&ScopeError::SourceChanged)
    );
}

#[tokio::test]
async fn bbk_source_is_owner_bound_and_keeps_only_public_turn_projection_at_pin() {
    let root = tempfile::tempdir().unwrap();
    let repo = repo(root.path()).await;
    let rules = Ruleset::current();
    let (state, events) = GameState::new(
        rules,
        &[RosterEntry::new(UnitKind::Knight, false)],
        &[RosterEntry::new(UnitKind::Bomber, true)],
        91,
    );
    let session = "game1";
    let meta = SessionMeta {
        session: session.to_owned(),
        name: "Synthetic game".to_owned(),
        created_at: "2026-12-06T19:30:00Z".to_owned(),
    };
    bbk::create(&repo, "owner-a", &meta, &state, &events)
        .await
        .unwrap();
    let key = DatasetKey::Bbk {
        session_id: Some(session.to_owned()),
    };
    assert!(dataset(&repo, "other-owner", &key).await.unwrap().is_none());
    let view = dataset(&repo, "owner-a", &key).await.unwrap().unwrap();
    assert_eq!(view.row_count, Some(1));

    let collection = dataset(&repo, "owner-a", &DatasetKey::Bbk { session_id: None })
        .await
        .unwrap()
        .unwrap();
    let collection_scope = AnalysisScope::new(collection.key, collection.revision);
    let summary = rows(&repo, "owner-a", &collection_scope, None, 8)
        .await
        .unwrap();
    assert_eq!(summary.rows[0].values[0].as_deref(), Some(session));
    assert!(
        summary.rows[0].values[5].is_none(),
        "active game has no outcome"
    );

    let unit = state.active_unit.clone().unwrap();
    let step = state
        .apply(
            rules,
            &Actor {
                unit: &unit,
                expected_revision: state.revision,
                controller_epoch: state.controller_epoch,
                source: DecisionSource::Manual,
            },
            &Command::EndTurn,
        )
        .unwrap();
    bbk::commit(
        &repo,
        "owner-a",
        &bbk::Commit {
            session,
            request_id: "end-turn",
            batch: "end-turn",
            unit: &unit,
            command: "END_TURN",
            source: DecisionSource::Manual,
            before_revision: state.revision,
            state: &step.state,
            events: &step.events,
            closed: step.closed.as_ref(),
        },
    )
    .await
    .unwrap();

    let scope = AnalysisScope::new(view.key.clone(), view.revision);
    assert!(dataset_for_scope(&repo, "other-owner", &scope)
        .await
        .unwrap()
        .is_none());
    let initial = rows(&repo, "owner-a", &scope, None, 8).await.unwrap();
    assert_eq!(initial.total_rows, Some(1));
    assert!(evidence(&repo, "owner-a", &scope, "1")
        .await
        .unwrap()
        .is_none());
    assert_eq!(initial.rows[0].values.len(), BBK_TURN_FIELDS.len());
    assert_eq!(initial.rows[0].values[4].as_deref(), Some("engine"));
    assert_eq!(
        rows(&repo, "owner-a", &collection_scope, None, 8)
            .await
            .unwrap_err()
            .downcast_ref::<ScopeError>(),
        Some(&ScopeError::SourceChanged)
    );

    let current = dataset(&repo, "owner-a", &view.key).await.unwrap().unwrap();
    let scope = AnalysisScope::new(current.key, current.revision);
    let pinned = rows(&repo, "owner-a", &scope, None, 8).await.unwrap();
    assert_eq!(pinned.total_rows, Some(2));
    assert_eq!(pinned.rows[1].values[2].as_deref(), Some(unit.as_str()));
    assert_eq!(pinned.rows[1].values[4].as_deref(), Some("manual"));
    assert_eq!(
        BBK_TURN_FIELDS,
        [
            "session_id",
            "turn",
            "unit",
            "controller",
            "decision_source",
            "ruleset",
            "engine"
        ]
    );
    for row in pinned.rows {
        let expected_values = row.values.clone();
        let encoded = serde_json::to_string(&row).unwrap();
        assert!(!encoded.contains("state_json") && !encoded.contains("rng"));
        assert!(AnalysisRequest::Evidence {
            scope: scope.clone(),
            row_id: row.id.clone(),
        }
        .validate()
        .is_ok());
        assert_eq!(
            evidence(&repo, "owner-a", &scope, &row.id)
                .await
                .unwrap()
                .unwrap()
                .values,
            expected_values
        );
    }
}

#[tokio::test]
async fn analysis_job_checkpoint_and_completion_share_the_delivery_fence() {
    let root = tempfile::tempdir().unwrap();
    let repo = repo(root.path()).await;
    let db = repo.db();
    bootstrap::ensure_network_identity(db).await.unwrap();
    job_dispatch::enable_pool(db, POOL).await.unwrap();
    let current = dataset(&repo, "owner", &DatasetKey::Actors)
        .await
        .unwrap()
        .unwrap();
    let scope = AnalysisScope::new(current.key, current.revision);
    let mut plan = AnalysisRun::new(
        "analysis-job".to_owned(),
        scope.clone(),
        Lens::Spectrum,
        RunMode::Stage(Stage::Extract),
    );
    plan.receipts
        .push(StageReceipt::new(Stage::Ingest, StageStatus::Complete));
    plan.receipts
        .push(StageReceipt::new(Stage::Extract, StageStatus::Pending));
    let now = chrono::Utc::now();
    let job = jobs::NewJob {
        id: &plan.job_id,
        kind: "analysis",
        operation: POOL,
        parent: None,
        created_at: now,
    };
    let task = jobs::NewTask {
        id: "analysis-task",
        job: &plan.job_id,
        pool: POOL,
        operation: POOL,
        priority: 50,
        deps: Vec::new(),
        input_hash: "fixture",
        created_at: now,
    };
    run_tx(db, RetryPolicy::default(), |tx| {
        let (job, task, plan) = (&job, &task, &plan);
        async move {
            assert!(job_dispatch::submit_in(&tx, job, task).await?);
            insert_run_in(&tx, "owner", plan).await
        }
    })
    .await
    .unwrap();

    assert!(read_run(&repo, "other", &plan.job_id)
        .await
        .unwrap()
        .is_none());
    let latest = latest_run(&repo, "owner", &scope, Lens::Spectrum)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(latest.status, RunStatus::Queued);
    let delivery = job_dispatch::claim_ready(db, POOL, "relay", now)
        .await
        .unwrap()
        .unwrap();
    let job_dispatch::DeliveryClaim::Claimed(lease) =
        job_dispatch::claim_delivery(db, &delivery.envelope, "worker", 60, now, "claim-analysis")
            .await
            .unwrap()
    else {
        panic!("expected the analysis delivery to be claimable");
    };
    plan.receipts[1].status = StageStatus::Running;
    assert!(save_run_for_worker(&repo, &lease, &plan, false)
        .await
        .unwrap());
    assert_eq!(
        read_run(&repo, "owner", &plan.job_id)
            .await
            .unwrap()
            .unwrap()
            .status,
        RunStatus::Running
    );
    plan.receipts[1].status = StageStatus::Complete;
    assert!(save_run_for_worker(&repo, &lease, &plan, true)
        .await
        .unwrap());
    assert!(!save_run_for_worker(&repo, &lease, &plan, true)
        .await
        .unwrap());
    let reusable = reusable_run(&repo, "owner", &scope, Lens::Spectrum)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reusable.status, RunStatus::Completed);
    assert_eq!(reusable.receipts[1].status, StageStatus::Complete);
}

#[tokio::test]
#[ignore = "opt-in isolated effort and resident-memory measurement for CSV import"]
async fn csv_import_resource_measurement() {
    use std::io::{BufWriter, Write};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use fleetworks_contracts::analysis::MAX_ANALYSIS_CSV_BYTES;

    let budget_bytes = match std::env::var("FLEETWORKS_ANALYSIS_BENCH_BYTES") {
        Ok(value) => value.parse::<u64>().expect("valid CSV fixture byte count"),
        Err(std::env::VarError::NotPresent) => 32 * 1024 * 1024,
        Err(error) => panic!("cannot read CSV fixture byte count: {error}"),
    };
    assert!((1024..=MAX_ANALYSIS_CSV_BYTES).contains(&budget_bytes));
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("synthetic.csv");
    let repo = repo(root.path()).await;
    let header = b"region,month,value,padding\n";
    let row = format!("south,2025-10,40,{}", "a".repeat(448));
    let row_bytes = row.len() as u64 + 1; // Include the newline.
    let data_bytes = budget_bytes - header.len() as u64;
    let rows = data_bytes / row_bytes;
    // Put the remainder in the last row so the 1 GiB profile tests the exact limit.
    let tail = "a".repeat((data_bytes % row_bytes) as usize);
    let mut digest = Sha256::new();
    let mut file = BufWriter::new(std::fs::File::create(&path).unwrap());
    file.write_all(header).unwrap();
    digest.update(header);
    for index in 0..rows {
        file.write_all(row.as_bytes()).unwrap();
        digest.update(row.as_bytes());
        if index + 1 == rows {
            file.write_all(tail.as_bytes()).unwrap();
            digest.update(tail.as_bytes());
        }
        file.write_all(b"\n").unwrap();
        digest.update(b"\n");
    }
    file.flush().unwrap();
    drop(file);
    assert_eq!(std::fs::metadata(&path).unwrap().len(), budget_bytes);
    let request = CsvUploadRequest::new(
        "Resource fixture".to_owned(),
        format!("{:x}", digest.finalize()),
        budget_bytes,
        CsvDelimiter::Comma,
    )
    .unwrap();
    let before = crate::hardware::process_resident_bytes().unwrap_or(0);
    let peak = Arc::new(AtomicU64::new(before));
    let sampling = tokio::spawn({
        let peak = peak.clone();
        async move {
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Some(rss) = crate::hardware::process_resident_bytes() {
                    peak.fetch_max(rss, Ordering::Relaxed);
                }
            }
        }
    });
    // Time a real interactive read on the same repository. Include scheduler
    // delay from the intended start, and never queue overlapping probes.
    let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
    let first = tokio::time::Instant::now();
    let interactive = tokio::spawn({
        let repo = repo.clone();
        async move {
            let mut samples = Vec::new();
            let mut deadline = first;
            loop {
                tokio::select! {
                    biased;
                    _ = &mut stopped => break,
                    _ = tokio::time::sleep_until(deadline) => {}
                }
                datasets(&repo, "benchmark").await.unwrap();
                let now = tokio::time::Instant::now();
                samples.push(now.duration_since(deadline).as_micros());
                deadline = now + Duration::from_millis(200);
            }
            samples
        }
    });
    let started = Instant::now();
    let imported = import_csv(
        &repo,
        "benchmark",
        &request,
        &path,
        Arc::new(AtomicBool::new(false)),
        None,
    )
    .await;
    let elapsed = started.elapsed();
    sampling.abort();
    stop.send(()).unwrap();
    let mut samples = interactive.await.unwrap();
    samples.sort_unstable();
    let probes = samples.len();
    let p95 = samples
        .get((probes * 95).div_ceil(100).saturating_sub(1))
        .map_or_else(|| "unavailable".to_owned(), ToString::to_string);
    let imported = imported.unwrap();
    assert_eq!(imported.row_count, Some(rows));
    eprintln!(
        "CSV import bytes={budget_bytes} rows={rows} elapsed_ms={} rss_before_bytes={before} sampled_peak_rss_bytes={} interactive_p95_us={p95} probes={probes} fixture_sha256={}",
        elapsed.as_millis(),
        peak.load(Ordering::Relaxed),
        request.sha256
    );
}

async fn digest_all_rows(repo: &Repository, owner: &str, scope: &AnalysisScope) -> (u64, String) {
    let mut cursor = None;
    let mut seen = BTreeSet::new();
    let mut hasher = Sha256::new();
    loop {
        let page = rows(
            repo,
            owner,
            scope,
            cursor.as_deref(),
            MAX_ANALYSIS_PAGE_ROWS,
        )
        .await
        .unwrap();
        for row in page.rows {
            assert!(
                seen.insert(row.id.clone()),
                "duplicate row id {} for owner {owner}",
                row.id
            );
            hasher.update(row.id.as_bytes());
            hasher.update(b":");
            for cell in &row.values {
                if let Some(value) = cell {
                    hasher.update(value.as_bytes());
                }
                hasher.update(b"\x1f");
            }
            hasher.update(b"\n");
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    (seen.len() as u64, format!("{:x}", hasher.finalize()))
}

#[tokio::test]
async fn csv_resumable_checkpoints_recover_from_faults_and_reject_changed_inputs() {
    use std::fmt::Write;

    #[derive(SurrealValue)]
    struct StoredCheckpoint {
        ready: bool,
        rows_written: i64,
        committed_offset: Option<i64>,
        source_hash: String,
        revision: String,
    }

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("resumable.csv");
    let repo = repo(root.path()).await;
    // Align 10%, 50% and 95% with the 128-row checkpoint boundary.
    let total_rows: u64 = 2_560;
    let mut data = String::from("item,group,value,note\n");
    for number in 1..=total_rows {
        writeln!(
            data,
            "item-{number:04},grp-{},{},\"quoted,{number}\"",
            number % 7,
            number * 3,
        )
        .unwrap();
    }
    std::fs::write(&path, &data).unwrap();
    let upload = request(data.as_bytes(), CsvDelimiter::Comma);
    let cancel = Arc::new(AtomicBool::new(false));

    let clean = import_csv(&repo, "owner-clean", &upload, &path, cancel.clone(), None)
        .await
        .unwrap();
    assert_eq!(clean.row_count, Some(total_rows));
    let clean_scope = AnalysisScope::new(clean.key.clone(), clean.revision.clone());
    let (clean_count, clean_digest) = digest_all_rows(&repo, "owner-clean", &clean_scope).await;
    assert_eq!(clean_count, total_rows);

    let scenarios = [
        (
            "owner-fault-10",
            csv::CsvImportFaults {
                interrupt_after_rows: Some(total_rows / 10),
                ..Default::default()
            },
            CsvImportError::Cancelled,
            false,
        ),
        (
            "owner-fault-50",
            csv::CsvImportFaults {
                interrupt_after_rows: Some(total_rows / 2),
                ..Default::default()
            },
            CsvImportError::Cancelled,
            true,
        ),
        (
            "owner-fault-95",
            csv::CsvImportFaults {
                interrupt_after_rows: Some((total_rows * 95) / 100),
                ..Default::default()
            },
            CsvImportError::Cancelled,
            false,
        ),
        (
            "owner-fault-capacity-in-transaction",
            csv::CsvImportFaults {
                disk_full_during_batch_at_row: Some(total_rows / 4),
                ..Default::default()
            },
            CsvImportError::Capacity,
            false,
        ),
        (
            "owner-fault-disk-full",
            csv::CsvImportFaults {
                disk_full_after_rows: Some(total_rows / 4),
                ..Default::default()
            },
            CsvImportError::Capacity,
            false,
        ),
        (
            "owner-fault-cancel-in-batch",
            csv::CsvImportFaults {
                cancel_during_batch_at_row: Some(total_rows / 2),
                ..Default::default()
            },
            CsvImportError::Cancelled,
            false,
        ),
        (
            "owner-fault-cancel-index",
            csv::CsvImportFaults {
                cancel_during_publish: true,
                ..Default::default()
            },
            CsvImportError::Cancelled,
            false,
        ),
        (
            "owner-fault-cancel-publish",
            csv::CsvImportFaults {
                cancel_before_publish: true,
                ..Default::default()
            },
            CsvImportError::Cancelled,
            false,
        ),
    ];

    for (owner, faults, expected_error, test_changed_input) in scenarios {
        let attempt_cancel = Arc::new(AtomicBool::new(false));
        let error = csv::import_csv_with_faults(
            &repo,
            owner,
            &upload,
            &path,
            attempt_cancel.clone(),
            None,
            None,
            faults,
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.downcast_ref::<CsvImportError>(),
            Some(&expected_error),
            "scenario {owner}"
        );

        let dataset_id = hash(&["workstation-csv-v1", owner, &clean.revision]);
        let key = DatasetKey::Csv {
            id: dataset_id.clone(),
        };
        assert!(
            dataset(&repo, owner, &key).await.unwrap().is_none(),
            "incomplete revision must stay unpublished for {owner}"
        );

        let mut checkpoint_out = repo
            .db()
            .query(
                "SELECT ready, rows_written, committed_offset, source_hash, revision
                 FROM ONLY $row WHERE owner=$owner",
            )
            .bind(("row", rid("analysis_dataset", &dataset_id)))
            .bind(("owner", owner.to_owned()))
            .await
            .unwrap()
            .check()
            .unwrap();
        let checkpoint: StoredCheckpoint = checkpoint_out
            .take::<Option<StoredCheckpoint>>(0)
            .unwrap()
            .expect("persisted checkpoint row");
        assert!(!checkpoint.ready);
        assert!(checkpoint.rows_written > 0);
        assert!(
            checkpoint.committed_offset.is_some_and(|offset| offset > 0),
            "committed_offset must be persisted for {owner}"
        );
        assert_eq!(checkpoint.source_hash, upload.sha256);
        assert_eq!(checkpoint.revision, clean.revision);

        if faults.cancel_during_publish {
            assert!(attempt_cancel.load(std::sync::atomic::Ordering::Acquire));
            assert_eq!(checkpoint.rows_written as u64, total_rows);
            assert!(!datasets(&repo, owner)
                .await
                .unwrap()
                .iter()
                .any(|entry| entry.key == key));
        }
        if let Some(row) = faults.interrupt_after_rows {
            assert_eq!(checkpoint.rows_written as u64, row, "{owner}");
        }
        if let Some(row) = faults
            .cancel_during_batch_at_row
            .or(faults.disk_full_during_batch_at_row)
        {
            assert_eq!(
                attempt_cancel.load(std::sync::atomic::Ordering::Acquire),
                faults.cancel_during_batch_at_row.is_some()
            );
            assert_eq!(checkpoint.rows_written as u64, row - 128);
            // This fixture has one physical line per row plus its header.
            let expected_end = data
                .match_indices('\n')
                .nth(checkpoint.rows_written as usize)
                .unwrap()
                .0
                + 1;
            assert_eq!(checkpoint.committed_offset, Some(expected_end as i64));
            // Check the raw staging table before retry can overwrite an orphan.
            let next = csv_row_key(&dataset_id, checkpoint.rows_written as u64 + 1);
            let mut result = repo
                .db()
                .query("SELECT VALUE id FROM ONLY $row")
                .bind(("row", rid("analysis_csv_row", &next)))
                .await
                .unwrap()
                .check()
                .unwrap();
            assert!(result.take::<Option<RecordId>>(0).unwrap().is_none());
        }

        if test_changed_input {
            // Mutate staged bytes without changing file size: resume must reject.
            let mut mutated = data.as_bytes().to_vec();
            let last_idx = mutated.len() - 3;
            mutated[last_idx] = if mutated[last_idx] == b'0' {
                b'9'
            } else {
                b'0'
            };
            std::fs::write(&path, &mutated).unwrap();
            let err = import_csv(&repo, owner, &upload, &path, cancel.clone(), None)
                .await
                .unwrap_err();
            assert_eq!(
                err.downcast_ref::<CsvImportError>(),
                Some(&CsvImportError::Integrity)
            );
            assert!(dataset(&repo, owner, &key).await.unwrap().is_none());

            // Restore exact bytes, then tamper committed_offset: resume must reject.
            std::fs::write(&path, &data).unwrap();
            repo.db()
                .query("UPDATE $row SET committed_offset=$bad WHERE !ready RETURN NONE")
                .bind(("row", rid("analysis_dataset", &dataset_id)))
                .bind(("bad", checkpoint.committed_offset.unwrap() - 1))
                .await
                .unwrap()
                .check()
                .unwrap();
            let err = import_csv(&repo, owner, &upload, &path, cancel.clone(), None)
                .await
                .unwrap_err();
            assert_eq!(
                err.downcast_ref::<CsvImportError>(),
                Some(&CsvImportError::Integrity)
            );
            assert!(dataset(&repo, owner, &key).await.unwrap().is_none());
        }

        let recovered = import_csv(&repo, owner, &upload, &path, cancel.clone(), None)
            .await
            .unwrap();
        assert_eq!(recovered.revision, clean.revision);
        assert_eq!(
            datasets(&repo, owner)
                .await
                .unwrap()
                .iter()
                .filter(|entry| entry.key == key)
                .count(),
            1
        );
        assert_eq!(recovered.row_count, Some(total_rows));
        let recovered_scope = AnalysisScope::new(recovered.key, recovered.revision);
        let (count, digest) = digest_all_rows(&repo, owner, &recovered_scope).await;
        assert_eq!(count, total_rows, "missing/duplicate rows for {owner}");
        assert_eq!(digest, clean_digest, "digest mismatch for {owner}");
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn csv_resumes_after_embedded_file_limit() {
    csv_capacity_recovery("csv_resumes_after_embedded_file_limit", false).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn csv_resumes_after_embedded_disk_full() {
    csv_capacity_recovery("csv_resumes_after_embedded_disk_full", true).await;
}

#[cfg(target_os = "linux")]
async fn csv_capacity_recovery(test: &str, disk_full: bool) {
    use std::fmt::Write;
    use std::time::Duration;

    use rustix::process::{self, Resource, Rlimit};

    const CHILD: &str = "FLEETWORKS_TEST_CSV_FILE_LIMIT";
    const FIXTURE_PREFIX: &str = "fleetworks-csv-file-limit-";
    const OWNER: &str = "capacity-fixture";
    const CHECKPOINT_ROWS: u64 = 128;
    const TOTAL_ROWS: u64 = CHECKPOINT_ROWS * 2;

    let mut data = String::from("item,value\n");
    for row in 1..=TOTAL_ROWS {
        writeln!(data, "item-{row:03},{row:03}").unwrap();
    }
    let upload = request(data.as_bytes(), CsvDelimiter::Comma);
    let cancel = Arc::new(AtomicBool::new(false));

    if let Some(phase) = std::env::var_os(CHILD) {
        assert_eq!(phase, "1");
        let fixture = std::env::current_dir().unwrap();
        assert!(
            fixture
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .is_some_and(|name| name.starts_with(FIXTURE_PREFIX)),
            "capacity child must run in a private trial directory: {fixture:?}"
        );
        let path = fixture.join("upload.csv");
        let store = fixture.join("db");
        let error = tokio::fs::symlink_metadata(&store).await.unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        let repo = repo(&fixture).await;
        let interrupted = csv::import_csv_with_faults(
            &repo,
            OWNER,
            &upload,
            &path,
            cancel.clone(),
            None,
            None,
            csv::CsvImportFaults {
                interrupt_after_rows: Some(CHECKPOINT_ROWS),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(
            interrupted.downcast_ref::<CsvImportError>(),
            Some(&CsvImportError::Cancelled)
        );

        let result = if disk_full {
            use std::os::fd::AsRawFd;

            // Redirect only the disposable child's open RocksDB WAL. Linux
            // returns ENOSPC on every /dev/full write without consuming space.
            let wals: Vec<_> = std::fs::read_dir("/proc/self/fd")
                .unwrap()
                .flatten()
                .filter_map(|entry| {
                    let target = std::fs::read_link(entry.path()).ok()?;
                    (target.parent() == Some(store.as_path())
                        && target.extension()?.to_str()? == "log")
                        .then(|| entry.file_name().to_str().unwrap().parse::<i32>().unwrap())
                })
                .collect();
            assert_eq!(wals.len(), 1, "expected one open fixture WAL");
            let full = std::fs::OpenOptions::new()
                .write(true)
                .open("/dev/full")
                .unwrap();
            let wal = wals[0];
            // SAFETY: full remains open throughout dup2. RocksDB owns the
            // target descriptor in this child and retains its responsibility
            // to close it. dup2 replaces the file atomically, without a gap.
            assert_eq!(unsafe { libc::dup2(full.as_raw_fd(), wal) }, wal);
            import_csv(&repo, OWNER, &upload, &path, cancel, None).await
        } else {
            // The isolated child may still read existing files. The kernel returns
            // EFBIG on the next WAL write when SIGXFSZ is ignored.
            let inherited = process::getrlimit(Resource::Fsize);
            // SAFETY: SIG_IGN is a valid disposition for SIGXFSZ in this child.
            let disposition = unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) };
            assert_ne!(disposition, libc::SIG_ERR);
            process::setrlimit(
                Resource::Fsize,
                Rlimit {
                    current: Some(0),
                    ..inherited
                },
            )
            .expect("apply file growth limit to the capacity child");
            let result = import_csv(&repo, OWNER, &upload, &path, cancel, None).await;
            process::setrlimit(Resource::Fsize, inherited)
                .expect("restore inherited file growth limit");
            // SAFETY: the earlier signal call returned this valid disposition.
            assert_ne!(
                unsafe { libc::signal(libc::SIGXFSZ, disposition) },
                libc::SIG_ERR
            );
            result
        };
        let error = result.expect_err("the limited RocksDB write must fail");
        // The embedded driver may surface the database error directly or
        // through a transaction wrapper. Require the actual WAL append fault.
        let report = format!("{error:#}");
        let reason = if disk_full {
            "No space left on device"
        } else {
            "File too large"
        };
        assert!(
            report.contains(if disk_full {
                "While appending to file:"
            } else {
                "IO error: While appending to file:"
            }) && report.contains(&format!(".log: {reason}"))
                && report.contains(FIXTURE_PREFIX),
            "expected a storage transaction error from {reason}: {error:#}"
        );
        return;
    }

    let fixture =
        tokio::task::spawn_blocking(|| tempfile::Builder::new().prefix(FIXTURE_PREFIX).tempdir())
            .await
            .unwrap()
            .unwrap();
    let path = fixture.path().join("upload.csv");
    tokio::fs::write(&path, &data).await.unwrap();
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
    child
        .current_dir(fixture.path())
        .kill_on_drop(true)
        .env(CHILD, "1")
        .env("LC_ALL", "C")
        .args([
            "--exact",
            &format!("storage::analysis::tests::{test}"),
            "--nocapture",
        ]);
    let result = tokio::time::timeout(Duration::from_secs(60), child.output())
        .await
        .expect("capacity child timed out")
        .unwrap();
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(
        result.status.success() && stdout.contains("1 passed; 0 failed"),
        "capacity child failed ({}):\n{}\n{stdout}",
        result.status,
        String::from_utf8_lossy(&result.stderr)
    );

    let repo = repo(fixture.path()).await;
    let revision = hash(&[
        "csv-v1",
        &upload.sha256,
        &upload.delimiter.byte().unwrap().to_string(),
    ]);
    let id = hash(&["workstation-csv-v1", OWNER, &revision]);
    let key = DatasetKey::Csv { id: id.clone() };
    assert!(dataset(&repo, OWNER, &key).await.unwrap().is_none());
    let mut checkpoint = repo
        .db()
        .query(
            "SELECT VALUE committed_offset FROM $dataset WHERE !ready AND rows_written=$rows;
             SELECT VALUE record::id(id) FROM analysis_csv_row;",
        )
        .bind(("dataset", rid("analysis_dataset", &id)))
        .bind(("rows", i64::try_from(CHECKPOINT_ROWS).unwrap()))
        .await
        .unwrap()
        .check()
        .unwrap();
    let offsets: Vec<i64> = checkpoint.take(0).unwrap();
    let expected_offset: usize = data
        .split_inclusive('\n')
        .take(usize::try_from(CHECKPOINT_ROWS + 1).unwrap())
        .map(str::len)
        .sum();
    assert_eq!(offsets, [i64::try_from(expected_offset).unwrap()]);
    let staged: Vec<String> = checkpoint.take(1).unwrap();
    let expected: BTreeSet<_> = (1..=CHECKPOINT_ROWS)
        .map(|number| csv_row_key(&id, number))
        .collect();
    assert_eq!(staged.len(), expected.len());
    assert_eq!(staged.into_iter().collect::<BTreeSet<_>>(), expected);

    let recovered = import_csv(&repo, OWNER, &upload, &path, cancel.clone(), None)
        .await
        .unwrap();
    assert_eq!(recovered.key, key);
    assert_eq!(recovered.revision, revision);
    assert_eq!(recovered.row_count, Some(TOTAL_ROWS));
    let clean = import_csv(&repo, "capacity-clean", &upload, &path, cancel, None)
        .await
        .unwrap();
    let recovered = AnalysisScope::new(recovered.key, recovered.revision);
    let clean = AnalysisScope::new(clean.key, clean.revision);
    let recovered_rows = digest_all_rows(&repo, OWNER, &recovered).await;
    assert_eq!(recovered_rows.0, TOTAL_ROWS);
    assert_eq!(
        recovered_rows,
        digest_all_rows(&repo, "capacity-clean", &clean).await
    );
}

#[tokio::test]
async fn finding_provenance_binds_metadata_and_preserves_legacy_receipts() {
    let root = tempfile::tempdir().unwrap();
    let repo = repo(root.path()).await;
    let db = repo.db();
    bootstrap::ensure_network_identity(db).await.unwrap();
    job_dispatch::enable_pool(db, POOL).await.unwrap();

    let current = dataset(&repo, "owner-evd", &DatasetKey::Actors)
        .await
        .unwrap()
        .unwrap();
    let mut scope = AnalysisScope::new(current.key, current.revision.clone());
    scope.order_field = Some("source_id".to_owned());
    scope.group_field = Some("country_of_origin".to_owned());
    scope.fields = vec!["name".to_owned(), "actor_type".to_owned()];

    let mut plan = AnalysisRun::new(
        "analysis-provenance-job".to_owned(),
        scope.clone(),
        Lens::Spectrum,
        RunMode::Stage(Stage::Extract),
    );
    let mut extract = StageReceipt::new(Stage::Extract, StageStatus::Complete);
    extract.coverage = Some(AnalysisCoverage::new(
        CoverageMethod::FullScan,
        12,
        Some(12),
    ));
    plan.receipts.push(extract);
    let mut finding = Finding::new(
        "Actor summary".to_owned(),
        "12 actors observed.".to_owned(),
        "Spectrum profile v1".to_owned(),
        Verification::Observed,
    );
    finding.stage = Stage::Extract;
    finding.evidence = vec!["actor-1".to_owned(), "actor-2".to_owned()];
    let mut inherited = finding.clone();
    inherited.id = Some("legacy-finding".to_owned());
    inherited.title = "Inherited actor summary".to_owned();
    let unknown = inherited.resolved_provenance();
    let inherited_id = inherited.id.clone();
    plan.findings.push(inherited);

    let now = chrono::Utc::now();
    let job = jobs::NewJob {
        id: &plan.job_id,
        kind: "analysis",
        operation: POOL,
        parent: None,
        created_at: now,
    };
    let task = jobs::NewTask {
        id: "analysis-provenance-task",
        job: &plan.job_id,
        pool: POOL,
        operation: POOL,
        priority: 50,
        deps: Vec::new(),
        input_hash: "fixture-provenance",
        created_at: now,
    };
    run_tx(db, RetryPolicy::default(), |tx| {
        let (job, task, plan) = (&job, &task, &plan);
        async move {
            assert!(job_dispatch::submit_in(&tx, job, task).await?);
            insert_run_in(&tx, "owner-evd", plan).await
        }
    })
    .await
    .unwrap();
    let queued = read_run(&repo, "owner-evd", &plan.job_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(queued.findings[0].provenance.as_ref(), Some(&unknown));

    let delivery = job_dispatch::claim_ready(db, POOL, "relay", now)
        .await
        .unwrap()
        .unwrap();
    let job_dispatch::DeliveryClaim::Claimed(lease) = job_dispatch::claim_delivery(
        db,
        &delivery.envelope,
        "worker",
        60,
        now,
        "claim-provenance",
    )
    .await
    .unwrap() else {
        panic!("expected delivery claim");
    };
    let (owner, mut checkpoint) = run_for_worker(&repo, &plan.job_id).await.unwrap().unwrap();
    assert_eq!(owner, "owner-evd");
    checkpoint.findings.push(finding);
    assert!(save_run_for_worker(&repo, &lease, &checkpoint, true)
        .await
        .unwrap());

    let saved = read_run(&repo, "owner-evd", &plan.job_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.findings[0].id, inherited_id);
    assert_eq!(saved.findings[0].provenance.as_ref(), Some(&unknown));
    let provenance = saved.findings[1]
        .provenance
        .as_ref()
        .expect("bound finding provenance");
    assert_eq!(provenance.owner, "owner-evd");
    assert_eq!(provenance.revision, current.revision);
    assert_eq!(provenance.method, "Spectrum profile v1");
    assert_eq!(
        provenance.roles,
        vec![
            FindingRole::new("order".to_owned(), "source_id".to_owned()),
            FindingRole::new("group".to_owned(), "country_of_origin".to_owned()),
            FindingRole::new("field".to_owned(), "name".to_owned()),
            FindingRole::new("field".to_owned(), "actor_type".to_owned()),
        ]
    );
    assert_eq!(
        provenance.coverage,
        Some(AnalysisCoverage::new(
            CoverageMethod::FullScan,
            12,
            Some(12),
        ))
    );
    assert_eq!(provenance.evidence_ids, ["actor-1", "actor-2"]);
    assert_eq!(provenance.producer, FindingProducer::ExplicitRun);

    // Strip provenance from stored JSON to verify legacy receipt compatibility.
    let mut legacy_run = saved.clone();
    legacy_run.findings.truncate(1);
    legacy_run.findings[0].provenance = None;
    let legacy_json = serde_json::to_string(&legacy_run).unwrap();
    assert!(!legacy_json.contains("\"provenance\""));
    db.query("UPDATE $row SET payload=$payload RETURN NONE")
        .bind(("row", rid("analysis_run", &plan.job_id)))
        .bind(("payload", legacy_json))
        .await
        .unwrap()
        .check()
        .unwrap();
    let legacy = read_run(&repo, "owner-evd", &plan.job_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(legacy.findings[0].provenance.as_ref(), Some(&unknown));
    let resolved = legacy.findings[0].resolved_provenance();
    assert_eq!(resolved.owner, UNKNOWN_PROVENANCE);
    assert_eq!(resolved.revision, UNKNOWN_PROVENANCE);
    assert_eq!(resolved.producer, FindingProducer::Unknown);
    let visible = serde_json::to_value(&legacy).unwrap();
    let coverage = &visible["findings"][0]["provenance"];
    assert_eq!(coverage.get("coverage"), Some(&serde_json::Value::Null));
    let (_, resumed) = run_for_worker(&repo, &plan.job_id).await.unwrap().unwrap();
    assert_eq!(resumed.findings[0].id, inherited_id);
    assert_eq!(resumed.findings[0].provenance.as_ref(), Some(&unknown));
}

#[tokio::test]
async fn resolve_evidence_returns_explicit_unavailable_for_expired_changed_or_other_owner() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("evidence.csv");
    let repo = repo(root.path()).await;
    let csv = b"id,region,value\n1,North,42\n2,South,17\n";
    std::fs::write(&path, csv).unwrap();
    let upload = request(csv, CsvDelimiter::Comma);
    let dataset_ref = import_csv(
        &repo,
        "owner-a",
        &upload,
        &path,
        Arc::new(AtomicBool::new(false)),
        None,
    )
    .await
    .unwrap();
    let scope = AnalysisScope::new(dataset_ref.key.clone(), dataset_ref.revision.clone());

    let available = runs::resolve_evidence(&repo, "owner-a", &scope, "1")
        .await
        .unwrap();
    assert!(matches!(available, EvidenceResolution::Available { .. }));

    // Different owner: explicit Unavailable, zero cross-owner substitution.
    let other_owner = runs::resolve_evidence(&repo, "owner-b", &scope, "1")
        .await
        .unwrap();
    assert_eq!(
        other_owner,
        EvidenceResolution::unavailable(
            EvidenceUnavailableReason::SourceExpiredOrRemoved,
            "1".to_owned(),
            dataset_ref.revision.clone(),
        )
    );

    // Changed revision: explicit RevisionChanged, no substitution.
    let stale_scope = AnalysisScope::new(dataset_ref.key.clone(), "stale-revision".to_owned());
    let changed = runs::resolve_evidence(&repo, "owner-a", &stale_scope, "1")
        .await
        .unwrap();
    assert_eq!(
        changed,
        EvidenceResolution::unavailable(
            EvidenceUnavailableReason::RevisionChanged,
            "1".to_owned(),
            "stale-revision".to_owned(),
        )
    );

    // Expired/removed source: delete dataset row and verify explicit Unavailable.
    let DatasetKey::Csv { id } = &dataset_ref.key else {
        panic!("expected CSV dataset key");
    };
    repo.db()
        .query("DELETE $row RETURN NONE")
        .bind(("row", rid("analysis_dataset", id)))
        .await
        .unwrap()
        .check()
        .unwrap();
    let expired = runs::resolve_evidence(&repo, "owner-a", &scope, "1")
        .await
        .unwrap();
    assert_eq!(
        expired,
        EvidenceResolution::unavailable(
            EvidenceUnavailableReason::SourceExpiredOrRemoved,
            "1".to_owned(),
            dataset_ref.revision,
        )
    );
}

/// Keep multi-GiB scratch space and Python out of ordinary Embedded test runs.
#[tokio::test]
#[ignore = "opt-in independent CSV parser and persisted row comparison"]
async fn csv_independent_parser_comparison() {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Oracle {
        size_bytes: u64,
        sha256: String,
        valid_rows: u64,
        accepted_rows: u64,
        rejected_rows: u64,
        rejected_lines: Vec<u64>,
        rows_sha256: Option<String>,
    }
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/fleetworks_csv_oracle.py");
    for size in [100 * 1024 * 1024_u64, 1024 * 1024 * 1024] {
        for malformed in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("independent.csv");
            let mut command = std::process::Command::new("python3");
            command
                .arg("-B")
                .arg(&script)
                .arg("--output")
                .arg(&path)
                .arg("--bytes")
                .arg(size.to_string());
            if malformed {
                command.arg("--malformed");
            }
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let expected: Oracle = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(expected.size_bytes, size);
            assert!(expected.valid_rows > 0);
            assert_eq!(std::fs::metadata(&path).unwrap().len(), size);
            let upload = CsvUploadRequest::new(
                "Parser comparison".into(),
                expected.sha256.clone(),
                size,
                CsvDelimiter::Comma,
            )
            .unwrap();
            let repo = repo(root.path()).await;
            let owner = "oracle";
            let result = import_csv(
                &repo,
                owner,
                &upload,
                &path,
                Arc::new(AtomicBool::new(false)),
                None,
            )
            .await;
            let (accepted_rows, rejected_lines, rows_sha256) = if malformed {
                let error = result.unwrap_err();
                let Some(CsvImportError::Malformed { line: Some(line) }) =
                    error.downcast_ref::<CsvImportError>()
                else {
                    panic!("expected a rejected record with a physical line for {size} bytes: {error:#}");
                };
                assert!(datasets(&repo, owner)
                    .await
                    .unwrap()
                    .iter()
                    .all(|entry| !matches!(entry.key, DatasetKey::Csv { .. })));
                // This fixture has one malformed record and ingestion stops at its first error.
                (0, vec![*line], None)
            } else {
                let published = result.unwrap();
                assert_eq!(expected.accepted_rows, expected.valid_rows);
                assert_eq!(published.row_count, Some(expected.accepted_rows));
                let scope = AnalysisScope::new(published.key, published.revision);
                let (count, actual) = digest_all_rows(&repo, owner, &scope).await;
                (count, Vec::new(), Some(actual))
            };
            let rejected_rows = rejected_lines.len() as u64;
            assert_eq!(accepted_rows, expected.accepted_rows);
            assert_eq!(rejected_rows, expected.rejected_rows);
            assert_eq!(rejected_lines, expected.rejected_lines);
            assert_eq!(rows_sha256, expected.rows_sha256);
            eprintln!(
                "ING-2 bytes={size} input={} accepted={accepted_rows} rejected={rejected_rows} rows_digest={} rejected_lines={rejected_lines:?}",
                expected.sha256,
                rows_sha256.as_deref().unwrap_or("unpublished")
            );
        }
    }
}
