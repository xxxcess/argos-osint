//! Worker-local memory/disk gate for bulk setup only. Included as a child of
//! setup_jobs after its compiling checkpoint; Tools never calls this gate.

use std::fs::File;
use std::io::BufReader;
use std::io::BufWriter;
use std::io::Read;
use std::io::Seek;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use anyhow::ensure;
use anyhow::Result;
use argos_osint_core::actor_catalog::Actor;
use argos_osint_core::actor_catalog::ActorReadLimits;
use argos_osint_core::events::Severity;
use argos_osint_core::hardware::process_resident_bytes;
use argos_osint_core::storage::actor_search_outbox;
use argos_osint_core::storage::job_resources::{CpuSlice, Grant};
use argos_osint_core::storage::jobs::ClaimedTask;
use argos_osint_core::storage::repo::Repository;
use argos_osint_core::storage::setup_jobs;
use fleetworks_contracts::actor_index::ActorIndexLimits;
use fleetworks_contracts::embedded_resources::ResourceAllocation;
use fleetworks_contracts::readiness::DatasetRef;
use fleetworks_contracts::resource_admission::ResourceVector;
#[cfg(feature = "embedded")]
use fleetworks_search_index::pressure::release_unused_heap;

#[derive(Clone, Copy, Debug)]
pub(super) struct Measurement {
    resident_bytes: Option<u64>,
    workspace_free_bytes: Option<u64>,
}

#[derive(Default)]
pub(super) struct Admission {
    memory_paused: bool,
    disk_paused: bool,
    cooldown_until: Option<Instant>,
    reclaim_unused_memory: bool,
    spool_budget_bytes: Option<u64>,
    /// Retained bytes the scan needs; see `seed_required_retained_bytes`.
    required_retained_bytes: u64,
}

/// Smallest parser budget any bulk operation is admitted with.
const MIN_PARSER_RETAINED_BYTES: u64 = 8 * 1024 * 1024;
/// CSV bytes per row when no checkpoint has counted the rows yet.
const SEED_ROW_BYTES_GUESS: u64 = 64;
/// Longest source ID the estimate assumes (a canonical UUID); longer IDs make
/// the real need exceed the estimate.
const SEED_ID_BYTES_BOUND: u64 = 36;
/// Worst-case retained bytes per row of the parser's source-ID set (#91's
/// `SourceIds::retained_bytes`): the arena (ID bytes) and the `u32` end offset
/// each sit in a `Vec` that can hold up to twice its length, and the
/// fingerprint table costs 9 bytes per bucket at up to 16/7 buckets per row.
const SEED_ID_SET_ROW_BYTES: u64 = 2 * (SEED_ID_BYTES_BOUND + 4) + 21;
/// Room for the current actor and normalization buffers beside the ID set.
const SEED_RETAINED_MARGIN_BYTES: u64 = 1024 * 1024;

/// Retained bytes the seed scan needs before it starts, so admission can wait
/// for headroom instead of letting the scan fail partway.
///
/// Rows come from the checkpoint `total` when one exists, else from
/// `dataset_size_bytes / 64`, and never exceed the parser's row limit: a file
/// with more rows fails validation instead of retaining them. The result is
/// also capped at the parser's default budget, which admission can never exceed.
// shortcut: assumes source IDs of at most 36 bytes and copies #91's charge
// as a constant. Store the measured `peak_retained_bytes` on the checkpoint
// and use it here once a catalog with longer IDs appears.
pub(super) fn seed_required_retained_bytes(
    checkpoint_total: Option<u64>,
    dataset_size_bytes: u64,
) -> u64 {
    let rows = checkpoint_total
        .filter(|total| *total > 0)
        .unwrap_or(dataset_size_bytes / SEED_ROW_BYTES_GUESS)
        .min(ActorReadLimits::default().max_rows as u64);
    rows.saturating_mul(SEED_ID_SET_ROW_BYTES)
        .saturating_add(SEED_RETAINED_MARGIN_BYTES)
        .min(ActorReadLimits::default().max_retained_bytes)
}

#[derive(Clone)]
pub(super) struct ParserBudget {
    limits: ActorIndexLimits,
    retained_bytes: u64,
    reclaim_unused_memory: bool,
    spool_budget_bytes: Option<u64>,
    grant: Option<Arc<Grant>>,
}

enum Decision {
    Ready(ParserBudget),
    Wait {
        reason: &'static str,
        retry_after: Duration,
    },
}

fn physical_reason(
    limits: &ActorIndexLimits,
    sample: Measurement,
    resuming_memory: bool,
    resuming_disk: bool,
) -> Option<&'static str> {
    let (Some(memory), Some(disk)) = (sample.resident_bytes, sample.workspace_free_bytes) else {
        return Some("worker_pressure_unknown");
    };
    if memory >= limits.memory_pause_bytes
        || (resuming_memory && memory > limits.memory_resume_bytes)
    {
        return Some("worker_memory_pressure");
    }
    if disk <= limits.disk_pause_free_bytes
        || (resuming_disk && disk < limits.disk_resume_free_bytes)
    {
        return Some("worker_workspace_disk_pressure");
    }
    None
}

impl Admission {
    pub(super) fn new(reclaim_unused_memory: bool, required_retained_bytes: u64) -> Self {
        Self {
            reclaim_unused_memory,
            required_retained_bytes,
            ..Self::default()
        }
    }

