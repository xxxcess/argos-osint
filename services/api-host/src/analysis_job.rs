//! Run the pinned analysis plan on a leased native Jobs delivery.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use anyhow::Result;
use argos_osint_core::analysis as engine;
use argos_osint_core::embed;
use argos_osint_core::events::Severity;
use argos_osint_core::osint::manual::DurableToolOutcome;
use argos_osint_core::storage::analysis;
use argos_osint_core::storage::job_dispatch::DeliveryLease;
use argos_osint_core::storage::job_resources::{CpuSlice, Grant};
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::tx::TxError;
use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::CoverageMethod;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::RunMode;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageReceipt;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::VerificationReceipt;

const REVISION_UNAVAILABLE_CODE: &str = "analysis_revision_unavailable";
const REVISION_UNAVAILABLE: &str = "Select the current dataset revision and start a new run.";
const TEXT_REVIEW_BUDGET: Duration = Duration::from_millis(500);

struct SourceWindow {
    dataset: DatasetRef,
    rows: Vec<AnalysisRow>,
    total_rows: Option<u64>,
    limit: Option<&'static str>,
}

enum ComputeSource {
    Window(SourceWindow),
    Full(Box<engine::FullSource>),
    Mixed(Box<engine::FullSource>, SourceWindow),
}

fn spawn_analysis_blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> tokio::task::JoinHandle<T> {
    let decoding = engine::decoding();
    tokio::task::spawn_blocking(move || engine::decode_sync(decoding, work))
}

fn interrupted() -> DurableToolOutcome {
    DurableToolOutcome::Failed {
        reason: "analysis_interrupted",
    }
}

fn planned_work(run: &AnalysisRun) -> Option<Vec<usize>> {
    let last_stage = match run.mode {
        RunMode::Stage(stage) => stage,
        RunMode::Continue | RunMode::Full => Stage::Publish,
        _ => return None,
    };
    if run
        .receipts
        .last()
        .is_none_or(|receipt| receipt.stage < last_stage)
        || !run
            .receipts
            .iter()
            .map(|receipt| receipt.stage)
            .eq(Stage::ALL.into_iter().take(run.receipts.len()))
    {
        return None;
    }
    Some(
        run.receipts
            .iter()
            .enumerate()
            .filter_map(|(index, receipt)| {
                (receipt.stage <= last_stage
                    && !matches!(receipt.status, StageStatus::Complete | StageStatus::Skipped))
                .then_some(index)
            })
            .collect(),
    )
}

fn raw_row_bytes(row: &AnalysisRow) -> usize {
    row.id.len() + row.values.iter().flatten().map(String::len).sum::<usize>()
}

async fn read_window(
    repo: &Repository,
    owner: &str,
    scope: &AnalysisScope,
    dataset: DatasetRef,
    cancel: &AtomicBool,
    grant: Option<&Arc<Grant>>,
) -> Result<Option<SourceWindow>> {
    let mut window = SourceWindow {
        total_rows: dataset.row_count,
        dataset,
        rows: Vec::new(),
        limit: None,
    };
    let mut cursor = None;
    let mut used_bytes = 0;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(None);
        }
        let limit =
            analysis::MAX_ANALYSIS_PAGE_ROWS.min(engine::MAX_ANALYSIS_ROWS - window.rows.len());
        let page = analysis::rows(repo, owner, scope, cursor.as_deref(), limit).await?;
        anyhow::ensure!(page.rows.len() <= limit, "analysis_page_limit_exceeded");
        if let Some(total) = page.total_rows {
            anyhow::ensure!(
                window.total_rows.is_none_or(|known| total == known),
                "analysis_source_count_changed"
            );
            window.total_rows = Some(total);
            window.dataset.row_count = Some(total);
        }
        let cpu = CpuSlice::start(grant.map_or(1_000, |grant| grant.checkpoint_cpu()));
        for row in page.rows {
            used_bytes += raw_row_bytes(&row);
            if used_bytes > engine::MAX_ANALYSIS_BYTES {
                window.limit = Some("Reached the 16 MiB source window limit.");
                return Ok(Some(window));
            }
            window.rows.push(row);
        }
        cpu.pace(cancel).await;
        let Some(next) = page.next_cursor else {
            let total = window.rows.len() as u64;
            anyhow::ensure!(
                window.total_rows.is_none_or(|known| total == known),
                "analysis_source_count_changed"
            );
            window.total_rows = Some(total);
            window.dataset.row_count = Some(total);
            break;
        };
        if window.rows.len() == engine::MAX_ANALYSIS_ROWS {
            window.limit = Some("Reached the 4,096-row analysis window limit.");
            break;
        }
        anyhow::ensure!(
            cursor.as_ref() != Some(&next),
            "analysis_page_cursor_repeated"
        );
        cursor = Some(next);
    }
    Ok(Some(window))
}

