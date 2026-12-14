//! The companion's private, versioned resource-settings owner.

use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use argos_osint_core::hardware;
use argos_osint_core::storage::home;
use argos_osint_core::storage::job_resources::Allocator;
use fleetworks_contracts::embedded_resources::read_preferences;
use fleetworks_contracts::resource_admission::CapacityObservation;
use fleetworks_contracts::resource_admission::CapacitySnapshot;
use fleetworks_contracts::resource_admission::ResourceGeneration;
use fleetworks_contracts::resource_admission::ResourceSettingsStatus;
use fleetworks_contracts::resource_admission::ResourceVector;
use fleetworks_contracts::resource_admission::GENERATION_FILE_NAME;
use tokio::sync::Mutex;

use crate::inbox_qa::CancellationToken;

const REFRESH_INTERVAL: Duration = Duration::from_secs(3);
const MINIMUM_FILE_CHECK_INTERVAL: Duration = Duration::from_millis(250);
const SHARED_CPU_RESERVE: u64 = 100;

struct State {
    desired: ResourceGeneration,
    effective: ResourceGeneration,
    effective_capacity: CapacitySnapshot,
    preferences_available: bool,
    last_file_check: Instant,
}

/// Resolve changes from the state directory already locked and validated by the companion.
pub struct EmbeddedResourceSettings {
    root: PathBuf,
    directory: Arc<File>,
    allocator: Arc<Allocator>,
    index_memory_reserve: u64,
    process_baseline: u64,
    state: Mutex<State>,
}

impl EmbeddedResourceSettings {
    /// Initialize the shared allowance after the companion has started its storage and index.
    pub async fn open(
        root: PathBuf,
        host_id: String,
        index_memory_reserve: u64,
        helper_ids: Vec<u32>,
    ) -> anyhow::Result<Self> {
        tokio::task::spawn_blocking(move || {
            let directory = Arc::new(File::open(&root)?);
            anyhow::ensure!(
                current_private_directory(&root, &directory),
                "Embedded resource state directory changed during startup"
            );
            let saved = read_preferences(&root);
            let previous = ResourceGeneration::read(&root).ok().flatten();
            let desired = saved.as_ref().copied().unwrap_or_default();
            let generation = match previous {
                Some(previous) if previous.desired == desired => previous.generation.max(1),
                Some(previous) => previous.generation.saturating_add(1),
                None => 1,
            };
            let desired = ResourceGeneration {
                desired,
                generation,
            };
            let preferences_available = saved.is_ok()
                && (previous == Some(desired) || persist_generation(&root, &directory, desired));
            let process_baseline = hardware::process_resident_bytes().unwrap_or_default();
            let baseline = process_baseline
                .saturating_add(helper_memory(&helper_ids))
                .saturating_add(index_memory_reserve);
            let observation = measure(
                &root,
                index_memory_reserve,
                process_baseline,
                baseline,
                &CapacitySnapshot::default(),
                ResourceVector::default(),
            );
            let capacity = CapacitySnapshot::new(host_id, generation, observation, desired.desired);
            Ok(Self {
                root,
                directory,
                allocator: Arc::new(Allocator::new(capacity.clone())),
                process_baseline,
                index_memory_reserve,
                state: Mutex::new(State {
                    desired,
                    effective: desired,
                    effective_capacity: capacity,
                    preferences_available,
                    last_file_check: Instant::now(),
                }),
            })
        })
        .await?
    }

    #[must_use]
    pub fn allocator(&self) -> &Arc<Allocator> {
        &self.allocator
    }

    /// Return the current accounting. Existing commitments can delay convergence.
    pub async fn status(&self) -> ResourceSettingsStatus {
        let mut state = self.state.lock().await;
        let (capacity, committed) = self.allocator.accounting();
        if committed.fits_within(capacity.capacity)
            && state.effective.generation != state.desired.generation
        {
            state.effective = state.desired;
            state.effective_capacity = capacity.clone();
        }
        ResourceSettingsStatus::new(
            state.desired.desired,
            capacity,
            state.effective.desired,
            state.effective_capacity.clone(),
            committed,
            state.preferences_available,
        )
    }

