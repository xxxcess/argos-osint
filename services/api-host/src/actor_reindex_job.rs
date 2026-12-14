//! Real Jobs consumer: durable index progress owns completion, not HTTP return.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use argos_osint_core::events::Severity;
use argos_osint_core::jobs_view::progress_percentage;
use argos_osint_core::osint::manual::DurableToolOutcome;
use argos_osint_core::storage::actor_search_outbox;
use argos_osint_core::storage::jobs::ClaimedTask;
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::setup_jobs;

const PROGRESS_LOG_INTERVAL: Duration = Duration::from_secs(10);

pub(super) async fn execute(
    repo: &Repository,
    claimed: &ClaimedTask,
    cancel: &AtomicBool,
) -> anyhow::Result<DurableToolOutcome> {
    actor_search_outbox::request_rebuild(repo, claimed).await?;
    let mut reported: Option<(String, u64, Option<u64>)> = None;
    let mut last_logged_at: Option<Instant> = None;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(DurableToolOutcome::Failed {
                reason: "actor_reindex_interrupted",
            });
        }
        let progress = actor_search_outbox::observe_rebuild(repo, &claimed.job_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("durable actor reindex request missing"))?;
        let scanned = u64::try_from(progress.scanned)?;
        let complete = progress.phase == "completed";
        let failed = !complete && !progress.reason_code.is_empty();
        let phase = format!("Actor index {}", progress.phase);
        let total = progress.scan_total();
        let current = (progress.phase.clone(), scanned, total);
        let changed = reported.as_ref() != Some(&current);
        if changed {
            if let Some(total) = total {
                setup_jobs::record_progress(repo, claimed, &phase, scanned, total).await?;
            } else {
                setup_jobs::record_progress_unknown_total(repo, claimed, &phase, scanned).await?;
            }
        }
        let phase_changed = reported
            .as_ref()
            .is_none_or(|(last_phase, ..)| last_phase != &progress.phase);
        if complete
            || failed
            || phase_changed
            || changed && last_logged_at.is_none_or(|at| at.elapsed() >= PROGRESS_LOG_INTERVAL)
        {
            let measured = total.and_then(|total| {
                progress_percentage(scanned, total).map(|percent| (total, percent))
            });
            let message = match measured {
                Some((total, percent)) => {
                    format!("{phase}. {scanned} of {total} actor rows scanned ({percent}%).")
                }
                None if complete => format!("{phase}. {scanned} actor rows scanned."),
                None => format!("{phase}. {scanned} actor rows scanned. Total is unavailable."),
            };
            crate::setup_jobs::record_job_event(
                repo,
                claimed,
                if failed {
                    Severity::Error
                } else {
                    Severity::Info
                },
                "worker.progress",
                message,
            )
            .await;
            last_logged_at = Some(Instant::now());
        }
        if complete {
            let result = fleetworks_contracts::readiness::ActorReindexResult::new(
                (!progress.original_job_id.is_empty()).then(|| progress.original_job_id.clone()),
                (!progress.replacement_generation.is_empty())
                    .then(|| progress.replacement_generation.clone()),
                u64::try_from(progress.barrier).ok(),
                scanned,
                true,
            );
            setup_jobs::record_result(repo, claimed, &serde_json::to_value(result)?).await?;
            return Ok(DurableToolOutcome::Complete {
                result_ref: format!("actor-index:{}", progress.replacement_generation),
            });
        }
        if failed {
            return Ok(DurableToolOutcome::Failed {
                reason: "actor_reindex_correction_required",
            });
        }
        reported = Some(current);
        // The outer durable delivery owns queue/job renewals and cancellation.
        // No source transaction or independent lease is held during this wait.
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
