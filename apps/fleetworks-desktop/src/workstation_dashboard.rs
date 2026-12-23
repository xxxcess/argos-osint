//! Optional gateway host metrics for workstation telemetry.

use fleetworks_contracts::context::Permission;
use fleetworks_contracts::ClientError;
use rune::Tx;
use serde::Deserialize;

use crate::app::Load;
use crate::app::State;
use crate::connection::RequestTask;
use crate::theme::StatusTone;

const HOST_METRICS_REFRESH_SECS: f64 = 5.0;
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
            Load::Ready(metrics) if self.fixture || self.permission(Permission::ReadBackend) => [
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

    fn host_metrics_stale_at(&self, now: f64) -> bool {
        self.host_metrics_error.is_some()
            || self
                .host_metrics_observed_at
                .is_some_and(|at| now - at >= HOST_METRICS_MAX_AGE_SECS)
    }

    fn host_metrics_stale(&self) -> bool {
        self.host_metrics_stale_at(self.clock)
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

    /// Forget telemetry and fence an admitted read when its authority is retired.
    pub(crate) fn clear_host_metrics(&mut self) -> bool {
        let changed = !matches!(self.host_metrics, Load::Idle)
            || self.host_metrics_request.is_some()
            || self.host_metrics_observed_at.is_some()
            || self.host_metrics_error.is_some();
        if changed {
            self.host_metrics = Load::Idle;
            self.host_metrics_request = None;
            self.host_metrics_observed_at = None;
            self.host_metrics_error = None;
            self.host_metrics_revision = self.host_metrics_revision.wrapping_add(1);
        }
        self.host_metrics_refresh_at = 0.0;
        changed
    }

    pub(crate) fn poll_host_metrics(&mut self, previous_clock: f64, now: f64, tx: &mut Tx) -> bool {
        if self.fixture {
            return false;
        }
        if !self.permission(Permission::ReadBackend) {
            return self.clear_host_metrics();
        }

        // A scheduled wake runs poll without committing the view. Explicitly mark the
        // freshness or age change even when the request is slow or paused by loss of focus.
        let stale = self.host_metrics_stale_at(now);
        let mut changed = stale != self.host_metrics_stale_at(previous_clock);
        if let Some(observed) = self.host_metrics_observed_at {
            if !stale {
                tx.wake_at(observed + HOST_METRICS_MAX_AGE_SECS);
            }
            if self.host_pulse_open {
                let age = (now - observed).max(0.0).floor();
                tx.wake_at(observed + age + 1.0);
                changed |= age != (previous_clock - observed).max(0.0).floor();
            }
        }

        // Host Pulse belongs to the shared shell. Its read cadence is independent of
        // workspace routing and whether the operator has opened its details.
        if self.scoped_logs.window_focused && self.host_metrics_request.is_none() {
            if now >= self.host_metrics_refresh_at {
                changed |= self.refresh_host_metrics();
            }
            if self.host_metrics_request.is_none() && self.host_metrics_refresh_at > now {
                tx.wake_at(self.host_metrics_refresh_at);
            }
        }
        changed
    }

    pub fn refresh_host_metrics(&mut self) -> bool {
        if self.fixture
            || !self.permission(Permission::ReadBackend)
            || self.host_metrics_request.is_some()
        {
            return false;
        }
        let (Some(services), Some(client)) = (&self.services, &self.client) else {
            return false;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return false;
        };
        let client = client.clone();
        let epoch = self.connection.epoch;
        let origin = self.origin_revision();
        self.host_metrics_revision = self.host_metrics_revision.wrapping_add(1);
        let revision = self.host_metrics_revision;
        self.host_metrics_refresh_at = self.clock + HOST_METRICS_REFRESH_SECS;
        if matches!(self.host_metrics, Load::Idle | Load::Pending) {
            self.host_metrics = Load::Loading;
        }
        let task = services.runtime.spawn(async move {
            let result = client.get("/api/v1/host/metrics").await;
            ui.update(move |state, tx| {
                state.complete_host_metrics_refresh(epoch, origin, revision, tx.clock(), result);
            });
        });
        self.host_metrics_request = Some(RequestTask(task.abort_handle()));
        true
    }

    fn complete_host_metrics_refresh(
        &mut self,
        epoch: u64,
        origin: u64,
        revision: u64,
        now: f64,
        result: Result<HostMetrics, ClientError>,
    ) {
        if self.connection.epoch != epoch || self.host_metrics_revision != revision {
            return;
        }
        self.host_metrics_request = None;
        if self.origin_revision() != origin || !self.permission(Permission::ReadBackend) {
            self.clear_host_metrics();
            return;
        }
        if matches!(result, Err(ClientError::Status(401 | 403))) {
            self.host_metrics_observed_at = None;
            self.host_metrics_error = None;
            self.host_metrics =
                Load::Failed("Host metrics are unavailable for this connection".into());
            return;
        }
        let successful = result.is_ok();
        self.apply_host_metrics(result.map_err(|error| error.to_string()));
        if successful {
            // Effect callbacks may run before the next poll updates the State clock.
            self.host_metrics_observed_at = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use fleetworks_contracts::capabilities::Capabilities;
    use fleetworks_contracts::ipc::read_frame;
    use fleetworks_contracts::ipc::write_frame;
    use fleetworks_contracts::ipc::IpcEnvelope;
    use fleetworks_contracts::ipc::IpcHelloAck;
    use fleetworks_contracts::ipc::IpcOperation;
    use fleetworks_contracts::ipc::LocalIpcClient;
    use fleetworks_contracts::Client;
    use fleetworks_workstation::native::BackendKind;
    use rune::Env;
    use rune::Runtime;

    use crate::app;
    use crate::app::Page;
    use crate::connection::ConnectionStatus;
    use crate::connection::GatewayEffects;

    use super::*;

    fn connected_tools() -> State {
        let mut state = State::default();
        state.backend_kind = BackendKind::Remote;
        state.page = Page::Tools;
        state.connection.status = ConnectionStatus::Connected;
        let mut capabilities = Capabilities::default();
        capabilities.permissions.push(Permission::ReadBackend);
        state.connection.capabilities = Some(capabilities);
        state
    }

    fn complete_sample(state: &mut State, now: f64, result: Result<HostMetrics, ClientError>) {
        state.complete_host_metrics_refresh(
            state.connection.epoch,
            state.origin_revision(),
            state.host_metrics_revision,
            now,
            result,
        );
    }

    fn sample(cpu: f64) -> HostMetrics {
        HostMetrics {
            cpu_percent: Some(cpu),
            ..HostMetrics::default()
        }
    }

    #[tokio::test]
    async fn host_metrics_refresh_on_tools_with_details_closed_or_open() {
        let (client_stream, mut companion) = tokio::io::duplex(16 * 1024);
        let handshake = tokio::spawn(async move {
            assert!(matches!(
                read_frame(&mut companion).await.unwrap(),
                Some(IpcEnvelope::Hello(_))
            ));
            write_frame(
                &mut companion,
                &IpcEnvelope::HelloAck(IpcHelloAck::compatible(None, None)),
            )
            .await
            .unwrap();
            companion
        });
        let ipc = LocalIpcClient::connect_stream(client_stream, "fleetworks-desktop", "0.2.1")
            .await
            .expect("synthetic Embedded transport");
        let mut companion = handshake.await.unwrap();
        let app = rune::App::new(app::spec());
        let effects = Arc::new(GatewayEffects::new(tokio::runtime::Handle::current()));
        effects.install_ui(app.handle()).unwrap();

        let mut state = connected_tools();
        state.backend_kind = BackendKind::Local;
        state.scoped_logs.window_focused = true;
        state.client = Some(Client::from_local_ipc(Arc::new(ipc)));
        state.services = Some(effects);
        let mut runtime = Runtime::new(state, app::view, (1100.0, 700.0), Env::new(true, 1.0));
        runtime.poll = app::spec().poll;
        runtime.set_system_reduced_motion(true);

        async fn expect_read(companion: &mut tokio::io::DuplexStream) {
            let frame = tokio::time::timeout(Duration::from_secs(2), read_frame(companion))
                .await
                .expect("Host Pulse automatically requested data")
                .expect("valid companion request");
            assert!(matches!(
                frame,
                Some(IpcEnvelope::Request {
                    op: IpcOperation::HostMetrics,
                    ..
                })
            ));
        }

        runtime.frame(0.0);
        assert!(runtime
            .find(crate::views::WORKSTATION_FOLDER_TOGGLE)
            .is_some());
        assert!(runtime.find("toolbar-telemetry").is_none());
        assert!(!runtime.state.host_pulse_open);
        expect_read(&mut companion).await;
        runtime.update(|state, tx| complete_sample(state, tx.clock(), Ok(sample(10.0))));
        runtime.frame(4.5);
        assert!(runtime.state.host_metrics_request.is_none());

        runtime.frame(5.0);
        expect_read(&mut companion).await;
        runtime.update(|state, tx| complete_sample(state, tx.clock(), Ok(sample(88.0))));
        runtime.frame(5.1);
        assert_eq!(
            runtime.state.host_resource_readings()[0].percentage(),
            "88%"
        );
        assert!(!runtime.state.host_pulse_open);

        runtime.update(|state, _| state.host_pulse_open = true);
        runtime.frame(5.2);
        assert!(runtime.accessibility_json().to_string().contains("88.0%"));
        runtime.frame(10.0);
        expect_read(&mut companion).await;
        runtime.update(|state, tx| complete_sample(state, tx.clock(), Ok(sample(42.0))));
        runtime.frame(10.1);
        assert!(runtime.accessibility_json().to_string().contains("42.0%"));
        assert!(runtime.state.host_pulse_open);
    }

    #[test]
    fn aging_requests_a_view_commit_even_when_polling_is_paused() {
        let mut state = connected_tools();
        state.apply_host_metrics(Ok(sample(40.0)));
        state.clock = 15.0;
        assert!(state.poll_host_metrics(14.9, 15.0, &mut Tx::default()));
        assert_eq!(state.host_resource_readings()[0].pressure().1, "stale");
        assert!(state.host_metrics_stale_notice().unwrap().contains("15s"));
        assert!(!state.poll_host_metrics(15.0, 16.0, &mut Tx::default()));

        state.host_pulse_open = true;
        state.clock = 16.0;
        assert!(state.poll_host_metrics(15.0, 16.0, &mut Tx::default()));
        assert!(state.host_metrics_stale_notice().unwrap().contains("16s"));
    }

    #[test]
    fn denied_host_reads_retire_retained_values_and_old_callbacks() {
        let mut state = connected_tools();
        state.apply_host_metrics(Ok(sample(40.0)));
        complete_sample(&mut state, 5.0, Err(ClientError::Status(403)));
        assert!(matches!(state.host_metrics, Load::Failed(_)));
        assert!(state.host_metrics_observed_at.is_none());
        assert_eq!(state.host_resource_readings()[0].percentage(), "—");

        let (epoch, origin, revision) = (
            state.connection.epoch,
            state.origin_revision(),
            state.host_metrics_revision,
        );
        state.invalidate_origin();
        state.complete_host_metrics_refresh(epoch, origin, revision, 10.0, Ok(sample(88.0)));
        assert!(matches!(state.host_metrics, Load::Idle));
    }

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
        assert_eq!(cpu.pressure().0, StatusTone::Ok);
        assert_eq!(memory.percentage(), "—");
        assert_eq!(memory.pressure().0, StatusTone::Neutral);
        assert_eq!(disk.percentage(), "—");
        assert_eq!(disk.pressure().0, StatusTone::Neutral);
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