    fn observe(
        &mut self,
        limits: &ActorIndexLimits,
        sample: Measurement,
        now: Instant,
    ) -> Result<Decision> {
        limits.validate()?;
        let was_paused = self.memory_paused || self.disk_paused;
        // Preserve a missing resource's low-water requirement, without
        // applying it to the other available reading.
        self.memory_paused |= sample
            .resident_bytes
            .is_none_or(|memory| memory >= limits.memory_pause_bytes);
        self.disk_paused |= sample
            .workspace_free_bytes
            .is_none_or(|disk| disk <= limits.disk_pause_free_bytes);
        let reason = physical_reason(limits, sample, self.memory_paused, self.disk_paused);
        if reason.is_some() && !was_paused {
            self.cooldown_until = Some(now + Duration::from_millis(u64::from(limits.cooldown_ms)));
        }
        if let Some(reason) = reason {
            return Ok(Decision::Wait {
                reason,
                retry_after: Duration::from_secs(5),
            });
        }
        if let Some(until) = self.cooldown_until.filter(|until| *until > now) {
            return Ok(Decision::Wait {
                reason: "worker_pressure_cooldown",
                retry_after: until
                    .saturating_duration_since(now)
                    .min(Duration::from_secs(5)),
            });
        }
        let memory = sample
            .resident_bytes
            .ok_or_else(|| anyhow::anyhow!("worker_pressure_unknown"))?;
        // Keep a fourfold margin for temporary decode/allocator overhead and
        // other bounded worker work. Retained input has its own hard 32 MiB cap.
        let retained_bytes = ((limits.memory_pause_bytes - memory) / 4).min(32 * 1024 * 1024);
        if retained_bytes < self.required_retained_bytes.max(MIN_PARSER_RETAINED_BYTES) {
            self.memory_paused = true;
            self.cooldown_until = Some(now + Duration::from_millis(u64::from(limits.cooldown_ms)));
            return Ok(Decision::Wait {
                reason: "worker_parser_headroom",
                retry_after: Duration::from_secs(5),
            });
        }
        self.memory_paused = false;
        self.disk_paused = false;
        self.cooldown_until = None;
        Ok(Decision::Ready(ParserBudget {
            limits: limits.clone(),
            retained_bytes,
            reclaim_unused_memory: self.reclaim_unused_memory,
            spool_budget_bytes: self.spool_budget_bytes,
            grant: None,
        }))
    }
}

impl ParserBudget {
    pub(super) fn with_grant(allocation: ResourceAllocation, grant: Arc<Grant>) -> Self {
        let budget = grant.limits();
        Self {
            limits: allocation.actor_index_limits(),
            retained_bytes: (budget.memory_bytes / 4)
                .min(ActorReadLimits::default().max_retained_bytes),
            reclaim_unused_memory: true,
            spool_budget_bytes: Some(budget.disk_bytes.saturating_sub(SEED_OUTPUT_MARGIN_BYTES)),
            grant: Some(grant),
        }
    }

    fn cpu_millicores(&self) -> u64 {
        self.grant
            .as_ref()
            .map_or(1_000, |grant| grant.checkpoint_cpu())
    }

    pub(super) fn has_co_located_index(&self) -> bool {
        self.reclaim_unused_memory
    }

    fn actor_limits(&self) -> ActorReadLimits {
        ActorReadLimits {
            max_retained_bytes: self.retained_bytes,
            ..Default::default()
        }
    }

    /// A retained-memory failure under a budget that live headroom shrank is
    /// worker pressure, not a dataset property: the same bytes fit the default.
    fn classify_parse_error(&self, error: anyhow::Error) -> anyhow::Error {
        let headroom_sized = self.retained_bytes < ActorReadLimits::default().max_retained_bytes;
        if headroom_sized
            && error
                .chain()
                .any(|cause| cause.to_string() == "actor_parse_memory_budget")
        {
            error.context("worker_parser_headroom_budget")
        } else {
            error
        }
    }
    fn check_sample(&self, sample: Measurement) -> Result<()> {
        match physical_reason(&self.limits, sample, false, false) {
            Some(reason) => Err(anyhow::anyhow!(reason)),
            None => Ok(()),
        }
    }

    fn spool_headroom(&self, path: &Path) -> Result<Option<u64>> {
        if self.spool_budget_bytes.is_none() {
            return Ok(None);
        }
        let directory = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("actor_spool_parent"))?;
        let free = argos_osint_core::hardware::filesystem_available_bytes(directory)
            .ok_or_else(|| anyhow::anyhow!("worker_pressure_unknown"))?;
        let remaining = free.saturating_sub(self.limits.disk_pause_free_bytes);
        ensure!(remaining > 0, "worker_workspace_disk_pressure");
        Ok(Some(remaining))
    }

    fn spool_capacity(&self) -> u64 {
        self.spool_budget_bytes
            .map_or(MAX_ACTOR_SPOOL_BYTES, |bytes| {
                bytes.min(MAX_ACTOR_SPOOL_BYTES)
            })
    }

    fn spool_buffer_bytes(&self) -> usize {
        // Two small buffers replace per-record system calls locally. The
        // staged CSV, validation limits and write ordering stay identical.
        if self.spool_budget_bytes.is_some() {
            64 * 1024
        } else {
            0
        }
    }

    /// Rechecks physical pressure while the operation is running.
    pub(super) fn check_running(&self, workspace: &Path) -> Result<()> {
        let reclaim_from = self.reclaim_unused_memory.then(|| {
            self.limits
                .memory_pause_bytes
                .saturating_sub(8 * 1024 * 1024)
        });
        self.check_sample(measure(workspace, reclaim_from))
    }

    /// Release free pages before the Embedded index starts applying committed work.
    pub(super) fn release_seed_allocations(&self) {
        #[cfg(feature = "embedded")]
        if self.reclaim_unused_memory {
            release_unused_heap();
        }
    }
}

/// The Embedded limits for one admission poll. The shared allocation is read
/// on every poll, so a memory budget raised by a later re-measure reaches a
/// seed that is already waiting instead of leaving it on its start-up copy.
fn embedded_limits(
    resources: &impl Fn() -> Option<ResourceAllocation>,
) -> Option<ActorIndexLimits> {
    resources().map(ResourceAllocation::actor_index_limits)
}

const ADMISSION_LOG_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// Rate-limits admission wait lines in Logs and bounds one continuous wait.
struct AdmissionWait {
    started: Instant,
    prior_age: Duration,
    logged: Option<(&'static str, Instant)>,
}

impl AdmissionWait {
    fn new(now: Instant, prior_age: Duration) -> Self {
        Self {
            started: now,
            prior_age,
            logged: None,
        }
    }

