//! Venture reads registered Vigil data. Only the standalone Vigil window
//! can request collection or internet actions through the private broker.
mod bridge;
mod fixtures;
#[cfg(test)]
mod tests;

use std::time::{Duration, Instant};

use fleetworks_contracts::context::{Permission, RegisteredContext};
use fleetworks_contracts::watch::{Command, Kind, Observation, Snapshot};
use rune::Tx;

use crate::app::State;
use crate::cloud::{Signal, Source};
use crate::connection::RequestTask;
use crate::workspace_navigation::WorkspaceRoute;

const REFRESH_SECONDS: f64 = 5.0;

enum StatusReporter {
    Studio,
    Bridge,
}

#[derive(Default)]
pub(crate) struct WatchState {
    bridge: Option<bridge::Broker>,
    snapshot: Option<Snapshot>,
    scope: Option<RegisteredContext>,
    exact_observation: Option<Observation>,
    error: Option<String>,
    refresh_at: f64,
    revision: u64,
    request: Option<RequestTask>,
    status_monitoring_at: Option<Instant>,
    status_shown: bool,
    status_reporter: Option<StatusReporter>,
    status_newest_id: u64,
}

impl WatchState {
    fn bridge_monitoring(&self, now: Instant) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(|broker| broker.is_monitoring(now))
    }

    fn record(&self, id: u64) -> Option<&Observation> {
        self.snapshot
            .as_ref()?
            .observations
            .iter()
            .find(|row| row.id == id)
            .or_else(|| self.exact_observation.as_ref().filter(|row| row.id == id))
    }
}

impl State {
    pub(crate) fn watch_supported(&self) -> bool {
        self.apps_supported()
            && self.connection.capabilities.as_ref().is_some_and(|caps| {
                caps.features
                    .iter()
                    .any(|feature| feature == fleetworks_contracts::watch::WATCH_FEATURE)
            })
    }

    fn watch_can_write(&self) -> bool {
        self.watch_supported() && self.permission(Permission::MaintainBackend)
    }

    fn watch_scope_matches(&self) -> bool {
        self.watch.scope.as_ref().is_some_and(|scope| {
            self.registration.context.as_ref().is_some_and(|active| {
                active.same_request_context(scope) && active.workstation_id == scope.workstation_id
            })
        })
    }

    pub(crate) fn watch_snapshot(&self) -> Option<&Snapshot> {
        (self.watch_supported() && self.watch_scope_matches())
            .then_some(self.watch.snapshot.as_ref())
            .flatten()
    }

    pub(crate) fn studio_vigil_unavailable(&self) -> bool {
        self.watch.error.is_some()
    }

    pub(crate) fn retained_watch_observation(&self, id: u64) -> Option<&Observation> {
        (self.watch_supported() && self.watch_scope_matches())
            .then(|| self.watch.record(id))
            .flatten()
    }

    pub(crate) fn open_vigil_handoff(&mut self, id: u64, tx: &mut Tx) {
        if id == 0 || !self.watch_supported() || self.has_active_confirmation() {
            return;
        }
        // Supersede any previous list request. A late response must not
        // overwrite the selection or restore an expired observation.
        self.watch.request = None;
        self.watch.revision = self.watch.revision.wrapping_add(1);
        self.watch.exact_observation = None;
        self.open_workspace_route(WorkspaceRoute::Studio, tx);
        self.open_studio_vigil_record(Some(id), tx);
    }

    pub(crate) fn vigil_refresh_pending(&self) -> bool {
        self.watch.request.is_some()
    }

    pub(crate) fn poll_watch(&mut self, now: f64, tx: &mut Tx) -> bool {
        if !self.watch_supported() || (self.watch.scope.is_some() && !self.watch_scope_matches()) {
            if self.watch.scope.is_some() || self.watch.bridge.is_some() {
                self.watch = WatchState::default();
                return true;
            }
            return false;
        }
        let studio = self.workspace_route() == WorkspaceRoute::Studio && self.studio_vigil_open();
        if self.fixture || !self.scoped_logs.window_focused || !studio {
            return false;
        }
        tx.wake_after(Duration::from_secs_f64(if self.watch.request.is_some() {
            REFRESH_SECONDS
        } else {
            (self.watch.refresh_at - now).max(0.5)
        }));
        if self.watch.request.is_none() && now >= self.watch.refresh_at {
            self.refresh_vigil_data();
            return true;
        }
        false
    }