async fn read_full(
    repo: &Repository,
    owner: &str,
    run: &AnalysisRun,
    dataset: DatasetRef,
    cancel: &Arc<AtomicBool>,
    grant: Option<&Arc<Grant>>,
) -> Result<Option<Box<engine::FullSource>>> {
    let mut total_rows = dataset.row_count;
    let lens = if run.mode == RunMode::Full {
        Lens::Spectrum
    } else {
        run.lens
    };
    let mut source = Box::new(
        engine::FullSource::new_for_lens(&run.scope, dataset, lens).map_err(anyhow::Error::msg)?,
    );
    let mut cursor = None;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(None);
        }
        let page = analysis::rows(
            repo,
            owner,
            &run.scope,
            cursor.as_deref(),
            analysis::MAX_ANALYSIS_PAGE_ROWS,
        )
        .await?;
        if let Some(total) = page.total_rows {
            anyhow::ensure!(
                total_rows.is_none_or(|known| total == known),
                "analysis_source_count_changed"
            );
            total_rows = Some(total);
        }
        let next = page.next_cursor;
        anyhow::ensure!(
            page.rows.len() <= analysis::MAX_ANALYSIS_PAGE_ROWS
                && next
                    .as_ref()
                    .is_none_or(|next| { !page.rows.is_empty() && cursor.as_ref() != Some(next) }),
            "invalid_analysis_source_page"
        );
        let cancel = Arc::clone(cancel);
        let millicores = grant.map_or(1_000, |grant| grant.checkpoint_cpu());
        source = spawn_analysis_blocking(move || -> Result<_> {
            let mut cpu = CpuSlice::start(millicores);
            source
                .observe_page(&page.rows)
                .map_err(anyhow::Error::msg)?;
            cpu.checkpoint(&cancel, millicores);
            Ok(source)
        })
        .await??;
        if let Some(next) = next {
            cursor = Some(next);
        } else {
            anyhow::ensure!(
                total_rows.is_none_or(|total| total == source.rows_read()),
                "analysis_source_count_changed"
            );
            return Ok(Some(source));
        }
    }
}

fn can_scan(run: &AnalysisRun) -> bool {
    (run.mode == RunMode::Full
        || matches!(
            run.lens,
            Lens::Spectrum | Lens::Sentinel | Lens::Ensemble | Lens::Pulse | Lens::ChangeInvestigation
        ))
        // Resume an unfinished older staged run using its original method.
        && !run.receipts.iter().any(|receipt| {
            matches!(receipt.status, StageStatus::Complete | StageStatus::Skipped)
                && receipt.coverage.is_none_or(|coverage| coverage.method == CoverageMethod::Window)
                && (receipt.rows_total.is_some_and(|total| total > receipt.rows_read)
                    || receipt.detail.as_deref().is_some_and(|detail| {
                        detail.contains("source window limit") || detail.contains("analysis window limit")
                    }))
        })
}

async fn read_source(
    repo: &Repository,
    owner: &str,
    run: &AnalysisRun,
    dataset: DatasetRef,
    cancel: &Arc<AtomicBool>,
    grant: Option<&Arc<Grant>>,
) -> Result<Option<ComputeSource>> {
    let can_scan = can_scan(run);
    if can_scan
        && run.mode != RunMode::Full
        && dataset
            .row_count
            .is_some_and(|total| total > engine::MAX_ANALYSIS_ROWS as u64)
    {
        return Ok(read_full(repo, owner, run, dataset, cancel, grant)
            .await?
            .map(ComputeSource::Full));
    }
    match read_window(repo, owner, &run.scope, dataset, cancel, grant).await? {
        Some(window) if can_scan && window.limit.is_some() => {
            let mut pinned = window.dataset.clone();
            pinned.row_count = window.total_rows;
            let Some(source) = read_full(repo, owner, run, pinned, cancel, grant).await? else {
                return Ok(None);
            };
            Ok(Some(if run.mode == RunMode::Full {
                ComputeSource::Mixed(source, window)
            } else {
                ComputeSource::Full(source)
            }))
        }
        Some(window) => Ok(Some(ComputeSource::Window(window))),
        None => Ok(None),
    }
}

