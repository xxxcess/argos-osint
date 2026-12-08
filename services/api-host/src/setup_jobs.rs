//! Domain execution adapter for actually claimed durable setup tasks.
//!
//! The existing queue/dispatcher owns delivery/renewal/cancellation/terminal
//! status. This module neither spawns a process nor runs Compose. The caller
//! must signal cancellation and retain this future until the domain work stops.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use argos_osint_api::datasets::DatasetStore;
#[cfg(test)]
use argos_osint_core::actor_catalog::Actor;
use argos_osint_core::events::NewEvent;
use argos_osint_core::events::Severity;
use argos_osint_core::jobs_view;
use argos_osint_core::storage::actor_catalog;
use argos_osint_core::storage::actor_search_outbox;
use argos_osint_core::storage::event_log;
use argos_osint_core::storage::job_resources::Grant;
use argos_osint_core::storage::jobs;
use argos_osint_core::storage::jobs::ClaimedTask;
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::setup_jobs;
use chrono::Utc;
use fleetworks_contracts::readiness::DatasetRef;
use fleetworks_contracts::readiness::MaintenanceOperation;
use fleetworks_contracts::resource_admission::ResourceVector;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;

#[path = "native_bulk_pressure.rs"]
mod bulk_pressure;

/// Complete means the domain operation completed, not model activation or index visibility.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum SetupOutcome {
    Complete,
    Interrupted,
    Pressure {
        reason: &'static str,
        event: PressureEvent,
    },
}

/// Timing and progress observed by this seed attempt before its cleanup.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PressureEvent {
    pub(crate) observed_at_ms: i64,
    pub(crate) committed_new_rows: bool,
}

pub(crate) const SEED_PRESSURE_LIMIT: Duration = Duration::from_secs(30 * 60);

pub(crate) fn seed_pressure_age(since_ms: i64, now_ms: i64) -> Duration {
    Duration::from_millis(now_ms.saturating_sub(since_ms).max(0) as u64)
}

/// Bounded public Jobs diagnostics; never return raw parser text, paths or IDs.
pub(crate) fn safe_failure_reason(error: &anyhow::Error) -> &'static str {
    for cause in error.chain() {
        match cause.to_string().as_str() {
            "worker_bulk_cancelled" => return "setup_interrupted",
            "worker_memory_pressure" => return "setup_worker_memory_pressure",
            "worker_workspace_disk_pressure" => return "setup_worker_disk_pressure",
            "worker_pressure_unknown" => return "setup_worker_pressure_unavailable",
            "worker_pressure_timeout" => return "setup_worker_pressure_timeout",
            "worker_parse_resource_budget"
            | "worker_seed_resource_budget"
            | "worker_training_resource_budget" => return "setup_worker_resource_pressure",
            "worker_parser_headroom_budget" => return "setup_worker_parser_headroom",
            "actor_parse_memory_budget"
            | "actor_parse_raw_record_budget"
            | "actor_parse_row_budget"
            | "actor_parse_identity_expansion_budget"
            | "actor_spool_frame_budget"
            | "actor_spool_byte_budget"
            | "actor_seed_batch_budget"
            | "actor_seed_count_changed" => return "setup_dataset_resource_budget",
            _ => (),
        }
    }
    "native_domain_operation_failed"
}

pub(crate) fn is_worker_pressure_failure(reason: &str) -> bool {
    matches!(
        reason,
        "setup_worker_memory_pressure"
            | "setup_worker_disk_pressure"
            | "setup_worker_pressure_unavailable"
            | "setup_worker_parser_headroom"
    )
}

/// Best-effort operational summary write so worker milestones appear in Logs.
pub(crate) async fn record_job_event(
    repo: &Repository,
    task: &ClaimedTask,
    severity: Severity,
    event_type: &str,
    message: impl Into<String>,
) {
    let event = NewEvent {
        severity: Some(severity),
        app: jobs::job_app(&task.operation).to_owned(),
        event_type: event_type.to_owned(),
        message: message.into(),
        job_id: task.job_id.clone(),
        task_id: task.id.clone(),
        ..NewEvent::default()
    };
    if let Err(error) = event_log::record_event(repo.db(), &event).await {
        tracing::warn!(
            code = "worker_event_log_unavailable",
            job_id = %task.job_id,
            error = %error,
            "Operational event summary could not be recorded"
        );
    }
}