    pub(crate) fn refresh_vigil_data(&mut self) {
        if self.fixture || self.watch.request.is_some() || !self.watch_supported() {
            return;
        }
        self.watch.refresh_at = self.clock + REFRESH_SECONDS;
        let selected = self.studio_vigil_selection();
        let Some(context) = self.registration.context.clone() else {
            return;
        };
        let Some(services) = self.services.as_ref() else {
            return;
        };
        let Some(ui) = services.ui.get().cloned() else {
            return;
        };
        let Some(client) = self
            .client
            .as_ref()
            .and_then(|client| client.with_registered_context(&context).ok())
        else {
            self.watch.error = Some("Registered connection unavailable".into());
            return;
        };
        if self.watch.scope.is_some() && !self.watch_scope_matches() {
            return;
        }
        self.watch.scope = Some(context.clone());
        self.watch.revision = self.watch.revision.wrapping_add(1);
        let revision = self.watch.revision;
        let epoch = self.connection.epoch;
        let origin = self.origin_revision();
        let task = services.runtime.spawn(async move {
            let result = async {
                let snapshot = client.watch(&Command::Status).await?;
                // The status window is shorter than the retained history.
                // Recheck the exact record on every poll to respect expiry.
                let exact = match selected {
                    Some(id) if !snapshot.observations.iter().any(|row| row.id == id) => {
                        bridge::retained_record(client.watch_observation(id).await)?
                            .filter(|row| row.id == id)
                    }
                    _ => None,
                };
                Ok::<_, fleetworks_contracts::ClientError>((snapshot, exact))
            }
            .await;
            ui.update(move |state, _| {
                if state.connection.epoch != epoch
                    || state.origin_revision() != origin
                    || state.watch.revision != revision
                    || state.watch.scope.as_ref() != Some(&context)
                    || !state.watch_supported()
                    || !state.watch_scope_matches()
                {
                    return;
                }
                state.watch.request = None;
                state.watch.exact_observation = None;
                match result {
                    Ok((snapshot, exact)) => {
                        state.watch.exact_observation = exact;
                        state.observe_watch_status(&snapshot);
                        state.watch.snapshot = Some(snapshot);
                        state.watch.error = None;
                    }
                    Err(_) => {
                        state.clear_watch_status();
                        state.watch.snapshot = None;
                        state.watch.error = Some("Vigil history unavailable".into());
                    }
                }
            });
        });
        self.watch.request = Some(RequestTask(task.abort_handle()));
    }

    fn clear_watch_status(&mut self) {
        self.watch.status_monitoring_at = None;
        self.watch.status_shown = false;
        self.watch.status_reporter = None;
    }

    // Only project confirmed status counts already returned to Studio. Never
    // infer running state from retained rows or copy raw subjects/details.
    fn observe_watch_status(&mut self, snapshot: &Snapshot) {
        let now = Instant::now();
        self.project_watch_status(snapshot, now, self.watch.bridge_monitoring(now));
    }

    fn project_watch_status(&mut self, snapshot: &Snapshot, now: Instant, bridge_active: bool) {
        if !snapshot.enabled {
            let studio = matches!(self.watch.status_reporter, Some(StatusReporter::Studio));
            self.clear_watch_status();
            if studio && !bridge_active {
                self.cloud.record(
                    Source::Vigil,
                    Signal::Verified,
                    "Monitoring stopped",
                    1,
                    self.clock,
                );
            }
            return;
        }
        self.watch.status_monitoring_at = Some(now);
        self.watch.status_shown = true;
        // A broker clears its heartbeat before Studio sees the disabled snapshot.
        // Keep its ownership through that gap so only its trace reports the stop.
        if bridge_active {
            self.watch.status_reporter = Some(StatusReporter::Bridge);
        } else if self.watch.status_reporter.is_none() {
            self.watch.status_reporter = Some(StatusReporter::Studio);
            self.cloud.record(
                Source::Vigil,
                Signal::Process,
                "Monitoring started",
                1,
                self.clock,
            );
        }
        let Some(boundary) = snapshot.session_after_id else {
            return;
        };
        let after = boundary.max(self.watch.status_newest_id);
        let (mut files, mut network, mut gaps, mut lookups, mut warnings) = (0, 0, 0, 0, 0);
        for row in snapshot.observations.iter().filter(|row| row.id > after) {
            self.watch.status_newest_id = self.watch.status_newest_id.max(row.id);
            match row.kind {
                Kind::File | Kind::Removed => files += 1,
                Kind::Socket | Kind::Interface | Kind::Request => network += 1,
                Kind::Gap => gaps += 1,
                Kind::Lookup => lookups += 1,
            }
            warnings += u64::from(row.warning.is_some() && !row.reviewed);
        }
        if bridge_active {
            return;
        }
        for (signal, label, units) in [
            (Signal::Transfer, "File activity observed", files),
            (Signal::Transfer, "Network activity observed", network),
            (Signal::Process, "Lookup results recorded", lookups),
            (Signal::Warning, "Coverage gaps", gaps),
            (Signal::Warning, "New warnings", warnings),
        ] {
            if units > 0 {
                self.cloud
                    .record(Source::Vigil, signal, label, units, self.clock);
            }
        }
    }
}

