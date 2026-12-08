//! Typed resource accounting and settings status for Embedded companion IPC.

use serde::Deserialize;
use serde::Serialize;

use crate::embedded_resources::EmbeddedResourcePreferences;

/// Advertised only by the Embedded host that owns the shared allocator.
pub const RESOURCE_ADMISSION_FEATURE: &str = "resource-admission-v1";
/// Logical IPC route. There is no HTTP resource-preference endpoint.
pub const RESOURCE_ADMISSION_PATH: &str = "/internal/ipc/resource-admission";
/// Companion-owned generation receipt separate from the desktop preferences.
pub const GENERATION_FILE_NAME: &str = "resource-admission-generation.json";
const DISK_SAFETY_RESERVE: u64 = 256 * 1024 * 1024;

/// All three resources are reserved and released together.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceVector {
    pub cpu_millicores: u64,
    pub memory_bytes: u64,
    pub disk_bytes: u64,
}

impl ResourceVector {
    #[must_use]
    pub fn fits_within(self, capacity: Self) -> bool {
        self.cpu_millicores <= capacity.cpu_millicores
            && self.memory_bytes <= capacity.memory_bytes
            && self.disk_bytes <= capacity.disk_bytes
    }
}

/// Reference readings taken on the execution host before making a new budget.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CapacityObservation {
    pub observed_at_ms: u64,
    pub logical_cpu_count: u64,
    pub cpu_reserve_millicores: u64,
    pub memory_baseline_bytes: u64,
    pub available_memory_bytes: u64,
    pub available_disk_bytes: u64,
    pub memory_measured: bool,
    pub disk_measured: bool,
}

/// A generation's stable reference and allowance for additional job work.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CapacitySnapshot {
    pub host_id: String,
    pub generation: u64,
    pub observed_at_ms: u64,
    pub logical_cpu_count: u64,
    pub available_memory_bytes: u64,
    pub available_disk_bytes: u64,
    pub memory_baseline_bytes: u64,
    pub disk_reserve_bytes: u64,
    pub memory_measured: bool,
    pub disk_measured: bool,
    pub capacity: ResourceVector,
}

impl CapacitySnapshot {
    /// Apply independent presets once to the host's reference readings.
    #[must_use]
    pub fn new(
        host_id: String,
        generation: u64,
        observation: CapacityObservation,
        preferences: EmbeddedResourcePreferences,
    ) -> Self {
        let share =
            |capacity: u64, percent: u8| (u128::from(capacity) * u128::from(percent) / 100) as u64;
        let cpu_millicores = share(
            observation.logical_cpu_count.saturating_mul(1_000),
            preferences.cpu.percent(),
        )
        .saturating_sub(observation.cpu_reserve_millicores);
        let memory_bytes = if observation.memory_measured {
            share(
                observation.available_memory_bytes,
                preferences.memory.percent(),
            )
        } else {
            0
        };
        let disk_bytes = if observation.disk_measured {
            share(observation.available_disk_bytes, preferences.disk.percent()).min(
                observation
                    .available_disk_bytes
                    .saturating_sub(DISK_SAFETY_RESERVE),
            )
        } else {
            0
        };
        Self {
            host_id,
            generation,
            observed_at_ms: observation.observed_at_ms,
            logical_cpu_count: observation.logical_cpu_count,
            available_memory_bytes: observation.available_memory_bytes,
            available_disk_bytes: observation.available_disk_bytes,
            memory_baseline_bytes: observation.memory_baseline_bytes,
            disk_reserve_bytes: observation
                .available_disk_bytes
                .saturating_sub(disk_bytes)
                .max(DISK_SAFETY_RESERVE),
            memory_measured: observation.memory_measured,
            disk_measured: observation.disk_measured,
            capacity: ResourceVector {
                cpu_millicores,
                memory_bytes,
                disk_bytes,
            },
        }
    }
}

/// The current resource or dependency reason for a ready job's wait.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ResourceWait {
    Cpu,
    Memory,
    Disk,
    TelemetryUnavailable,
    NeedsSmallerPlan,
    FairTurn,
    Source,
    ParentInput,
}

