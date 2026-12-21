//! Venture reads registered Vigil data. Only the standalone Vigil window
//! can request collection or internet actions through the private broker.
mod bridge;
mod fixtures;
#[cfg(test)]
mod tests;

use std::time::Duration;

use fleetworks_contracts::context::{Permission, RegisteredContext};
use fleetworks_contracts::watch::{Command, Observation, Snapshot};
use rune::Tx;

use crate::app::State;
use crate::connection::RequestTask;
use crate::workspace_navigation::WorkspaceRoute;

const REFRESH_SECONDS: f64 = 5.0;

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
}

impl WatchState {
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
                        state.watch.snapshot = Some(snapshot);
                        state.watch.error = None;
                    }
                    Err(_) => {
                        state.watch.snapshot = None;
                        state.watch.error = Some("Vigil history unavailable".into());
                    }
                }
            });
        });
        self.watch.request = Some(RequestTask(task.abort_handle()));
    }
}