#[cfg(test)]
mod status_sync_tests {
    use super::*;

    fn row(id: u64, kind: Kind) -> Observation {
        Observation {
            id,
            kind,
            subject: "private-path".into(),
            detail: "private-detail".into(),
            ..Observation::default()
        }
    }

    #[test]
    fn studio_does_not_repeat_a_broker_stop_after_the_heartbeat_clears() {
        let mut state = crate::tests::registered_fixture();
        let now = Instant::now();
        let active = Snapshot {
            enabled: true,
            ..Snapshot::default()
        };
        let stopped = Snapshot::default();
        state.project_watch_status(&active, now, true);
        state.project_watch_status(&active, now, false);
        state.project_watch_status(&stopped, now, false);
        assert!(state.cloud.event_labels().is_empty());

        // A subsequent Studio-only session still emits both transitions once.
        state.project_watch_status(&active, now, false);
        state.project_watch_status(&stopped, now, false);
        state.project_watch_status(&stopped, now, false);
        assert_eq!(
            state.cloud.event_labels(),
            vec!["Monitoring started", "Monitoring stopped"]
        );
    }

    #[test]
    fn studio_status_projects_confirmed_monitoring_and_counts_without_private_text() {
        let mut state = crate::tests::registered_fixture();
        state.backend_kind = fleetworks_workstation::native::BackendKind::Local;
        state.advertise_watch_fixture();
        state.watch.scope = state.registration.context.clone();
        assert!(state.watch_supported());
        let mut snapshot = Snapshot {
            enabled: true,
            session_after_id: Some(10),
            observations: vec![
                row(12, Kind::Socket),
                Observation {
                    warning: Some("secret-warning".into()),
                    ..row(11, Kind::File)
                },
                row(10, Kind::Gap),
            ],
            ..Snapshot::default()
        };
        state.observe_watch_status(&snapshot);
        assert!(state.vigil_monitoring());
        let labels = state.cloud.event_labels();
        assert_eq!(
            labels,
            vec![
                "Monitoring started",
                "File activity observed",
                "Network activity observed",
                "New warnings",
            ]
        );
        let count_after_first = state.cloud.event_count();
        state.observe_watch_status(&snapshot);
        assert_eq!(state.cloud.event_count(), count_after_first);

        // Missing boundary never infers that retained rows just arrived.
        let no_boundary = Snapshot {
            enabled: true,
            session_after_id: None,
            observations: vec![row(13, Kind::File)],
            ..Snapshot::default()
        };
        state.observe_watch_status(&no_boundary);
        assert_eq!(state.cloud.event_count(), count_after_first);

        // Confirmed stop emits one verified event and drops monitoring state.
        snapshot.enabled = false;
        state.observe_watch_status(&snapshot);
        assert!(!state.vigil_monitoring());
        assert_eq!(state.cloud.event_count(), count_after_first + 1);
        assert_eq!(
            state.cloud.event_labels().last(),
            Some(&"Monitoring stopped")
        );

        // Transient failure clears monitoring freshness without latching.
        snapshot.enabled = true;
        state.observe_watch_status(&snapshot);
        assert!(state.vigil_monitoring());
        state.clear_watch_status();
        assert!(!state.vigil_monitoring());

        // Dropping registration immediately suppresses monitoring even if fresh.
        state.observe_watch_status(&snapshot);
        assert!(state.vigil_monitoring());
        state.registration.context = None;
        assert!(!state.vigil_monitoring());
    }
}