fn complete(lease: &DeliveryLease) -> DurableToolOutcome {
    DurableToolOutcome::Complete {
        result_ref: format!("analysis:{}", lease.task.job_id),
    }
}

async fn fail_stage(
    repo: &Repository,
    lease: &DeliveryLease,
    run: &mut AnalysisRun,
    index: Option<usize>,
    reason: &'static str,
    detail: &str,
) -> Result<DurableToolOutcome> {
    if let Some(index) = index {
        let receipt = &mut run.receipts[index];
        receipt.status = StageStatus::Failed;
        receipt.detail = Some(detail.to_owned());
        if receipt.stage == Stage::Verify && reason == REVISION_UNAVAILABLE_CODE {
            receipt
                .verification
                .get_or_insert(VerificationReceipt::NotRun);
        }
    }
    run.status = RunStatus::Failed;
    if !analysis::save_run_for_worker(repo, lease, run, false).await? {
        return Ok(DurableToolOutcome::Stale);
    }
    Ok(DurableToolOutcome::Failed { reason })
}

pub(super) async fn execute(
    repo: &Repository,
    lease: &DeliveryLease,
    cancel: &Arc<AtomicBool>,
    grant: Option<&Arc<Grant>>,
) -> Result<DurableToolOutcome> {
    let Some((owner, run)) = analysis::run_for_worker(repo, &lease.task.job_id).await? else {
        return Ok(DurableToolOutcome::Failed {
            reason: "analysis_plan_missing",
        });
    };
    engine::with_decoding(
        run.decoding,
        Box::pin(execute_plan(repo, lease, cancel, grant, owner, run)),
    )
    .await
}