/// Bound spool expansion and parser/writer working sets before claiming a seed.
pub(crate) async fn seed_resource_demand(
    repo: &Repository,
    job_id: &str,
    input_hash: &str,
) -> anyhow::Result<ResourceVector> {
    let payload = match setup_jobs::payload(repo, job_id, input_hash).await {
        Ok(payload) => Some(payload),
        // Let the normal worker finish a malformed/missing payload with its
        // established failure reason rather than endlessly deferring delivery.
        Err(argos_osint_core::storage::tx::TxError::Abort(_)) => None,
        Err(error) => return Err(error.into()),
    };
    Ok(bulk_pressure::seed_resource_demand(
        payload
            .and_then(|payload| payload.dataset)
            .map_or(0, |dataset| dataset.size_bytes),
    ))
}

/// Execution-host admission state for one claimed maintenance delivery.
pub(crate) struct ExecutionAdmission<'a> {
    pub(crate) embedded: bool,
    pub(crate) previous_pressure_since_ms: Option<i64>,
    pub(crate) grant: Option<&'a Arc<Grant>>,
}

pub(crate) async fn execute(
    repo: &Repository,
    workspace: PathBuf,
    store: &DatasetStore,
    task: &ClaimedTask,
    cancel: Arc<AtomicBool>,
    admission: ExecutionAdmission<'_>,
) -> anyhow::Result<SetupOutcome> {
    let payload = setup_jobs::payload(repo, &task.job_id, &task.input_hash).await?;
    anyhow::ensure!(
        setup_jobs::operation_name(payload.operation) == task.operation
            && task.pool == task.operation,
        "setup_dispatch_operation_mismatch"
    );
    let dataset = payload
        .dataset
        .ok_or_else(|| anyhow::anyhow!("setup_dataset_required"))?;
    let path = store
        .path_for_job(repo, &task.job_id, &dataset)
        .await
        .context("setup_dataset_unavailable")?;
    let reclaim_unused_memory =
        admission.embedded && payload.operation == MaintenanceOperation::SeedActors;
    let started = Instant::now();
    // Read on every admission poll, not copied: a raised memory budget must
    // reach a seed that is already waiting.
    let resources = || {
        reclaim_unused_memory
            .then(|| store.embedded_resources())
            .flatten()
    };
    let required_retained_bytes = if payload.operation == MaintenanceOperation::SeedActors {
        let checkpoint_total =
            setup_jobs::actor_seed_checkpoint(repo, &task.job_id, &dataset.sha256)
                .await
                .ok()
                .flatten()
                .and_then(|checkpoint| u64::try_from(checkpoint.total).ok());
        bulk_pressure::seed_required_retained_bytes(checkpoint_total, dataset.size_bytes)
    } else {
        0
    };
    let budget = if let Some(grant) = admission.grant {
        let allocation = resources().context("embedded resource allocation missing")?;
        Ok(bulk_pressure::ParserBudget::with_grant(
            allocation,
            Arc::clone(grant),
        ))
    } else {
        bulk_pressure::await_admission(
            repo,
            task,
            &workspace,
            &cancel,
            bulk_pressure::Admission::new(reclaim_unused_memory, required_retained_bytes),
            resources,
            admission.previous_pressure_since_ms,
        )
        .await
    };
    if reclaim_unused_memory {
        report_seed_phase("admission", started);
    }
    let budget = budget?;
    match payload.operation {
        MaintenanceOperation::SeedActors => {
            seed(repo, task, workspace, path, dataset, budget, cancel).await
        }
        // Reindex belongs to the actual index coordinator, not CSV ingestion.
        _ => anyhow::bail!("setup_operation_requires_its_own_consumer"),
    }
}

struct VerifiedReader {
    file: File,
    hash: Sha256,
    size: u64,
    limit: u64,
}

impl Read for VerifiedReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let length = self.file.read(buffer)?;
        self.size = self
            .size
            .checked_add(length as u64)
            .ok_or_else(|| std::io::Error::other("dataset_size_exceeded"))?;
        if self.size > self.limit {
            return Err(std::io::Error::other("dataset_size_exceeded"));
        }
        self.hash.update(&buffer[..length]);
        Ok(length)
    }
}