    /// One line per reason change and one every five minutes while waiting.
    /// A cooldown continues the reason before it instead of changing it.
    fn observe(&mut self, reason: &'static str, now: Instant) -> Result<Option<String>> {
        ensure!(
            self.prior_age
                .saturating_add(now.saturating_duration_since(self.started))
                < super::SEED_PRESSURE_LIMIT,
            "worker_pressure_timeout"
        );
        let reason = match self.logged {
            Some((last, _)) if reason == "worker_pressure_cooldown" => last,
            _ => reason,
        };
        let due = self.logged.is_none_or(|(last, at)| {
            last != reason || now.saturating_duration_since(at) >= ADMISSION_LOG_INTERVAL
        });
        if !due {
            return Ok(None);
        }
        self.logged = Some((reason, now));
        let waiting_for = match reason {
            "worker_memory_pressure" => "worker memory to drop",
            "worker_workspace_disk_pressure" => "workspace disk space",
            "worker_pressure_unknown" => "a resource measurement",
            "worker_pressure_cooldown" => "the pressure cooldown",
            "worker_parser_headroom" => "memory headroom",
            _ => "worker resources",
        };
        Ok(Some(format!("Waiting for {waiting_for} ({reason})")))
    }
}

/// Wait before reading/parsing any bulk input, retaining no Actor Vec. The
/// existing delivery future owns renewals/cancellation and the separate Tools
/// lane continues while this lane waits. OS reads run on a blocking worker.
pub(super) async fn await_admission(
    repo: &Repository,
    task: &ClaimedTask,
    workspace: &Path,
    cancel: &AtomicBool,
    mut policy: Admission,
    resources: impl Fn() -> Option<ResourceAllocation>,
    previous_pressure_since_ms: Option<i64>,
) -> Result<ParserBudget> {
    policy.spool_budget_bytes = resources().map(|allocation| allocation.disk_budget_bytes);
    let mut wait = None;
    loop {
        ensure!(!cancel.load(Ordering::Acquire), "worker_bulk_cancelled");
        let limits = match embedded_limits(&resources) {
            Some(limits) => limits,
            None => actor_search_outbox::resource_limits(repo).await?,
        };
        let reclaim_from = policy
            .reclaim_unused_memory
            .then_some(limits.memory_resume_bytes);
        let sample = tokio::task::spawn_blocking({
            let workspace = workspace.to_owned();
            move || measure(&workspace, reclaim_from)
        })
        .await?;
        ensure!(!cancel.load(Ordering::Acquire), "worker_bulk_cancelled");
        let now = Instant::now();
        match policy.observe(&limits, sample, now)? {
            Decision::Ready(budget) => return Ok(budget),
            Decision::Wait {
                reason,
                retry_after,
            } => {
                let wait = wait.get_or_insert_with(|| {
                    let prior_age = previous_pressure_since_ms.map_or(Duration::ZERO, |since_ms| {
                        super::seed_pressure_age(since_ms, chrono::Utc::now().timestamp_millis())
                    });
                    AdmissionWait::new(now, prior_age)
                });
                if let Some(line) = wait.observe(reason, now)? {
                    super::record_job_event(repo, task, Severity::Info, "worker.progress", line)
                        .await;
                }
                setup_jobs::record_progress_unknown_total(repo, task, reason, 0).await?;
                wait_pause(cancel, retry_after).await?;
            }
        }
    }
}

async fn wait_pause(cancel: &AtomicBool, retry_after: Duration) -> Result<()> {
    let deadline = tokio::time::Instant::now() + retry_after;
    loop {
        ensure!(!cancel.load(Ordering::Acquire), "worker_bulk_cancelled");
        tokio::select! {
            _=tokio::time::sleep_until(deadline)=>return Ok(()),
            _=tokio::time::sleep(Duration::from_millis(50))=>(),
        }
    }
}

const MAX_ACTOR_FRAME_BYTES: usize = 1024 * 1024;
const MAX_ACTOR_SPOOL_BYTES: u64 = 512 * 1024 * 1024;
const SEED_OUTPUT_MARGIN_BYTES: u64 = 32 * 1024 * 1024;

pub(super) fn seed_resource_demand(dataset_bytes: u64) -> ResourceVector {
    let spool = dataset_bytes
        .saturating_mul(16)
        .saturating_add(1024 * 1024)
        .min(MAX_ACTOR_SPOOL_BYTES);
    ResourceVector {
        cpu_millicores: 200,
        memory_bytes: 4 * ActorReadLimits::default().max_retained_bytes,
        disk_bytes: spool + SEED_OUTPUT_MARGIN_BYTES,
    }
}

/// Private validated records: no original CSV is read after source writes begin.
pub(super) struct ValidatedActors {
    pub(super) total: usize,
    spool: BufReader<File>,
}

struct ActorFrame(Vec<u8>);
impl Write for ActorFrame {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.0.len().saturating_add(bytes.len()) > MAX_ACTOR_FRAME_BYTES {
            return Err(std::io::Error::other("actor_spool_frame_budget"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn private_actor_spool(path: &Path) -> Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let parent = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("actor_spool_parent"))?;
        ensure!(parent.canonicalize()? == parent, "actor_spool_parent");
        let name = parent.join(format!(
            ".actor-spool-{}",
            argos_osint_core::storage::home::random_secret()?
        ));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&name)?;
        // Linux/macOS keep only the owned descriptor, including every error exit.
        std::fs::remove_file(&name)?;
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        anyhow::bail!("actor_spool_platform_unavailable")
    }
}

/// Verify every original CSV byte/record before acquiring a source lease.
/// Only bounded IDs/one actor live in RAM; the private spool retains all metadata.
pub(super) fn scan_actors_checked(
    path: &Path,
    dataset: &DatasetRef,
    workspace: &Path,
    budget: &ParserBudget,
    cancel: &AtomicBool,
) -> Result<ValidatedActors> {
    let mut cpu = CpuSlice::start(budget.cpu_millicores());
    scan_actors_with_probe(path, dataset, budget, cancel, || {
        cpu.checkpoint(cancel, budget.cpu_millicores());
        budget.check_running(workspace)
    })
}

fn scan_actors_with_probe(
    path: &Path,
    dataset: &DatasetRef,
    budget: &ParserBudget,
    cancel: &AtomicBool,
    mut probe: impl FnMut() -> Result<()>,
) -> Result<ValidatedActors> {
    probe()?;
    let mut reader = super::verified_reader(path, dataset)?;
    let available_bytes = budget.spool_headroom(path)?;
    let spool_capacity = budget.spool_capacity();
    let buffer_bytes = budget.spool_buffer_bytes();
    let mut spool = BufWriter::with_capacity(buffer_bytes, private_actor_spool(path)?);
    let mut spool_bytes = 0_u64;
    let summary = argos_osint_core::actor_catalog::scan_bounded(
        &mut reader,
        &budget.actor_limits(),
        cancel,
        |_| probe(),
        |actor| {
            ensure!(!cancel.load(Ordering::Acquire), "worker_bulk_cancelled");
            let mut frame = ActorFrame(Vec::new());
            serde_json::to_writer(&mut frame, &actor)?;
            spool_bytes = spool_bytes
                .checked_add(frame.0.len() as u64 + 4)
                .ok_or_else(|| anyhow::anyhow!("actor_spool_byte_budget"))?;
            ensure!(spool_bytes <= spool_capacity, "actor_spool_byte_budget");
            ensure!(
                available_bytes.is_none_or(|available| spool_bytes < available),
                "worker_workspace_disk_pressure"
            );
            // Verify the later writer can represent this whole actor before any writes.
            ensure!(
                argos_osint_core::actor_catalog::actor_seed_payload_bytes(&actor)?
                    <= argos_osint_core::storage::actor_catalog::MAX_SEED_BATCH_BYTES,
                "actor_seed_batch_budget"
            );
            ensure!(
                argos_osint_core::storage::actor_catalog::seed_actor_transaction_bytes(&actor)?
                    <= argos_osint_core::storage::actor_catalog::MAX_SEED_TRANSACTION_BYTES,
                "actor_seed_batch_budget"
            );
            spool.write_all(&(frame.0.len() as u32).to_le_bytes())?;
            spool.write_all(&frame.0)?;
            Ok(())
        },
    )
    .map_err(|error| budget.classify_parse_error(error))?;
    super::verify_complete(reader, dataset)?;
    ensure!(!cancel.load(Ordering::Acquire), "worker_bulk_cancelled");
    probe()?;
    let mut spool = spool.into_inner().map_err(|error| error.into_error())?;
    spool.sync_data()?;
    budget.spool_headroom(path)?;
    spool.rewind()?;
    Ok(ValidatedActors {
        total: summary.rows,
        spool: BufReader::with_capacity(buffer_bytes, spool),
    })
}

/// One blocking producer, one buffered batch. Caller closes the receiver and
/// joins this worker on every completion/error/cancellation path.
pub(super) fn produce_actor_batches(
    validated: ValidatedActors,
    workspace: &Path,
    budget: &ParserBudget,
    cancel: &AtomicBool,
    sender: tokio::sync::mpsc::Sender<Result<Vec<Actor>>>,
) -> Result<()> {
    let mut cpu = CpuSlice::start(budget.cpu_millicores());
    produce_actor_batches_with_probe(validated, cancel, sender, || {
        cpu.checkpoint(cancel, budget.cpu_millicores());
        budget.check_running(workspace)
    })
}

fn produce_actor_batches_with_probe(
    mut validated: ValidatedActors,
    cancel: &AtomicBool,
    sender: tokio::sync::mpsc::Sender<Result<Vec<Actor>>>,
    mut probe: impl FnMut() -> Result<()>,
) -> Result<()> {
    let result: Result<()> = (|| {
        let mut count = 0;
        let mut batch = Vec::new();
        let mut bytes = 0_u64;
        let mut expanded_bytes = 0_u64;
        loop {
            ensure!(!cancel.load(Ordering::Acquire), "worker_bulk_cancelled");
            let mut length = [0_u8; 4];
            if validated.spool.read(&mut length[..1])? == 0 {
                break;
            }
            validated.spool.read_exact(&mut length[1..])?;
            let length = u32::from_le_bytes(length) as usize;
            ensure!(
                (1..=MAX_ACTOR_FRAME_BYTES).contains(&length),
                "actor_spool_frame_budget"
            );
            let mut frame = vec![0; length];
            validated.spool.read_exact(&mut frame)?;
            let actor: Actor = serde_json::from_slice(&frame)?;
            let charge = argos_osint_core::actor_catalog::actor_seed_payload_bytes(&actor)?;
            ensure!(
                charge <= argos_osint_core::storage::actor_catalog::MAX_SEED_BATCH_BYTES,
                "actor_seed_batch_budget"
            );
            let expanded =
                argos_osint_core::storage::actor_catalog::seed_actor_transaction_bytes(&actor)?;
            ensure!(
                expanded <= argos_osint_core::storage::actor_catalog::MAX_SEED_TRANSACTION_BYTES,
                "actor_seed_batch_budget"
            );
            if !batch.is_empty()
                && (batch.len() == 128
                    || bytes + charge
                        > argos_osint_core::storage::actor_catalog::MAX_SEED_BATCH_BYTES
                    || expanded_bytes + expanded
                        > argos_osint_core::storage::actor_catalog::MAX_SEED_TRANSACTION_BYTES)
            {
                probe()?;
                sender
                    .blocking_send(Ok(std::mem::take(&mut batch)))
                    .map_err(|_| anyhow::anyhow!("worker_bulk_cancelled"))?;
                bytes = 0;
                expanded_bytes = 0;
            }
            count += 1;
            ensure!(count <= validated.total, "actor_seed_count_changed");
            bytes += charge;
            expanded_bytes += expanded;
            batch.push(actor);
        }
        ensure!(count == validated.total, "actor_seed_count_changed");
        ensure!(!cancel.load(Ordering::Acquire), "worker_bulk_cancelled");
        probe()?;
        if !batch.is_empty() {
            sender
                .blocking_send(Ok(batch))
                .map_err(|_| anyhow::anyhow!("worker_bulk_cancelled"))?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let message = error.root_cause().to_string();
        let _ = sender.blocking_send(Err(error));
        return Err(anyhow::anyhow!(message));
    }
    Ok(())
}

fn measure(workspace: &Path, reclaim_from: Option<u64>) -> Measurement {
    let resident_bytes = process_resident_bytes();
    #[cfg(feature = "embedded")]
    let resident_bytes = if resident_bytes
        .zip(reclaim_from)
        .is_some_and(|(resident, threshold)| resident >= threshold)
        && release_unused_heap()
    {
        process_resident_bytes()
    } else {
        resident_bytes
    };
    #[cfg(not(feature = "embedded"))]
    let _ = reclaim_from;
    Measurement {
        resident_bytes,
        workspace_free_bytes: argos_osint_core::hardware::filesystem_available_bytes(workspace),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn healthy() -> Measurement {
        Measurement {
            resident_bytes: Some(64 * 1024 * 1024),
            workspace_free_bytes: Some(2 * 1024 * 1024 * 1024),
        }
    }

    fn fixture_budget() -> ParserBudget {
        ParserBudget {
            limits: ActorIndexLimits::default(),
            retained_bytes: 32 * 1024 * 1024,
            reclaim_unused_memory: false,
            spool_budget_bytes: None,
            grant: None,
        }
    }

    fn spool_fixture(rows: usize) -> (tempfile::TempDir, std::path::PathBuf, DatasetRef) {
        spool_fixture_with_id_len(rows, 0)
    }

    /// `id_len` zero-pads each `synthetic-<n>` source ID to that many bytes (0 keeps it short).
    fn spool_fixture_with_id_len(
        rows: usize,
        id_len: usize,
    ) -> (tempfile::TempDir, std::path::PathBuf, DatasetRef) {
        use fleetworks_contracts::readiness::DatasetKind;
        use sha2::Digest;
        let root = tempfile::tempdir().expect("private fixture");
        let path = root
            .path()
            .canonicalize()
            .expect("canonical parent")
            .join("actors.csv");
        let mut bytes = String::from("actor_id,actor_name,actor_type,aliases,name_normalized\n");
        for index in 0..rows {
            bytes.push_str(&format!(
                "synthetic-{index:0>width$},Harbor Union {index},organization,[],harbor union {index}\n",
                width = id_len.saturating_sub("synthetic-".len()),
            ));
        }
        std::fs::write(&path, bytes.as_bytes()).expect("fixture CSV");
        let dataset = DatasetRef::new(
            "dataset-spool-fixture".into(),
            DatasetKind::ActorCatalog,
            format!("{:x}", sha2::Sha256::digest(bytes.as_bytes())),
            bytes.len() as u64,
        )
        .expect("reference");
        (root, path, dataset)
    }

    #[tokio::test]
    async fn validated_private_spool_preserves_exact_records_after_original_changes() {
        let (root, path, dataset) = spool_fixture(1);
        let cancel = AtomicBool::new(false);
        let validated =
            scan_actors_with_probe(&path, &dataset, &fixture_budget(), &cancel, || Ok(()))
                .expect("complete original validated");
        assert_eq!(validated.total, 1);
        assert_eq!(
            std::fs::read_dir(root.path())
                .expect("private directory")
                .count(),
            1,
            "spool has no reachable pathname"
        );
        std::fs::write(&path, b"changed after full validation").expect("replace original");
        let (send, mut receive) = tokio::sync::mpsc::channel(1);
        let producer = tokio::task::spawn_blocking(move || {
            produce_actor_batches_with_probe(validated, &AtomicBool::new(false), send, || Ok(()))
        });
        let batch = receive
            .recv()
            .await
            .expect("bounded batch")
            .expect("validated records");
        assert_eq!(batch[0].name, "Harbor Union 0");
        assert!(receive.recv().await.is_none());
        producer
            .await
            .expect("owned producer joined")
            .expect("complete spool");
        assert!(
            scan_actors_with_probe(&path, &dataset, &fixture_budget(), &cancel, || Ok(())).is_err(),
            "changed original cannot produce a newly validated spool"
        );
    }

    #[test]
    fn embedded_spool_budget_rejects_validation_that_cannot_fit() {
        let (root, path, dataset) = spool_fixture(1);
        let budget = ParserBudget {
            limits: ActorIndexLimits {
                // This fixture tests the configured limit independently of physical free space.
                disk_pause_free_bytes: 0,
                ..ActorIndexLimits::default()
            },
            spool_budget_bytes: Some(32),
            ..fixture_budget()
        };
        let cancel = AtomicBool::new(false);
        let error = scan_actors_with_probe(&path, &dataset, &budget, &cancel, || Ok(()))
            .err()
            .expect("the serialized actor cannot fit in the selected allowance");
        assert_eq!(error.to_string(), "actor_spool_byte_budget");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);

        let budget = ParserBudget {
            spool_budget_bytes: Some(4096),
            ..budget
        };
        let validated = scan_actors_with_probe(&path, &dataset, &budget, &cancel, || Ok(()))
            .expect("the same CSV fits when given a larger allowance");
        assert_eq!(validated.total, 1);
        assert_eq!(validated.spool.capacity(), 64 * 1024);
    }

    #[tokio::test]
    async fn closed_consumer_joins_blocked_producer_and_corrupt_frame_never_allocates_past_bound() {
        let (_root, path, dataset) = spool_fixture(260);
        let validated = scan_actors_with_probe(
            &path,
            &dataset,
            &fixture_budget(),
            &AtomicBool::new(false),
            || Ok(()),
        )
        .expect("validated spool");
        let (send, mut receive) = tokio::sync::mpsc::channel(1);
        let producer = tokio::task::spawn_blocking(move || {
            produce_actor_batches_with_probe(validated, &AtomicBool::new(false), send, || Ok(()))
        });
        let first = receive
            .recv()
            .await
            .expect("first batch")
            .expect("bounded records");
        assert!(first.len() <= 128);
        drop(receive);
        assert!(tokio::time::timeout(Duration::from_secs(2), producer)
            .await
            .expect("closed receiver wakes producer")
            .expect("joined producer")
            .is_err());
        let mut spool = private_actor_spool(&path).expect("unlinked spool");
        spool
            .write_all(&u32::MAX.to_le_bytes())
            .expect("malformed frame");
        spool.rewind().expect("rewind");
        let (send, mut receive) = tokio::sync::mpsc::channel(1);
        let producer = tokio::task::spawn_blocking(move || {
            produce_actor_batches_with_probe(
                ValidatedActors {
                    total: 1,
                    spool: BufReader::with_capacity(0, spool),
                },
                &AtomicBool::new(false),
                send,
                || Ok(()),
            )
        });
        assert!(receive.recv().await.expect("controlled error").is_err());
        assert!(producer.await.expect("joined malformed producer").is_err());
    }

    #[test]
    fn headroom_sized_parser_budget_failure_is_retryable_worker_pressure() {
        // 100,000 IDs of 100 bytes charge about 17.6 MiB of retained bytes with
        // the compact ID set: more than an 8 MiB headroom-sized budget, less
        // than the 32 MiB default. Short IDs no longer reach 8 MiB (#91).
        let (_root, path, dataset) = spool_fixture_with_id_len(100_000, 100);
        let cancel = AtomicBool::new(false);
        let budget = ParserBudget {
            retained_bytes: 8 * 1024 * 1024,
            ..fixture_budget()
        };
        let error = scan_actors_with_probe(&path, &dataset, &budget, &cancel, || Ok(()))
            .err()
            .expect("the ID set cannot fit the headroom-sized budget");
        let reason = super::super::safe_failure_reason(&error);
        assert_eq!(reason, "setup_worker_parser_headroom");
        assert!(super::super::is_worker_pressure_failure(reason));

        let validated =
            scan_actors_with_probe(&path, &dataset, &fixture_budget(), &cancel, || Ok(()))
                .expect("the same CSV fits the 32 MiB default budget");
        assert_eq!(validated.total, 100_000);
    }

    #[test]
    fn exhausting_the_default_parser_budget_stays_a_dataset_limit() {
        // 256-byte IDs need more than 32 MiB for the arena alone.
        let (_root, path, dataset) = spool_fixture_with_id_len(100_000, 256);
        let error = scan_actors_with_probe(
            &path,
            &dataset,
            &fixture_budget(),
            &AtomicBool::new(false),
            || Ok(()),
        )
        .err()
        .expect("the ID set cannot fit the default budget");
        let reason = super::super::safe_failure_reason(&error);
        assert_eq!(reason, "setup_dataset_resource_budget");
        assert!(!super::super::is_worker_pressure_failure(reason));
    }

    #[test]
    fn waiting_seed_is_admitted_when_the_shared_allocation_rises() {
        use argos_osint_api::datasets::DatasetStore;
        const MIB: u64 = 1024 * 1024;
        let root = tempfile::tempdir().expect("temporary staging parent");
        let parent = root.path().canonicalize().expect("canonical parent");
        let startup = ResourceAllocation {
            cpu_threads: 2,
            memory_budget_bytes: 124 * MIB,
            memory_headroom_bytes: 64 * MIB,
            disk_budget_bytes: 1024 * MIB,
            disk_reserve_bytes: 256 * MIB,
        };
        let store = DatasetStore::open(parent.join("uploads"))
            .expect("staging store")
            .with_embedded_resources(startup);
        let resources = || store.embedded_resources();
        let busy = Measurement {
            resident_bytes: Some(150 * MIB),
            ..healthy()
        };
        let now = Instant::now();

        // One delivery, one policy: it waits under the start-up limit.
        let startup_limits = embedded_limits(&resources).expect("embedded limits");
        let mut admission = Admission {
            spool_budget_bytes: resources().map(|allocation| allocation.disk_budget_bytes),
            ..Admission::default()
        };
        assert!(matches!(
            admission
                .observe(&startup_limits, busy, now)
                .expect("startup poll"),
            Decision::Wait {
                reason: "worker_memory_pressure",
                ..
            }
        ));

        // The re-measure raises the shared memory budget while it waits.
        assert!(store.raise_embedded_memory(ResourceAllocation {
            memory_budget_bytes: 2048 * MIB,
            memory_headroom_bytes: 1900 * MIB,
            ..startup
        }));
        let later = now + Duration::from_secs(61);
        assert!(
            matches!(
                Admission::default()
                    .observe(&startup_limits, busy, later)
                    .expect("stale copy"),
                Decision::Wait {
                    reason: "worker_memory_pressure",
                    ..
                }
            ),
            "a start-up copy would keep the seed blocked"
        );
        let raised_limits = embedded_limits(&resources).expect("embedded limits");
        let Decision::Ready(budget) = admission
            .observe(&raised_limits, busy, later)
            .expect("next poll")
        else {
            panic!("the raised allocation must admit the waiting seed")
        };

        // Only memory moved: CPU and disk limits are the start-up ones.
        let current = resources().expect("embedded resources");
        assert_eq!(current.cpu_threads, startup.cpu_threads);
        assert_eq!(current.disk_budget_bytes, startup.disk_budget_bytes);
        assert_eq!(current.disk_reserve_bytes, startup.disk_reserve_bytes);
        assert_eq!(budget.spool_budget_bytes, Some(startup.disk_budget_bytes));
        assert_eq!(
            budget.limits.disk_pause_free_bytes,
            startup_limits.disk_pause_free_bytes
        );
        assert_eq!(
            budget.limits.disk_resume_free_bytes,
            startup_limits.disk_resume_free_bytes
        );
        assert_eq!(budget.limits.memory_pause_bytes, 2048 * MIB);
    }

    #[test]
    fn admission_wait_logs_once_per_reason_change_and_every_five_minutes() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut wait = AdmissionWait::new(start, Duration::ZERO);
        let mut lines = Vec::new();
        for (secs, reason) in [
            (0, "worker_memory_pressure"),
            (5, "worker_memory_pressure"),
            (10, "worker_pressure_cooldown"),
            (70, "worker_parser_headroom"),
            (75, "worker_pressure_cooldown"),
            (135, "worker_parser_headroom"),
            (140, "worker_memory_pressure"),
            (439, "worker_memory_pressure"),
            (440, "worker_memory_pressure"),
            (445, "worker_memory_pressure"),
        ] {
            if let Some(line) = wait.observe(reason, at(secs)).expect("within the limit") {
                lines.push((secs, line));
            }
        }
        assert_eq!(
            lines,
            [
                (
                    0,
                    "Waiting for worker memory to drop (worker_memory_pressure)".to_owned()
                ),
                (
                    70,
                    "Waiting for memory headroom (worker_parser_headroom)".to_owned()
                ),
                (
                    140,
                    "Waiting for worker memory to drop (worker_memory_pressure)".to_owned()
                ),
                (
                    440,
                    "Waiting for worker memory to drop (worker_memory_pressure)".to_owned()
                ),
            ]
        );
        let error = wait
            .observe("worker_memory_pressure", at(30 * 60))
            .expect_err("a 30-minute wait stops the attempt");
        assert_eq!(
            super::super::safe_failure_reason(&error),
            "setup_worker_pressure_timeout"
        );
        assert!(!super::super::is_worker_pressure_failure(
            "setup_worker_pressure_timeout"
        ));
    }

    /// Limits of the incident host: pause 118.5 MiB, resume one byte below it.
    fn incident_limits() -> ActorIndexLimits {
        let pause = 237 * 512 * 1024;
        ActorIndexLimits {
            memory_pause_bytes: pause,
            memory_resume_bytes: pause - 1,
            ..ActorIndexLimits::default()
        }
    }

    fn rss(mebibytes: u64) -> Measurement {
        Measurement {
            resident_bytes: Some(mebibytes * 1024 * 1024),
            ..healthy()
        }
    }

    #[test]
    fn seed_required_retained_bytes_follows_the_checkpoint_then_the_file_size() {
        let mib = 1024 * 1024;
        assert_eq!(
            seed_required_retained_bytes(Some(94_987), 1),
            94_987 * SEED_ID_SET_ROW_BYTES + mib
        );
        assert_eq!(
            seed_required_retained_bytes(None, 94_987 * SEED_ROW_BYTES_GUESS),
            seed_required_retained_bytes(Some(94_987), 1),
            "no checkpoint estimates rows from the file size"
        );
        assert_eq!(
            seed_required_retained_bytes(Some(0), 640),
            10 * SEED_ID_SET_ROW_BYTES + mib,
            "an empty checkpoint total is no count"
        );
        assert_eq!(
            seed_required_retained_bytes(Some(10_000_000), 1),
            100_000 * SEED_ID_SET_ROW_BYTES + mib,
            "the estimate never counts more rows than the parser accepts"
        );
    }

    #[test]
    fn fresh_bundled_seed_estimate_is_bounded_by_the_parser_row_limit() {
        // The 139,885,998-byte bundled CSV has no checkpoint: size / 64 would
        // be 2,185,718 rows and a 32 MiB request that no pause line can offer.
        let required = seed_required_retained_bytes(None, 139_885_998);
        assert_eq!(required, 100_000 * SEED_ID_SET_ROW_BYTES + 1024 * 1024);
        assert!(required < ActorReadLimits::default().max_retained_bytes / 2);
    }

    #[test]
    fn fresh_bundled_seed_is_admitted_with_headroom_and_still_waits_without_it() {
        let limits = incident_limits();
        let now = Instant::now();
        let mut admission = Admission {
            required_retained_bytes: seed_required_retained_bytes(None, 139_885_998),
            ..Admission::default()
        };
        // 118.5 MiB pause and 80 MiB RSS leave a 9.6 MiB budget, below the
        // 10.6 MiB this scan needs: genuinely insufficient headroom waits.
        assert!(matches!(
            admission.observe(&limits, rss(80), now).expect("tight"),
            Decision::Wait {
                reason: "worker_parser_headroom",
                ..
            }
        ));
        // At 70 MiB RSS the budget is 12.1 MiB: the fresh seed is admitted.
        let after_cooldown = now + Duration::from_millis(u64::from(limits.cooldown_ms));
        let Decision::Ready(budget) = admission
            .observe(&limits, rss(70), after_cooldown)
            .expect("fits")
        else {
            panic!("expected the fresh bundled seed to fit at 70 MiB RSS")
        };
        assert!(budget.retained_bytes >= admission.required_retained_bytes);
        // Even an idle worker is admitted: the request no longer exceeds the
        // pause line's headroom.
        assert!(matches!(
            Admission {
                required_retained_bytes: admission.required_retained_bytes,
                ..Admission::default()
            }
            .observe(&limits, rss(0), now)
            .expect("idle"),
            Decision::Ready(_)
        ));
    }

    #[test]
    fn seed_admission_waits_for_the_headroom_the_scan_needs() {
        let limits = incident_limits();
        let now = Instant::now();
        let required = seed_required_retained_bytes(Some(94_987), 1);
        let mut admission = Admission {
            required_retained_bytes: required,
            ..Admission::default()
        };
        // 118.5 MiB pause and 80 MiB RSS leave a 9.6 MiB budget: above the
        // 8 MiB floor, below the 10.2 MiB this scan needs.
        assert!(matches!(
            admission.observe(&limits, rss(80), now).expect("tight"),
            Decision::Wait {
                reason: "worker_parser_headroom",
                ..
            }
        ));
        assert!(
            matches!(
                Admission::default()
                    .observe(&limits, rss(80), now)
                    .expect("floor only"),
                Decision::Ready(_)
            ),
            "without the estimate the same sample is admitted"
        );
        let after_cooldown = now + Duration::from_millis(u64::from(limits.cooldown_ms));
        let Decision::Ready(budget) = admission
            .observe(&limits, rss(70), after_cooldown)
            .expect("fits")
        else {
            panic!("expected the budget to fit at 70 MiB RSS")
        };
        assert!(budget.retained_bytes >= required);
    }

    #[test]
    fn parser_headroom_wait_counts_toward_the_thirty_minute_cap() {
        let limits = incident_limits();
        let start = Instant::now();
        let mut admission = Admission {
            required_retained_bytes: seed_required_retained_bytes(Some(94_987), 1),
            ..Admission::default()
        };
        let mut wait = AdmissionWait::new(start, Duration::ZERO);
        let mut lines = Vec::new();
        let error = (0..=super::super::SEED_PRESSURE_LIMIT.as_secs() / 5)
            .map(|step| start + Duration::from_secs(step * 5))
            .find_map(|at| {
                let Decision::Wait { reason, .. } =
                    admission.observe(&limits, rss(80), at).expect("decision")
                else {
                    panic!("RSS never drops, so admission keeps waiting")
                };
                match wait.observe(reason, at) {
                    Ok(line) => {
                        lines.extend(line);
                        None
                    }
                    Err(error) => Some(error),
                }
            })
            .expect("the wait ends");
        assert_eq!(
            super::super::safe_failure_reason(&error),
            "setup_worker_pressure_timeout"
        );
        assert_eq!(
            lines.first().map(String::as_str),
            Some("Waiting for memory headroom (worker_parser_headroom)")
        );
    }

    #[test]
    fn admission_wait_counts_prior_pressure_and_retry_delay() {
        let now = Instant::now();
        let mut wait = AdmissionWait::new(now, Duration::from_secs(29 * 60));
        assert!(wait.observe("worker_memory_pressure", now).is_ok());
        assert!(wait
            .observe("worker_pressure_cooldown", now + Duration::from_secs(59))
            .is_ok());
        let error = wait
            .observe("worker_memory_pressure", now + Duration::from_secs(60))
            .expect_err("the continuous wait reaches thirty minutes across deliveries");
        assert_eq!(
            super::super::safe_failure_reason(&error),
            "setup_worker_pressure_timeout"
        );
    }

    #[test]
    fn unknown_and_high_pressure_fail_closed_then_require_cooldown_and_low_water() {
        let limits = ActorIndexLimits::default();
        let now = Instant::now();
        assert!(matches!(
            Admission::default()
                .observe(
                    &limits,
                    Measurement {
                        resident_bytes: Some(limits.memory_pause_bytes),
                        ..healthy()
                    },
                    now
                )
                .expect("high-water admission"),
            Decision::Wait {
                reason: "worker_memory_pressure",
                ..
            }
        ));
        let mut admission = Admission::default();
        assert!(matches!(
            admission
                .observe(
                    &limits,
                    Measurement {
                        resident_bytes: None,
                        ..healthy()
                    },
                    now
                )
                .expect("policy"),
            Decision::Wait {
                reason: "worker_pressure_unknown",
                ..
            }
        ));
        assert!(matches!(
            admission
                .observe(&limits, healthy(), now + Duration::from_secs(1))
                .expect("cooldown"),
            Decision::Wait {
                reason: "worker_pressure_cooldown",
                ..
            }
        ));
        assert!(matches!(
            admission
                .observe(
                    &limits,
                    Measurement {
                        resident_bytes: Some(limits.memory_resume_bytes + 1),
                        ..healthy()
                    },
                    now + Duration::from_secs(61)
                )
                .expect("hysteresis"),
            Decision::Wait { .. }
        ));
        let Decision::Ready(budget) = admission
            .observe(&limits, healthy(), now + Duration::from_secs(62))
            .expect("recovery")
        else {
            panic!("expected available budget")
        };
        assert!(budget.retained_bytes <= 32 * 1024 * 1024);
        assert!(budget
            .check_sample(Measurement {
                resident_bytes: Some(limits.memory_pause_bytes),
                ..healthy()
            })
            .is_err());
        assert!(budget
            .check_sample(Measurement {
                workspace_free_bytes: None,
                ..healthy()
            })
            .is_err());
    }

    #[test]
    fn seed_admission_requires_low_water_only_for_the_resource_under_pressure() {
        let limits = ActorIndexLimits::default();
        let now = Instant::now();
        let after_cooldown = now + Duration::from_millis(u64::from(limits.cooldown_ms));
        let disk_between = Some(limits.disk_resume_free_bytes - 1);
        let memory_between = Some(limits.memory_resume_bytes + 1);
        let cases = [
            (
                Measurement {
                    resident_bytes: Some(limits.memory_pause_bytes),
                    workspace_free_bytes: disk_between,
                },
                "worker_memory_pressure",
                Measurement {
                    workspace_free_bytes: disk_between,
                    ..healthy()
                },
            ),
            (
                Measurement {
                    resident_bytes: memory_between,
                    workspace_free_bytes: Some(limits.disk_pause_free_bytes),
                },
                "worker_workspace_disk_pressure",
                Measurement {
                    resident_bytes: memory_between,
                    ..healthy()
                },
            ),
            (
                Measurement {
                    resident_bytes: memory_between,
                    workspace_free_bytes: None,
                },
                "worker_pressure_unknown",
                Measurement {
                    resident_bytes: memory_between,
                    ..healthy()
                },
            ),
        ];
        for (high, expected, recovered) in cases {
            let mut admission = Admission::default();
            assert!(matches!(
                admission.observe(&limits, high, now).expect("high watermark"),
                Decision::Wait { reason, .. } if reason == expected
            ));
            assert!(matches!(
                admission
                    .observe(&limits, recovered, after_cooldown)
                    .expect("low watermark"),
                Decision::Ready(_)
            ));
        }
    }

    #[tokio::test]
    async fn bulk_pressure_wait_is_async_and_does_not_hold_interactive_execution() {
        let limits = ActorIndexLimits::default();
        let mut admission = Admission::default();
        assert!(matches!(
            admission
                .observe(
                    &limits,
                    Measurement {
                        workspace_free_bytes: Some(1),
                        ..healthy()
                    },
                    Instant::now()
                )
                .expect("closed gate"),
            Decision::Wait { .. }
        ));
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let bulk = tokio::spawn({
            let cancel = std::sync::Arc::clone(&cancel);
            async move { wait_pause(&cancel, Duration::from_secs(3600)).await }
        });
        let tools = tokio::spawn(async { "interactive completed" });
        assert_eq!(
            tools.await.expect("independent task"),
            "interactive completed"
        );
        assert!(!bulk.is_finished());
        cancel.store(true, Ordering::Release);
        assert!(tokio::time::timeout(Duration::from_secs(1), bulk)
            .await
            .expect("bounded pressure cancellation")
            .expect("joined bulk task")
            .is_err());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn resident_bytes_reports_positive_process_rss() {
        let dir = tempfile::tempdir().expect("tempdir");
        let rss = process_resident_bytes().expect("resident bytes reported on host OS");
        assert!(rss > 0);
        let measured = measure(dir.path(), None);
        assert!(measured.resident_bytes.is_some_and(|value| value > 0));
    }

    #[cfg(all(feature = "embedded", any(target_os = "linux", target_os = "macos")))]
    #[test]
    fn combined_backend_rss_budget_coordinates_search_meter_and_bulk_admission() {
        let dir = tempfile::tempdir().expect("tempdir");
        let live = measure(dir.path(), None);
        let rss = live.resident_bytes.expect("process RSS available");
        assert!(rss > 0);

        let headroom_limits = ActorIndexLimits {
            writer_memory_bytes: 32 * 1024 * 1024,
            memory_resume_bytes: rss.saturating_add(64 * 1024 * 1024),
            memory_pause_bytes: rss.saturating_add(128 * 1024 * 1024),
            ..ActorIndexLimits::default()
        };
        headroom_limits
            .validate()
            .expect("combined headroom limits valid");
        let meter = fleetworks_search_index::pressure::Meter::new(
            dir.path().to_path_buf(),
            headroom_limits.clone(),
        )
        .expect("search pressure meter");
        let snapshot = meter.snapshot().expect("search meter snapshot");
        assert!(snapshot.resident_bytes.is_some_and(|value| value > 0));

        let now = Instant::now();
        let mut admission = Admission::default();
        if live
            .workspace_free_bytes
            .is_some_and(|free| free > headroom_limits.disk_resume_free_bytes)
        {
            assert!(
                !snapshot.paused,
                "combined budget has RSS and disk headroom"
            );
            assert!(meter.admit_write().is_ok());
            let Decision::Ready(budget) = admission
                .observe(&headroom_limits, live, now)
                .expect("bulk admission decision")
            else {
                panic!("expected bulk admission Ready under generous combined RSS budget");
            };
            assert!(budget.retained_bytes <= 32 * 1024 * 1024);
        }

        // Combined in-process memory spike hits the shared pause ceiling before bulk or search proceed.
        assert!(matches!(
            admission
                .observe(
                    &headroom_limits,
                    Measurement {
                        resident_bytes: Some(headroom_limits.memory_pause_bytes),
                        workspace_free_bytes: Some(headroom_limits.disk_resume_free_bytes + 1),
                    },
                    now + Duration::from_secs(1),
                )
                .expect("pause decision"),
            Decision::Wait {
                reason: "worker_memory_pressure",
                ..
            }
        ));

        if rss > 32 * 1024 * 1024 + 4096 {
            let tight_limits = ActorIndexLimits {
                writer_memory_bytes: 32 * 1024 * 1024,
                memory_resume_bytes: 32 * 1024 * 1024,
                memory_pause_bytes: rss - 1024,
                ..ActorIndexLimits::default()
            };
            tight_limits.validate().expect("tight RSS limits valid");
            let tight_meter = fleetworks_search_index::pressure::Meter::new(
                dir.path().to_path_buf(),
                tight_limits,
            )
            .expect("tight search pressure meter");
            let tight_snapshot = tight_meter.snapshot().expect("tight meter snapshot");
            assert!(tight_snapshot.paused);
            assert!(tight_meter.admit_write().is_err());
        }
    }
}