async fn execute_plan(
    repo: &Repository,
    lease: &DeliveryLease,
    cancel: &Arc<AtomicBool>,
    grant: Option<&Arc<Grant>>,
    owner: String,
    mut run: AnalysisRun,
) -> Result<DurableToolOutcome> {
    let Some(work) = planned_work(&run) else {
        return Ok(DurableToolOutcome::Failed {
            reason: "analysis_plan_invalid",
        });
    };
    if run.scope.validate().is_err() || lease.task.operation != analysis::POOL {
        return Ok(DurableToolOutcome::Failed {
            reason: "analysis_plan_invalid",
        });
    }
    if cancel.load(Ordering::Acquire) {
        return Ok(interrupted());
    }
    let dataset = match analysis::dataset_for_scope(repo, &owner, &run.scope).await {
        Ok(Some(dataset)) => dataset,
        Err(error) if error.downcast_ref::<analysis::ScopeError>().is_none() => return Err(error),
        _ => {
            return fail_stage(
                repo,
                lease,
                &mut run,
                work.first().copied(),
                REVISION_UNAVAILABLE_CODE,
                REVISION_UNAVAILABLE,
            )
            .await;
        }
    };
    if cancel.load(Ordering::Acquire) {
        return Ok(interrupted());
    }
    if work.is_empty() {
        run.status = RunStatus::Completed;
        return match analysis::save_run_for_worker(repo, lease, &run, true).await {
            Ok(true) => Ok(complete(lease)),
            Ok(false) => Ok(DurableToolOutcome::Stale),
            Err(TxError::Abort(code)) if code == analysis::SOURCE_CHANGED => {
                fail_stage(
                    repo,
                    lease,
                    &mut run,
                    None,
                    REVISION_UNAVAILABLE_CODE,
                    REVISION_UNAVAILABLE,
                )
                .await
            }
            Err(error) => Err(error.into()),
        };
    }

    // Reuse the pinned reduction across stages, then verify it against a
    // fresh pass. Detailed windowed algorithms retain their explicit scope.
    let mut source: Option<Arc<ComputeSource>> = None;
    for (position, &index) in work.iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            return Ok(interrupted());
        }
        let started = Instant::now();
        let stage = run.receipts[index].stage;
        run.receipts[index] = StageReceipt::new(stage, StageStatus::Running);
        run.status = RunStatus::Running;
        if !analysis::save_run_for_worker(repo, lease, &run, false).await? {
            return Ok(DurableToolOutcome::Stale);
        }
        let fresh_scan = stage == Stage::Verify
            && matches!(
                source.as_deref(),
                Some(ComputeSource::Full(_) | ComputeSource::Mixed(..))
            );
        if source.is_none() || fresh_scan {
            // Drop the first reduction before allocating a second one.
            drop(source.take());
            let input = match read_source(repo, &owner, &run, dataset.clone(), cancel, grant).await
            {
                Ok(Some(input)) => input,
                Ok(None) => return Ok(interrupted()),
                Err(error) if error.downcast_ref::<analysis::ScopeError>().is_some() => {
                    return fail_stage(
                        repo,
                        lease,
                        &mut run,
                        Some(index),
                        REVISION_UNAVAILABLE_CODE,
                        REVISION_UNAVAILABLE,
                    )
                    .await;
                }
                Err(error) => return Err(error),
            };
            source = Some(Arc::new(input));
        }
        let input = Arc::clone(source.as_ref().expect("the first stage loads its source"));
        let scope = run.scope.clone();
        let lens = run.lens;
        let full = run.mode == RunMode::Full;
        let upstream: Vec<_> = run
            .findings
            .iter()
            .filter(|finding| finding.stage < stage)
            .cloned()
            .collect();
        let millicores = grant.map_or(1_000, |grant| grant.checkpoint_cpu());
        let phase_cancel = Arc::clone(cancel);
        let task = spawn_analysis_blocking(move || {
            let mut cpu = CpuSlice::start(millicores);
            let output = match input.as_ref() {
                ComputeSource::Full(source) => source.run_stage(stage, lens, &upstream),
                ComputeSource::Mixed(source, window) => {
                    let mut output = engine::run_mixed_stage(
                        stage,
                        &scope,
                        &window.dataset,
                        &window.rows,
                        source,
                        &upstream,
                    );
                    if let Some(limit) = window.limit.filter(|_| stage >= Stage::Organize) {
                        let detail = output.receipt.detail.get_or_insert_with(String::new);
                        detail.push_str(" Resolve, Nexus and Oracle use a window. ");
                        detail.push_str(limit);
                    }
                    output
                }
                ComputeSource::Window(input) => {
                    let mut output = if full {
                        engine::run_full_stage(
                            stage,
                            &scope,
                            &input.dataset,
                            &input.rows,
                            input.total_rows,
                            &upstream,
                        )
                    } else {
                        engine::run_stage(
                            stage,
                            lens,
                            &scope,
                            &input.dataset,
                            &input.rows,
                            input.total_rows,
                            &upstream,
                        )
                    };
                    if !full
                        && stage == Stage::Publish
                        && lens == Lens::EntityLinkReview
                        && output.receipt.status == StageStatus::Complete
                        && !phase_cancel.load(Ordering::Acquire)
                    {
                        let review_started = Instant::now();
                        output.findings.extend(engine::text_review::suggest(
                            &scope,
                            &input.dataset,
                            &input.rows,
                            |texts| {
                                embed::embed_ready_batch(texts, || {
                                    cpu.checkpoint(&phase_cancel, millicores);
                                    review_started.elapsed() < TEXT_REVIEW_BUDGET
                                        && !phase_cancel.load(Ordering::Acquire)
                                })
                                .filter(|_| review_started.elapsed() < TEXT_REVIEW_BUDGET)
                            },
                        ));
                    }
                    if let Some(limit) = input.limit {
                        let detail = output.receipt.detail.get_or_insert_with(String::new);
                        if !detail.is_empty() {
                            detail.push(' ');
                        }
                        detail.push_str(limit);
                    }
                    output
                }
            };
            cpu.checkpoint(&phase_cancel, millicores);
            output
        });
        let result = task.await;
        if cancel.load(Ordering::Acquire) {
            return Ok(interrupted());
        }
        let Ok(mut output) = result else {
            return fail_stage(
                repo,
                lease,
                &mut run,
                Some(index),
                "analysis_worker_failed",
                "The analysis computation stopped unexpectedly.",
            )
            .await;
        };
        if output.receipt.stage != stage
            || output.findings.iter().any(|finding| finding.stage != stage)
            || !matches!(
                output.receipt.status,
                StageStatus::Complete | StageStatus::Skipped | StageStatus::Failed
            )
        {
            return fail_stage(
                repo,
                lease,
                &mut run,
                Some(index),
                "analysis_worker_failed",
                "The analysis stage returned an invalid result.",
            )
            .await;
        }
        output.receipt.elapsed_millis =
            Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
        for finding in &mut output.findings {
            if finding.coverage.is_none() {
                finding.coverage = output.receipt.coverage;
            }
            if let Some(provenance) = &mut finding.provenance {
                provenance.owner.clone_from(&owner);
            }
        }
        engine::identify_findings(&run.job_id, &mut output.findings)?;
        let failed = output.receipt.status == StageStatus::Failed;
        let terminal = position + 1 == work.len() && !failed;
        run.status = if failed {
            RunStatus::Failed
        } else if terminal {
            RunStatus::Completed
        } else {
            RunStatus::Running
        };
        run.receipts[index] = output.receipt;
        run.findings.retain(|finding| finding.stage != stage);
        run.findings.extend(output.findings);
        match analysis::save_run_for_worker(repo, lease, &run, terminal).await {
            Ok(true) => {}
            Ok(false) => return Ok(DurableToolOutcome::Stale),
            Err(TxError::Abort(code)) if terminal && code == analysis::SOURCE_CHANGED => {
                run.findings.retain(|finding| finding.stage != stage);
                return fail_stage(
                    repo,
                    lease,
                    &mut run,
                    Some(index),
                    REVISION_UNAVAILABLE_CODE,
                    REVISION_UNAVAILABLE,
                )
                .await;
            }
            Err(error) => return Err(error.into()),
        }
        let receipt = &run.receipts[index];
        crate::setup_jobs::record_job_event(
            repo,
            &lease.task,
            if failed {
                Severity::Error
            } else {
                Severity::Info
            },
            "analysis.stage_finished",
            format!(
                "{} {} after reading {} source rows.",
                stage.label(),
                receipt.status.label().to_lowercase(),
                receipt.rows_read
            ),
        )
        .await;
        if failed {
            return Ok(DurableToolOutcome::Failed {
                reason: "analysis_stage_failed",
            });
        }
    }
    Ok(complete(lease))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fleetworks_contracts::analysis::DatasetKey;
    use fleetworks_contracts::analysis::Lens;

    #[test]
    fn full_batch_scans_unless_resuming_a_truncated_legacy_run() {
        let mut run = AnalysisRun::new(
            "fixture".into(),
            AnalysisScope::new(DatasetKey::Actors, "revision-1".into()),
            Lens::Nexus,
            RunMode::Full,
        );
        assert!(can_scan(&run));
        let mut receipt = StageReceipt::new(Stage::Analyze, StageStatus::Complete);
        receipt.rows_read = 48_000;
        receipt.rows_total = Some(48_000);
        receipt.coverage = Some(fleetworks_contracts::analysis::AnalysisCoverage::new(
            CoverageMethod::Mixed,
            receipt.rows_read,
            receipt.rows_total,
        ));
        receipt.detail = Some("Reached the 16 MiB source window limit.".into());
        run.receipts = vec![receipt];
        assert!(can_scan(&run));
        run.receipts[0].coverage = None;
        run.receipts[0].rows_read = 100;
        assert!(!can_scan(&run));
    }

    #[test]
    fn stage_only_recovers_unfinished_work_and_leaves_later_stages_unplanned() {
        let mut run = AnalysisRun::new(
            "fixture".into(),
            AnalysisScope::new(DatasetKey::Actors, "revision-1".into()),
            Lens::Nexus,
            RunMode::Stage(Stage::Organize),
        );
        run.receipts = Stage::ALL
            .into_iter()
            .map(|stage| {
                StageReceipt::new(
                    stage,
                    match stage {
                        Stage::Ingest => StageStatus::Complete,
                        Stage::Extract => StageStatus::Skipped,
                        Stage::Vet => StageStatus::Running,
                        _ => StageStatus::Pending,
                    },
                )
            })
            .collect();
        assert_eq!(planned_work(&run), Some(vec![2, 3]));
        run.mode = RunMode::Continue;
        assert_eq!(planned_work(&run), Some(vec![2, 3, 4, 5, 6]));
        run.mode = RunMode::Stage(Stage::Ingest);
        assert_eq!(planned_work(&run), Some(Vec::new()));
        run.receipts[0].status = StageStatus::Pending;
        assert_eq!(planned_work(&run), Some(vec![0]));
        run.receipts.swap(1, 2);
        assert_eq!(planned_work(&run), None);
    }
}