fn verified_reader(path: &Path, dataset: &DatasetRef) -> anyhow::Result<VerifiedReader> {
    let metadata = std::fs::symlink_metadata(path)?;
    anyhow::ensure!(
        metadata.is_file()
            && !metadata.file_type().is_symlink()
            && metadata.len() == dataset.size_bytes,
        "setup_dataset_changed"
    );
    let file = File::open(path)?;
    let opened = file.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        anyhow::ensure!(
            (metadata.dev(), metadata.ino()) == (opened.dev(), opened.ino()),
            "setup_dataset_changed"
        );
    }
    Ok(VerifiedReader {
        file,
        hash: Sha256::new(),
        size: 0,
        limit: setup_jobs::dataset_limit(dataset.kind),
    })
}

fn verify_complete(reader: VerifiedReader, dataset: &DatasetRef) -> anyhow::Result<()> {
    anyhow::ensure!(
        reader.size == dataset.size_bytes
            && format!("{:x}", reader.hash.finalize()) == dataset.sha256.to_ascii_lowercase(),
        "setup_dataset_hash_mismatch"
    );
    Ok(())
}

#[cfg(test)]
fn read_actors(path: &Path, dataset: &DatasetRef) -> anyhow::Result<Vec<Actor>> {
    let mut reader = verified_reader(path, dataset)?;
    let actors = argos_osint_core::actor_catalog::read_bounded(
        &mut reader,
        &Default::default(),
        &AtomicBool::new(false),
        |_| Ok(()),
    )?;
    verify_complete(reader, dataset)?;
    Ok(actors)
}

async fn check_shared_seed_pressure(repo: &Repository) -> anyhow::Result<()> {
    let Some(observation) = actor_search_outbox::observe(repo)
        .await?
        .filter(|observation| observation.pressure_paused)
    else {
        return Ok(());
    };
    // Physical pressure from the co-located index describes the seed worker too.
    match observation.pressure_reason.as_str() {
        // The index already yielded to this seed. Give it one cooldown to
        // release, and fail only if the pressure outlives that.
        actor_search_outbox::UPSTREAM_PRIORITY => {
            match actor_search_outbox::persisted_upstream_pressure(repo, chrono::Utc::now()).await?
            {
                Some(actor_search_outbox::TightResource::Memory) => {
                    anyhow::bail!("worker_memory_pressure")
                }
                Some(actor_search_outbox::TightResource::Disk) => {
                    anyhow::bail!("worker_workspace_disk_pressure")
                }
                None => Ok(()),
            }
        }
        "memory_high_water" => anyhow::bail!("worker_memory_pressure"),
        "disk_high_water" => anyhow::bail!("worker_workspace_disk_pressure"),
        "pressure_measurement_unavailable" | "resource_measurement_unavailable" => {
            anyhow::bail!("worker_pressure_unknown")
        }
        _ => Ok(()),
    }
}

fn report_seed_phase(phase: &'static str, started: Instant) {
    tracing::debug!(
        code = "embedded_actor_seed_phase_elapsed",
        phase,
        elapsed_us = started.elapsed().as_micros() as u64,
    );
}

fn percentage_suffix(percentage: Option<u8>) -> String {
    percentage.map_or_else(String::new, |percentage| format!(" ({percentage}%)"))
}

async fn report_seed_failure(
    repo: &Repository,
    task: &ClaimedTask,
    dataset: &DatasetRef,
    published: Option<(u64, u64)>,
    error: &anyhow::Error,
) {
    let Ok(Some(checkpoint)) =
        setup_jobs::actor_seed_checkpoint(repo, &task.job_id, &dataset.sha256).await
    else {
        return;
    };
    // A paused source has its own action receipt. The progress and result writers
    // both require the worker's current lease.
    if checkpoint.status != "failed" {
        return;
    }
    let (Ok(done), Ok(total)) = (
        u64::try_from(checkpoint.processed),
        u64::try_from(checkpoint.total),
    ) else {
        return;
    };
    let Some(percentage) = jobs_view::progress_percentage(done, total) else {
        return;
    };
    if Some((done, total)) != published {
        let _ = setup_jobs::record_progress(repo, task, "Seed incomplete", done, total).await;
    }
    if setup_jobs::record_result(
        repo,
        task,
        &json!({
            "operation": "actor_seed",
            "dataset_sha256": dataset.sha256,
            "processed": done,
            "total": total,
            "database_seeded": false,
        }),
    )
    .await
    .is_ok()
    {
        record_job_event(
            repo,
            task,
            Severity::Error,
            "worker.error",
            format!(
                "Actor seed stopped at {done} / {total} committed rows ({percentage}%): {}",
                safe_failure_reason(error)
            ),
        )
        .await;
    }
}