    /// Read only the watched private file, keeping the last valid budget on failure.
    pub async fn refresh(&self) {
        let mut state = self.state.lock().await;
        if state.last_file_check.elapsed() < MINIMUM_FILE_CHECK_INTERVAL {
            return;
        }
        state.last_file_check = Instant::now();
        let root = self.root.clone();
        let directory = Arc::clone(&self.directory);
        let desired = state.desired;
        let (previous, committed) = self.allocator.accounting();
        let process_baseline = self.process_baseline;
        let index_memory_reserve = self.index_memory_reserve;
        let preferences_available = state.preferences_available;
        let refresh = tokio::task::spawn_blocking(move || {
            if !current_private_directory(&root, &directory) {
                return None;
            }
            let preferences = read_preferences(&root).ok()?;
            if !current_private_directory(&root, &directory) {
                return None;
            }
            if preferences == desired.desired
                && previous.memory_measured
                && previous.disk_measured
                && previous.logical_cpu_count == logical_cpus()
            {
                return (preferences_available || persist_generation(&root, &directory, desired))
                    .then_some(None);
            }
            let observation = measure(
                &root,
                index_memory_reserve,
                process_baseline,
                previous.memory_baseline_bytes,
                &previous,
                committed,
            );
            let generation = desired.generation.checked_add(1)?;
            let mut capacity =
                CapacitySnapshot::new(previous.host_id, generation, observation, preferences);
            if preferences == desired.desired
                && capacity.logical_cpu_count == previous.logical_cpu_count
                && capacity.memory_measured == previous.memory_measured
                && capacity.disk_measured == previous.disk_measured
            {
                return (preferences_available || persist_generation(&root, &directory, desired))
                    .then_some(None);
            }
            // Already-written bytes stay occupied. During active growth the old reference
            // retains the reserve, and the fresh pressure check bounds remaining growth.
            if let Some(free) = hardware::filesystem_available_bytes(&root) {
                capacity.capacity.disk_bytes = capacity
                    .capacity
                    .disk_bytes
                    .min(free.saturating_sub(capacity.disk_reserve_bytes));
            }
            let desired = ResourceGeneration {
                desired: preferences,
                generation,
            };
            persist_generation(&root, &directory, desired).then_some(Some((desired, capacity)))
        })
        .await;
        match refresh {
            Ok(Some(Some((desired, capacity)))) => {
                state.preferences_available = self.allocator.apply(capacity);
                if state.preferences_available {
                    state.desired = desired;
                }
            }
            Ok(Some(None)) => state.preferences_available = true,
            _ => state.preferences_available = false,
        }
    }

    /// Refresh independently of an open settings pane for the life of the companion.
    pub async fn watch(&self, stop: &CancellationToken) {
        let mut interval = tokio::time::interval_at(
            tokio::time::Instant::now() + REFRESH_INTERVAL,
            REFRESH_INTERVAL,
        );
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = stop.cancelled() => return,
                _ = interval.tick() => self.refresh().await,
            }
        }
    }
}

fn current_private_directory(root: &Path, held_directory: &File) -> bool {
    let (Ok(held), Ok(current)) = (held_directory.metadata(), std::fs::symlink_metadata(root))
    else {
        return false;
    };
    current.is_dir()
        && current.mode() & 0o077 == 0
        && current.dev() == held.dev()
        && current.ino() == held.ino()
        && current.uid() == held.uid()
}

fn persist_generation(root: &Path, held_directory: &File, generation: ResourceGeneration) -> bool {
    if !current_private_directory(root, held_directory) {
        return false;
    }
    match home::write_json(&root.join(GENERATION_FILE_NAME), &generation) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(kind = ?error.kind(), "Could not persist Embedded resource generation");
            false
        }
    }
}

fn logical_cpus() -> u64 {
    std::thread::available_parallelism().map_or(1, |count| count.get() as u64)
}

fn helper_memory(pids: &[u32]) -> u64 {
    if pids.is_empty() {
        return 0;
    }
    let system = sysinfo::System::new_all();
    pids.iter()
        .filter_map(|&pid| system.process(sysinfo::Pid::from_u32(pid)))
        .fold(0, |total, process| total.saturating_add(process.memory()))
}

