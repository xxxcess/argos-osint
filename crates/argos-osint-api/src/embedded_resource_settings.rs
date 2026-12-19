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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PreferencesStamp {
    Missing,
    Present {
        dev: u64,
        ino: u64,
        modified: std::time::SystemTime,
        len: u64,
    },
}

enum RefreshOutcome {
    Unchanged(PreferencesStamp),
    KeepDesired {
        stamp: Option<PreferencesStamp>,
    },
    Apply {
        desired: ResourceGeneration,
        capacity: CapacitySnapshot,
        stamp: Option<PreferencesStamp>,
    },
    Unavailable,
}

struct RefreshCheck {
    outcome: RefreshOutcome,
    read_performed: bool,
}

struct State {
    desired: ResourceGeneration,
    effective: ResourceGeneration,
    effective_capacity: CapacitySnapshot,
    preferences_available: bool,
    last_file_check: Instant,
    preferences_stamp: Option<PreferencesStamp>,
    #[cfg(test)]
    preferences_reads: u64,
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
            let stamp_before = preferences_file_stamp(&root);
            let saved = read_preferences(&root);
            let stamp_after = preferences_file_stamp(&root);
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
            let preferences_stamp = (preferences_available && stamp_before == stamp_after)
                .then_some(stamp_after)
                .flatten();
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
                    preferences_stamp,
                    #[cfg(test)]
                    preferences_reads: 1,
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
        self.refresh_with_mode(false).await;
    }

    /// Bypass the metadata cache and minimum-interval throttle for an explicit settings refresh.
    pub async fn force_refresh(&self) {
        self.refresh_with_mode(true).await;
    }

    async fn refresh_with_mode(&self, force: bool) {
        let mut state = self.state.lock().await;
        if !force && state.last_file_check.elapsed() < MINIMUM_FILE_CHECK_INTERVAL {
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
        let cached_stamp = (!force).then_some(state.preferences_stamp).flatten();
        let refresh = tokio::task::spawn_blocking(move || {
            if !current_private_directory(&root, &directory) {
                return RefreshCheck {
                    outcome: RefreshOutcome::Unavailable,
                    read_performed: false,
                };
            }
            let stamp_before = preferences_file_stamp(&root);
            if !force
                && preferences_available
                && previous.memory_measured
                && previous.disk_measured
                && previous.logical_cpu_count == logical_cpus()
            {
                if let (Some(previous_stamp), Some(current_stamp)) = (cached_stamp, stamp_before) {
                    if previous_stamp == current_stamp {
                        return RefreshCheck {
                            outcome: RefreshOutcome::Unchanged(current_stamp),
                            read_performed: false,
                        };
                    }
                }
            }
            let Ok(preferences) = read_preferences(&root) else {
                return RefreshCheck {
                    outcome: RefreshOutcome::Unavailable,
                    read_performed: true,
                };
            };
            if !current_private_directory(&root, &directory) {
                return RefreshCheck {
                    outcome: RefreshOutcome::Unavailable,
                    read_performed: true,
                };
            }
            let stamp_after = preferences_file_stamp(&root);
            let next_stamp = stamp_before.filter(|before| Some(*before) == stamp_after);
            if preferences == desired.desired
                && previous.memory_measured
                && previous.disk_measured
                && previous.logical_cpu_count == logical_cpus()
            {
                let outcome =
                    if preferences_available || persist_generation(&root, &directory, desired) {
                        RefreshOutcome::KeepDesired { stamp: next_stamp }
                    } else {
                        RefreshOutcome::Unavailable
                    };
                return RefreshCheck {
                    outcome,
                    read_performed: true,
                };
            }
            let observation = measure(
                &root,
                index_memory_reserve,
                process_baseline,
                previous.memory_baseline_bytes,
                &previous,
                committed,
            );
            let Some(generation) = desired.generation.checked_add(1) else {
                return RefreshCheck {
                    outcome: RefreshOutcome::Unavailable,
                    read_performed: true,
                };
            };
            let mut capacity =
                CapacitySnapshot::new(previous.host_id, generation, observation, preferences);
            if preferences == desired.desired
                && capacity.logical_cpu_count == previous.logical_cpu_count
                && capacity.memory_measured == previous.memory_measured
                && capacity.disk_measured == previous.disk_measured
            {
                let outcome =
                    if preferences_available || persist_generation(&root, &directory, desired) {
                        RefreshOutcome::KeepDesired { stamp: next_stamp }
                    } else {
                        RefreshOutcome::Unavailable
                    };
                return RefreshCheck {
                    outcome,
                    read_performed: true,
                };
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
            let outcome = if persist_generation(&root, &directory, desired) {
                RefreshOutcome::Apply {
                    desired,
                    capacity,
                    stamp: next_stamp,
                }
            } else {
                RefreshOutcome::Unavailable
            };
            RefreshCheck {
                outcome,
                read_performed: true,
            }
        })
        .await;
        match refresh {
            Ok(RefreshCheck {
                outcome,
                read_performed,
            }) => {
                #[cfg(test)]
                if read_performed {
                    state.preferences_reads += 1;
                }
                let _ = read_performed;
                match outcome {
                    RefreshOutcome::Unchanged(stamp) => {
                        state.preferences_available = true;
                        state.preferences_stamp = Some(stamp);
                    }
                    RefreshOutcome::KeepDesired { stamp } => {
                        state.preferences_available = true;
                        state.preferences_stamp = stamp;
                    }
                    RefreshOutcome::Apply {
                        desired,
                        capacity,
                        stamp,
                    } => {
                        state.preferences_available = self.allocator.apply(capacity);
                        if state.preferences_available {
                            state.desired = desired;
                            state.preferences_stamp = stamp;
                        } else {
                            state.preferences_stamp = None;
                        }
                    }
                    RefreshOutcome::Unavailable => {
                        state.preferences_available = false;
                        state.preferences_stamp = None;
                    }
                }
            }
            Err(_) => {
                state.preferences_available = false;
                state.preferences_stamp = None;
            }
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

fn preferences_file_stamp(root: &Path) -> Option<PreferencesStamp> {
    let path = root.join(fleetworks_contracts::embedded_resources::FILE_NAME);
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            // SAFETY: geteuid takes no arguments and returns the caller's effective UID.
            let owner = unsafe { libc::geteuid() };
            if meta.file_type().is_symlink()
                || !meta.is_file()
                || meta.uid() != owner
                || meta.mode() & 0o077 != 0
            {
                return None;
            }
            Some(PreferencesStamp::Present {
                dev: meta.dev(),
                ino: meta.ino(),
                modified: meta.modified().ok()?,
                len: meta.len(),
            })
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Some(PreferencesStamp::Missing)
        }
        Err(_) => None,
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
                preferences_stamp: None,
                preferences_reads: 0,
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

    #[tokio::test]
    async fn metadata_cache_skips_unchanged_reloads_detects_equal_length_renames_and_allows_force_refresh(
    ) {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let settings =
            EmbeddedResourceSettings::open(root.path().to_owned(), "host".into(), 0, Vec::new())
                .await
                .unwrap();
        assert_eq!(settings.state.lock().await.preferences_reads, 1);

        // Missing preferences file stays cached as Missing across idle refresh ticks.
        settings.state.lock().await.last_file_check -= MINIMUM_FILE_CHECK_INTERVAL;
        settings.refresh().await;
        assert_eq!(settings.state.lock().await.preferences_reads, 1);

        // Creating the file invalidates Missing -> Present and parses once.
        let path = root.path().join(FILE_NAME);
        let forty = EmbeddedResourcePreferences {
            cpu: ResourcePreset::Forty,
            ..EmbeddedResourcePreferences::default()
        };
        home::write_json(&path, &forty).unwrap();
        let forty_meta = std::fs::symlink_metadata(&path).unwrap();
        let fixed_mtime = forty_meta.modified().unwrap();
        settings.state.lock().await.last_file_check -= MINIMUM_FILE_CHECK_INTERVAL;
        settings.refresh().await;
        assert_eq!(settings.state.lock().await.preferences_reads, 2);
        assert_eq!(settings.status().await.desired, forty);

        // Unchanged file skips file read & JSON deserialization.
        settings.state.lock().await.last_file_check -= MINIMUM_FILE_CHECK_INTERVAL;
        settings.refresh().await;
        assert_eq!(settings.state.lock().await.preferences_reads, 2);

        // Equal-length atomic rename ("40" -> "60") with identical mtime & len must still reload
        // because `(dev, ino)` changed via `home::write_json`.
        let sixty = EmbeddedResourcePreferences {
            cpu: ResourcePreset::Sixty,
            ..EmbeddedResourcePreferences::default()
        };
        home::write_json(&path, &sixty).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(fixed_mtime)
            .unwrap();
        let sixty_meta = std::fs::symlink_metadata(&path).unwrap();
        assert_eq!(sixty_meta.len(), forty_meta.len());
        assert_eq!(sixty_meta.modified().unwrap(), fixed_mtime);
        assert_ne!(
            (sixty_meta.dev(), sixty_meta.ino()),
            (forty_meta.dev(), forty_meta.ino())
        );

        settings.state.lock().await.last_file_check -= MINIMUM_FILE_CHECK_INTERVAL;
        settings.refresh().await;
        assert_eq!(settings.state.lock().await.preferences_reads, 3);
        assert_eq!(settings.status().await.desired, sixty);

        // Explicit force_refresh bypasses both MINIMUM_FILE_CHECK_INTERVAL and metadata cache.
        settings.force_refresh().await;
        assert_eq!(settings.state.lock().await.preferences_reads, 4);

        // Removing the file invalidates Present -> Missing and caches Missing again.
        std::fs::remove_file(&path).unwrap();
        settings.state.lock().await.last_file_check -= MINIMUM_FILE_CHECK_INTERVAL;
        settings.refresh().await;
        assert_eq!(settings.state.lock().await.preferences_reads, 5);
        assert_eq!(
            settings.status().await.desired,
            EmbeddedResourcePreferences::default()
        );

        settings.state.lock().await.last_file_check -= MINIMUM_FILE_CHECK_INTERVAL;
        settings.refresh().await;
        assert_eq!(settings.state.lock().await.preferences_reads, 5);
    }
}