/// The Logs line for a seed that stopped before its source lease, if any.
fn validation_stop_line(error: &anyhow::Error, cancelled: bool) -> Option<String> {
    let code = safe_failure_reason(error);
    (code != "setup_interrupted" && !cancelled)
        .then(|| format!("Actor seed stopped during validation: {code}"))
}

fn seed_failure(error: anyhow::Error, event: PressureEvent) -> anyhow::Result<SetupOutcome> {
    let reason = safe_failure_reason(&error);
    if is_worker_pressure_failure(reason) {
        return Ok(SetupOutcome::Pressure { reason, event });
    }
    Err(error)
}

struct SeedProgress {
    initial_rows: AtomicUsize,
    committed_new_rows: AtomicBool,
}

impl SeedProgress {
    fn new() -> Self {
        Self {
            initial_rows: AtomicUsize::new(usize::MAX),
            committed_new_rows: AtomicBool::new(false),
        }
    }

    fn observe(&self, processed: usize) {
        // The first report is the retained cursor, before this attempt commits.
        let initial = self.initial_rows.compare_exchange(
            usize::MAX,
            processed,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
        if initial.is_err_and(|initial| processed > initial) {
            self.committed_new_rows.store(true, Ordering::Relaxed);
        }
    }

    fn pressure_event(&self, observed_at_ms: i64) -> PressureEvent {
        PressureEvent {
            observed_at_ms,
            committed_new_rows: self.committed_new_rows.load(Ordering::Relaxed),
        }
    }
}

async fn seed(
    repo: &Repository,
    task: &ClaimedTask,
    workspace: PathBuf,
    path: PathBuf,
    dataset: DatasetRef,
    budget: bulk_pressure::ParserBudget,
    cancel: Arc<AtomicBool>,
) -> anyhow::Result<SetupOutcome> {
    let execution = actor_catalog::SeedExecution::from_claimed(repo, task, &cancel).await?;
    let seed_progress = SeedProgress::new();
    let selected = dataset.clone();
    let started = Instant::now();
    let validated = tokio::task::spawn_blocking({
        let cancel = Arc::clone(&cancel);
        let workspace = workspace.clone();
        let budget = budget.clone();
        move || bulk_pressure::scan_actors_checked(&path, &selected, &workspace, &budget, &cancel)
    })
    .await;
    report_seed_phase("csv_spool_validation", started);
    let validated = match validated
        .map_err(anyhow::Error::from)
        .and_then(|result| result)
    {
        Ok(validated) => validated,
        Err(error) => {
            let event = seed_progress.pressure_event(Utc::now().timestamp_millis());
            // Validation runs before the source lease, so no checkpoint moved
            // and report_seed_failure has nothing to report.
            if let Some(line) = validation_stop_line(&error, cancel.load(Ordering::Acquire)) {
                record_job_event(repo, task, Severity::Error, "worker.error", line).await;
            }
            return seed_failure(error, event);
        }
    };
    if cancel.load(Ordering::Acquire) {
        return Ok(SetupOutcome::Interrupted);
    }
    let total = validated.total;
    let started = Instant::now();
    record_job_event(
        repo,
        task,
        Severity::Info,
        "worker.progress",
        format!("Validated actor catalog dataset ({total} records)"),
    )
    .await;
    report_seed_phase("job_log", started);
    let (send_batch, batches) = mpsc::channel(1);
    let producer = tokio::task::spawn_blocking({
        let cancel = Arc::clone(&cancel);
        let workspace = workspace.clone();
        let budget = budget.clone();
        move || {
            bulk_pressure::produce_actor_batches(
                validated, &workspace, &budget, &cancel, send_batch,
            )
        }
    });
    let batches = futures_util::stream::unfold(batches, |mut receiver| async move {
        receiver.recv().await.map(|batch| (batch, receiver))
    });
    let (report, mut receive) = mpsc::channel(1);
    let checkpoint = &seed_progress;
    let mut operation = Box::pin(actor_catalog::seed_actors_stream_claimed(
        repo,
        total,
        batches,
        &execution,
        &cancel,
        move |progress| {
            checkpoint.observe(progress.processed);
            let _ = report.try_send(progress);
        },
    ));
    let mut last_logged_bucket = None;
    let mut last_logged_at: Option<Instant> = None;
    let mut last_published: Option<(Instant, (u64, u64))> = None;
    let mut last_batch_at = Instant::now();
    let progress_publish_interval = Duration::from_secs(10);
    let pressure_interval = Duration::from_secs(5);
    let mut pressure_tick = tokio::time::interval(pressure_interval);
    pressure_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut pressure_observed_at_ms = None;
    let complete = loop {
        tokio::select! {
            result=&mut operation=>break result,
            _ = pressure_tick.tick(), if budget.has_co_located_index() => {
                if last_batch_at.elapsed() < pressure_interval {
                    continue;
                }
                // While the shared guard is paused, the source future can
                // wait indefinitely without sending another Progress event.
                if let Err(error) = check_shared_seed_pressure(repo).await {
                    pressure_observed_at_ms = Some(Utc::now().timestamp_millis());
                    argos_osint_core::cancellation::cancel_with_notify(&cancel);
                    let _ = operation.as_mut().await;
                    break Err(error);
                }
            }
            Some(progress)=receive.recv()=>{
                last_batch_at = Instant::now();
                let observation=tokio::task::spawn_blocking({let workspace=workspace.clone();let budget=budget.clone();move||budget.check_running(&workspace)}).await;
                if let Err(error) = observation.map_err(anyhow::Error::from).and_then(|result| result) {
                    pressure_observed_at_ms = Some(Utc::now().timestamp_millis());
                    argos_osint_core::cancellation::cancel_with_notify(&cancel);
                    let _=operation.as_mut().await;
                    break Err(error);
                }
                let done = progress.processed as u64;
                let total = progress.total as u64;
                // The source has already persisted its exact checkpoint.
                // Coalesce the separate Jobs display counter during active work.
                if last_published.is_none_or(|(at, _)| at.elapsed() >= progress_publish_interval) {
                    let started = Instant::now();
                    let published = setup_jobs::record_progress(repo, task, "Seeding actors", done, total).await;
                    report_seed_phase("job_progress", started);
                    if let Err(error) = published {
                        argos_osint_core::cancellation::cancel_with_notify(&cancel);
                        // Retain the source future so owner-conditional partial
                        // cleanup closes only its already committed causal range.
                        let _=operation.as_mut().await;
                        break Err(error.into());
                    }
                    last_published = Some((Instant::now(), (done, total)));
                }
                let percentage = jobs_view::progress_percentage(done, total);
                let bucket = percentage.map(|percentage| percentage / 10);
                if bucket > last_logged_bucket
                    || last_logged_at.is_none_or(|at| at.elapsed() >= progress_publish_interval)
                {
                    let label = if last_logged_at.is_none() {
                        "Seeding actors started"
                    } else {
                        "Seeding actors"
                    };
                    let suffix = percentage_suffix(percentage);
                    let message = format!("{label}: {done} / {total}{suffix}");
                    let started = Instant::now();
                    last_logged_bucket = bucket;
                    last_logged_at = Some(started);
                    record_job_event(repo, task, Severity::Info, "worker.progress", message).await;
                    report_seed_phase("job_log", started);
                }
            }
        }
    };
    let observed_at_ms = pressure_observed_at_ms.unwrap_or_else(|| Utc::now().timestamp_millis());
    if complete.is_err() {
        argos_osint_core::cancellation::cancel_with_notify(&cancel);
    }
    // Dropping the completed source future closes its bounded receiver before
    // joining, so a blocked producer always wakes on failure/cancellation.
    drop(operation);
    let produced = producer.await;
    let complete = match complete {
        Ok(complete) => complete,
        Err(error) => {
            let event = seed_progress.pressure_event(observed_at_ms);
            let published = last_published.map(|(_, counts)| counts);
            report_seed_failure(repo, task, &dataset, published, &error).await;
            return seed_failure(error, event);
        }
    };
    if let Err(error) = produced
        .context("actor batch producer stopped")
        .and_then(|result| result)
    {
        return seed_failure(
            error,
            seed_progress.pressure_event(Utc::now().timestamp_millis()),
        );
    }
    let _ = tokio::task::spawn_blocking(move || budget.release_seed_allocations()).await;
    let phase = if complete.complete {
        "Database seeded"
    } else {
        "Seed incomplete"
    };
    let done = complete.processed as u64;
    let total = complete.total as u64;
    let started = Instant::now();
    let published = setup_jobs::record_progress(repo, task, phase, done, total).await;
    report_seed_phase("final_progress", started);
    published?;
    setup_jobs::record_result(repo,task,&json!({"operation":"actor_seed","dataset_sha256":dataset.sha256,"processed":complete.processed,"total":complete.total,"aliases":complete.aliases,"database_seeded":complete.complete,"actor_search_state":"not_observed"})).await?;
    let suffix = percentage_suffix(jobs_view::progress_percentage(done, total));
    record_job_event(
        repo,
        task,
        if complete.complete {
            Severity::Info
        } else {
            Severity::Warn
        },
        "worker.progress",
        format!(
            "{phase}: {done} / {total} actors{suffix} ({} aliases)",
            complete.aliases
        ),
    )
    .await;
    Ok(if complete.complete {
        SetupOutcome::Complete
    } else {
        SetupOutcome::Interrupted
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fleetworks_contracts::readiness::DatasetKind;

    #[test]
    fn worker_failure_diagnostics_preserve_known_budgets_without_exposing_input() {
        assert_eq!(
            safe_failure_reason(&anyhow::anyhow!("worker_seed_resource_budget")),
            "setup_worker_resource_pressure"
        );
        assert_eq!(
            safe_failure_reason(
                &anyhow::anyhow!("actor_parse_memory_budget").context("bounded parser stopped")
            ),
            "setup_dataset_resource_budget"
        );
        assert_eq!(
            safe_failure_reason(&anyhow::anyhow!(
                "synthetic private path /not-for-job-output"
            )),
            "native_domain_operation_failed"
        );
    }

    #[test]
    fn validation_stop_line_names_the_bounded_code_and_skips_interruptions() {
        assert_eq!(
            validation_stop_line(
                &anyhow::anyhow!("actor_parse_memory_budget")
                    .context("worker_parser_headroom_budget"),
                false
            )
            .as_deref(),
            Some("Actor seed stopped during validation: setup_worker_parser_headroom")
        );
        assert_eq!(
            validation_stop_line(&anyhow::anyhow!("/private/path row 7"), false).as_deref(),
            Some("Actor seed stopped during validation: native_domain_operation_failed"),
            "raw parser text never reaches Logs"
        );
        assert_eq!(
            validation_stop_line(&anyhow::anyhow!("worker_bulk_cancelled"), false),
            None
        );
        assert_eq!(
            validation_stop_line(&anyhow::anyhow!("actor_parse_cancelled"), true),
            None
        );
    }

    #[test]
    fn retained_cursor_and_validation_do_not_reset_pressure() {
        let progress = SeedProgress::new();
        assert!(!progress.pressure_event(1000).committed_new_rows);
        progress.observe(140);
        progress.observe(140);
        assert!(!progress.pressure_event(2000).committed_new_rows);
        progress.observe(142);
        assert!(progress.pressure_event(3000).committed_new_rows);
    }

    #[test]
    fn physical_seed_failures_keep_safe_distinct_retry_reasons() {
        for (code, reason) in [
            ("worker_memory_pressure", "setup_worker_memory_pressure"),
            (
                "worker_workspace_disk_pressure",
                "setup_worker_disk_pressure",
            ),
            (
                "worker_pressure_unknown",
                "setup_worker_pressure_unavailable",
            ),
            (
                "worker_parser_headroom_budget",
                "setup_worker_parser_headroom",
            ),
        ] {
            assert_eq!(safe_failure_reason(&anyhow::anyhow!(code)), reason);
            assert!(is_worker_pressure_failure(reason));
        }
        assert!(!is_worker_pressure_failure("setup_dataset_resource_budget"));
    }

    #[test]
    fn actor_parse_hashes_the_same_bytes_it_parses_and_refuses_changed_content() {
        let root = tempfile::tempdir().expect("temporary fixture");
        let path = root.path().join("catalog.csv");
        let bytes=b"actor_id,actor_name,actor_type,aliases,name_normalized\nsynthetic-1,Harbor Union,organization,[],harbor union\n";
        std::fs::write(&path, bytes).expect("synthetic catalog");
        let reference = DatasetRef::new(
            "dataset-fixture".into(),
            DatasetKind::ActorCatalog,
            format!("{:x}", Sha256::digest(bytes)),
            bytes.len() as u64,
        )
        .expect("dataset reference");
        assert_eq!(
            read_actors(&path, &reference).expect("exact catalog").len(),
            1
        );
        let mut changed = bytes.to_vec();
        changed[75] ^= 1;
        std::fs::write(&path, changed).expect("changed exact-size fixture");
        assert!(read_actors(&path, &reference).is_err());
    }
}