fn measure(
    root: &Path,
    index_memory_reserve: u64,
    process_baseline: u64,
    memory_baseline: u64,
    previous: &CapacitySnapshot,
    committed: ResourceVector,
) -> CapacityObservation {
    let memory = hardware::memory_reading();
    let resident = hardware::process_resident_bytes();
    let owned_rss = resident
        .unwrap_or(process_baseline)
        .saturating_sub(process_baseline)
        .min(committed.memory_bytes);
    let free_disk = hardware::filesystem_available_bytes(root);
    let disk_reference = match free_disk {
        Some(_) if previous.disk_measured && committed.disk_bytes != 0 => {
            previous.available_disk_bytes
        }
        value => value.unwrap_or_default(),
    };
    CapacityObservation {
        observed_at_ms: chrono::Utc::now().timestamp_millis().max(0) as u64,
        logical_cpu_count: logical_cpus(),
        cpu_reserve_millicores: SHARED_CPU_RESERVE,
        memory_baseline_bytes: memory_baseline,
        available_memory_bytes: memory
            .available_bytes
            .saturating_add(owned_rss)
            .saturating_sub(index_memory_reserve),
        available_disk_bytes: disk_reference,
        memory_measured: !memory.degraded && resident.is_some(),
        disk_measured: free_disk.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use argos_osint_core::storage::job_resources::Demand;
    use argos_osint_core::storage::job_resources::WorkId;
    use fleetworks_contracts::embedded_resources::EmbeddedResourcePreferences;
    use fleetworks_contracts::embedded_resources::ResourcePreset;
    use fleetworks_contracts::embedded_resources::FILE_NAME;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn changed_settings_persist_one_new_generation_across_restart() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let settings =
            EmbeddedResourceSettings::open(root.path().to_owned(), "host".into(), 0, Vec::new())
                .await
                .unwrap();
        let before = settings.status().await;
        let desired = EmbeddedResourcePreferences {
            cpu: ResourcePreset::Sixty,
            ..before.desired
        };
        home::write_json(&root.path().join(FILE_NAME), &desired).unwrap();
        settings.state.lock().await.last_file_check -= MINIMUM_FILE_CHECK_INTERVAL;
        settings.refresh().await;
        let changed = settings.status().await;
        assert_eq!(changed.effective, desired);
        assert_eq!(
            changed.effective_capacity.generation,
            before.effective_capacity.generation + 1
        );
        settings.state.lock().await.last_file_check -= MINIMUM_FILE_CHECK_INTERVAL;
        settings.refresh().await;
        assert_eq!(
            settings.status().await.effective_capacity.generation,
            changed.effective_capacity.generation
        );

        drop(settings);
        let restarted =
            EmbeddedResourceSettings::open(root.path().to_owned(), "host".into(), 0, Vec::new())
                .await
                .unwrap();
        assert_eq!(
            restarted.status().await.effective_capacity.generation,
            changed.effective_capacity.generation
        );
    }

    #[tokio::test]
    async fn effective_settings_converge_after_active_grants_drain() {
        let observation = CapacityObservation {
            logical_cpu_count: 2,
            ..Default::default()
        };
        let old = ResourceGeneration {
            desired: EmbeddedResourcePreferences {
                cpu: ResourcePreset::Eighty,
                ..Default::default()
            },
            generation: 1,
        };
        let old_capacity =
            CapacitySnapshot::new("host".into(), old.generation, observation, old.desired);
        let allocator = Arc::new(Allocator::new(old_capacity.clone()));
        let grant = allocator
            .reserve(
                WorkId::private("running".into()),
                Demand::fixed(ResourceVector {
                    cpu_millicores: 1_000,
                    ..Default::default()
                }),
                Instant::now(),
            )
            .expect("the existing allowance admits the job");
        let desired = ResourceGeneration {
            desired: EmbeddedResourcePreferences::default(),
            generation: 2,
        };
        let new_capacity = CapacitySnapshot::new(
            "host".into(),
            desired.generation,
            observation,
            desired.desired,
        );
        assert!(allocator.apply(new_capacity));
        let settings = EmbeddedResourceSettings {
            root: PathBuf::new(),
            directory: Arc::new(File::open(".").unwrap()),
            allocator,
            index_memory_reserve: 0,
            process_baseline: 0,
            state: Mutex::new(State {
                desired,
                effective: old,
                effective_capacity: old_capacity,
                preferences_available: true,
                last_file_check: Instant::now(),
            }),
        };
        let pending = settings.status().await;
        assert!(pending.applying());
        assert_eq!(pending.effective, old.desired);
        assert_eq!(pending.committed.cpu_millicores, 1_000);
        drop(grant);
        let applied = settings.status().await;
        assert!(!applied.applying());
        assert_eq!(applied.effective, desired.desired);
        assert_eq!(applied.committed, ResourceVector::default());
    }

    #[tokio::test]
    async fn a_replaced_directory_cannot_change_live_limits() {
        use std::os::unix::fs::DirBuilderExt;

        let parent = tempfile::tempdir().unwrap();
        let original = parent.path().join("embedded");
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(&original).unwrap();
        let settings =
            EmbeddedResourceSettings::open(original.clone(), "host".into(), 0, Vec::new())
                .await
                .unwrap();
        std::fs::rename(&original, parent.path().join("moved")).unwrap();
        builder.create(&original).unwrap();
        home::write_json(
            &original.join(FILE_NAME),
            &EmbeddedResourcePreferences {
                cpu: ResourcePreset::Eighty,
                ..Default::default()
            },
        )
        .unwrap();
        settings.state.lock().await.last_file_check -= MINIMUM_FILE_CHECK_INTERVAL;
        settings.refresh().await;
        let status = settings.status().await;
        assert_eq!(status.desired, EmbeddedResourcePreferences::default());
        assert!(!status.preferences_available);
    }
}
