//! Optional gateway host metrics for workstation telemetry.

use serde::Deserialize;

use crate::app::{Load, State};
use crate::connection::RequestTask;
use crate::theme::StatusTone;

const HOST_METRICS_MAX_AGE_SECS: f64 = 15.0;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct HostMetrics {
    pub cpu_percent: Option<f64>,
    pub memory_percent: Option<f64>,
    pub disk_percent: Option<f64>,
    pub network_kbps: Option<f64>,
    pub platform: Option<String>,
    pub chipset: Option<String>,
}

#[derive(Clone, Copy)]
pub(crate) struct HostResourceReading {
    pub(crate) value: Option<f64>,
    stale: bool,
}

impl HostResourceReading {
    pub(crate) fn percentage(self) -> String {
        self.value
            .map_or_else(|| "—".to_owned(), |value| format!("{value:.0}%"))
    }

    pub(crate) fn pressure(self) -> (StatusTone, &'static str) {
        match self.value {
            None => (StatusTone::Neutral, "unavailable"),
            Some(_) if self.stale => (StatusTone::Neutral, "stale"),
            Some(value) if value >= 95.0 => (StatusTone::Err, "critical pressure"),
            Some(value) if value >= 85.0 => (StatusTone::Warn, "elevated pressure"),
            Some(_) => (StatusTone::Ok, "normal pressure"),
        }
    }

    pub(crate) fn color(self) -> rune::Color {
        self.pressure().0.fg()
    }
}

pub(crate) fn host_pressure_description([cpu, memory, disk]: [HostResourceReading; 3]) -> String {
    format!(
        "CPU {}, memory {}, disk {}",
        cpu.pressure().1,
        memory.pressure().1,
        disk.pressure().1
    )
}

fn format_metrics_age(seconds: f64) -> String {
    let seconds = seconds as u64;
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m {}s", seconds / 60, seconds % 60)
    } else {
        format!("{}h {}m", seconds / 3600, (seconds % 3600) / 60)
    }
}

impl State {
    pub(crate) fn host_resource_readings(&self) -> [HostResourceReading; 3] {
        let values = match &self.host_metrics {
            Load::Ready(metrics) => [
                metrics.cpu_percent,
                metrics.memory_percent,
                metrics.disk_percent,
            ],
            _ => [None; 3],
        };
        values.map(|sample| HostResourceReading {
            value: sample.filter(|value| (0.0..=100.0).contains(value)),
            stale: self.host_metrics_stale(),
        })
    }

    pub(crate) fn apply_host_metrics(&mut self, result: Result<HostMetrics, String>) {
        match result {
            Ok(metrics) => {
                self.host_metrics = Load::Ready(metrics);
                self.host_metrics_observed_at = Some(self.clock);
                self.host_metrics_error = None;
            }
            Err(error) => {
                // Keep the last good values, but remember that they are no longer current.
                if matches!(self.host_metrics, Load::Ready(_)) {
                    self.host_metrics_error = Some(error);
                } else {
                    self.host_metrics = Load::Failed(error);
                }
            }
        }
    }

    fn host_metrics_stale(&self) -> bool {
        self.host_metrics_error.is_some()
            || self
                .host_metrics_observed_at
                .is_some_and(|at| self.clock - at > HOST_METRICS_MAX_AGE_SECS)
    }

    /// Observation age and optional refresh error for retained host telemetry.
    pub fn host_metrics_stale_notice(&self) -> Option<String> {
        if !self.host_metrics_stale() {
            return None;
        }
        let observation = self.host_metrics_observed_at.map(|at| {
            format!(
                "Stale: last read {} ago.",
                format_metrics_age((self.clock - at).max(0.0))
            )
        });
        match (observation, &self.host_metrics_error) {
            (Some(age), Some(error)) => Some(format!("{age} Latest refresh failed: {error}")),
            (Some(age), None) => Some(age),
            (None, Some(error)) => Some(format!("Stale: latest refresh failed: {error}")),
            (None, None) => None,
        }
    }

    pub fn refresh_host_metrics(&mut self) {
        if !self.connected()
            || !self.permission(fleetworks_contracts::context::Permission::ReadBackend)
            || self.host_metrics_request.is_some()
        {
            return;
        }
        let (Some(services), Some(client)) = (&self.services, &self.client) else {
            return;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return;
        };
        let client = client.clone();
        let epoch = self.connection.epoch;
        self.host_metrics_revision = self.host_metrics_revision.wrapping_add(1);
        let revision = self.host_metrics_revision;
        if !matches!(self.host_metrics, Load::Ready(_)) {
            self.host_metrics = Load::Loading;
        }
        let task = services.runtime.spawn(async move {
            let result: Result<HostMetrics, _> = client.get("/api/v1/host/metrics").await;
            ui.update(move |state, _| {
                if state.connection.epoch != epoch || state.host_metrics_revision != revision {
                    return;
                }
                state.host_metrics_request = None;
                state.apply_host_metrics(result.map_err(|error| error.to_string()));
            });
        });
        self.host_metrics_request = Some(RequestTask(task.abort_handle()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_host_readings_remain_unavailable_and_measured_zero_is_normal() {
        let mut state = State::fixture();
        state.apply_host_metrics(Ok(HostMetrics {
            cpu_percent: Some(0.0),
            memory_percent: Some(f64::NAN),
            disk_percent: Some(100.1),
            ..HostMetrics::default()
        }));
        let readings = state.host_resource_readings();
        let [cpu, memory, disk] = readings;
        assert_eq!(cpu.percentage(), "0%");
        assert_eq!(cpu.color(), StatusTone::Ok.fg());
        assert_eq!(memory.percentage(), "—");
        assert_eq!(memory.color(), StatusTone::Neutral.fg());
        assert_eq!(disk.percentage(), "—");
        assert_eq!(disk.color(), StatusTone::Neutral.fg());
        assert_eq!(
            host_pressure_description(readings),
            "CPU normal pressure, memory unavailable, disk unavailable"
        );
    }

    #[test]
    fn host_metrics_keep_last_values_and_flag_them_stale_until_recovery() {
        let metrics = || HostMetrics {
            cpu_percent: Some(10.0),
            ..HostMetrics::default()
        };
        let mut state = State::fixture();

        state.clock = 10.0;
        state.apply_host_metrics(Ok(metrics()));
        assert!(state.host_metrics_stale_notice().is_none());

        state.clock = 75.0;
        state.apply_host_metrics(Err("gateway timed out".into()));
        assert!(matches!(&state.host_metrics, Load::Ready(m) if m.cpu_percent == Some(10.0)));
        let notice = state
            .host_metrics_stale_notice()
            .expect("stale after failure");
        assert!(notice.contains("1m 5s"), "{notice}");
        assert!(notice.contains("gateway timed out"), "{notice}");

        state.clock = 80.0;
        state.apply_host_metrics(Ok(metrics()));
        assert!(state.host_metrics_stale_notice().is_none());
        assert_eq!(state.host_metrics_observed_at, Some(80.0));
    }

    #[test]
    fn first_host_metrics_failure_is_a_failed_read_not_stale_values() {
        let mut state = State::fixture();
        state.apply_host_metrics(Err("unreachable".into()));
        assert!(matches!(&state.host_metrics, Load::Failed(_)));
        assert!(state.host_metrics_stale_notice().is_none());
    }
}