impl ResourceWait {
    /// Stable phase value for older job projections.
    #[must_use]
    pub const fn phase(self) -> &'static str {
        match self {
            Self::Cpu => "waiting_for_cpu",
            Self::Memory => "waiting_for_memory",
            Self::Disk => "waiting_for_disk_space",
            Self::TelemetryUnavailable => "resource_measurement_unavailable",
            Self::NeedsSmallerPlan => "resource_plan_too_large",
            Self::FairTurn => "waiting_for_resource_turn",
            Self::Source => "waiting_for_source",
            Self::ParentInput => "waiting_for_parent_input",
        }
    }

    /// Decode only the explicit resource/dependency phases written by admission.
    #[must_use]
    pub fn from_phase(phase: &str) -> Option<Self> {
        [
            Self::Cpu,
            Self::Memory,
            Self::Disk,
            Self::TelemetryUnavailable,
            Self::NeedsSmallerPlan,
            Self::FairTurn,
            Self::Source,
            Self::ParentInput,
        ]
        .into_iter()
        .find(|reason| reason.phase() == phase)
    }

    /// Concise job state for list rows.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Source => "Waiting for source",
            Self::ParentInput => "Waiting for parent input",
            Self::NeedsSmallerPlan => "Needs smaller plan",
            _ => "Waiting for resources",
        }
    }

    /// The limiting factor for job details.
    #[must_use]
    pub const fn detail(self) -> &'static str {
        match self {
            Self::Cpu => "CPU capacity",
            Self::Memory => "Memory headroom",
            Self::Disk => "Disk space",
            Self::TelemetryUnavailable => "Host measurements unavailable",
            Self::NeedsSmallerPlan => "Requested resources exceed this computer’s allowance",
            Self::FairTurn => "Resources are reserved for an older waiting job",
            Self::Source => "Another job is writing this source",
            Self::ParentInput => "The parent job has yet to commit input",
        }
    }
}

/// Live resource information for an authorized, exact job.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct JobResources {
    pub requested: ResourceVector,
    pub granted: Option<ResourceVector>,
    pub waiting: Option<ResourceWait>,
    pub generation: u64,
    pub draining: bool,
}

/// The saved preferences and the checkpoint-adjusted settings in effect.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ResourceSettingsStatus {
    pub desired: EmbeddedResourcePreferences,
    pub desired_capacity: CapacitySnapshot,
    pub effective: EmbeddedResourcePreferences,
    pub effective_capacity: CapacitySnapshot,
    pub committed: ResourceVector,
    pub preferences_available: bool,
}

impl ResourceSettingsStatus {
    #[must_use]
    pub fn new(
        desired: EmbeddedResourcePreferences,
        desired_capacity: CapacitySnapshot,
        effective: EmbeddedResourcePreferences,
        effective_capacity: CapacitySnapshot,
        committed: ResourceVector,
        preferences_available: bool,
    ) -> Self {
        Self {
            desired,
            desired_capacity,
            effective,
            effective_capacity,
            committed,
            preferences_available,
        }
    }

    #[must_use]
    pub fn applying(&self) -> bool {
        self.desired_capacity.generation != self.effective_capacity.generation
    }
}

/// Companion operations never accept limits, paths or job ownership from the client.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum ResourceAdmissionRequest {
    SettingsStatus,
    RefreshSettings,
    JobStatus { job_id: String },
}

/// The last desired generation durably accepted by the selected companion.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceGeneration {
    pub desired: EmbeddedResourcePreferences,
    pub generation: u64,
}

impl ResourceGeneration {
    /// Read the bounded, owner-only generation receipt under the private state root.
    #[cfg(unix)]
    pub fn read(state_dir: &std::path::Path) -> std::io::Result<Option<Self>> {
        crate::embedded_resources::read_private_resource_json(state_dir, GENERATION_FILE_NAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embedded_resources::ResourcePreset;

    const MIB: u64 = 1024 * 1024;

    #[test]
    fn allowance_preserves_fractional_cpu_and_independent_presets() {
        let snapshot = CapacitySnapshot::new(
            "embedded".into(),
            1,
            CapacityObservation {
                logical_cpu_count: 1,
                cpu_reserve_millicores: 100,
                memory_baseline_bytes: 250 * MIB,
                available_memory_bytes: 1_000 * MIB,
                available_disk_bytes: 1_000 * MIB,
                memory_measured: true,
                disk_measured: true,
                ..Default::default()
            },
            EmbeddedResourcePreferences {
                cpu: ResourcePreset::Forty,
                memory: ResourcePreset::Sixty,
                disk: ResourcePreset::Eighty,
            },
        );
        assert_eq!(snapshot.capacity.cpu_millicores, 300);
        assert_eq!(snapshot.capacity.memory_bytes, 600 * MIB);
        assert_eq!(snapshot.capacity.disk_bytes, 744 * MIB);
        assert_eq!(snapshot.disk_reserve_bytes, 256 * MIB);
    }

    #[test]
    fn missing_readings_never_grant_memory_or_disk() {
        let snapshot = CapacitySnapshot::new(
            "embedded".into(),
            1,
            CapacityObservation {
                logical_cpu_count: 8,
                available_memory_bytes: 1_000 * MIB,
                available_disk_bytes: 1_000 * MIB,
                ..Default::default()
            },
            EmbeddedResourcePreferences::default(),
        );
        assert_eq!(snapshot.capacity.memory_bytes, 0);
        assert_eq!(snapshot.capacity.disk_bytes, 0);
    }
}
