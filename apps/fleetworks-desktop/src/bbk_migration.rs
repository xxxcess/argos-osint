//! Venture requests an owner transfer over the existing registered IPC session.
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::ipc::BbkMigration;

use crate::app::State;

use crate::connection::RequestTask;
use fleetworks_contracts::{Client, ClientError};
use std::future::Future;

impl State {
    /// Apps are only served by an Embedded companion to a registered workstation.
    pub(crate) fn apps_supported(&self) -> bool {
        self.connected()
            && self.is_local_backend()
            && self.registration.context.is_some()
            && self.permission(Permission::ReadWorkstationActivity)
    }

    fn bbk_client(&self) -> Option<Client> {
        let client = self.client.as_ref()?;
        let context = self.registration.context.as_ref()?;
        client.with_registered_context(context).ok()
    }

    /// Run one companion request and apply its result on the UI thread, fenced by epoch.
    fn bbk_launch<T, Fut>(
        &self,
        op: impl FnOnce(Client) -> Fut,
        apply: impl FnOnce(&mut State, Result<T, String>) + Send + 'static,
    ) -> Option<RequestTask>
    where
        T: Send + 'static,
        Fut: Future<Output = Result<T, ClientError>> + Send + 'static,
    {
        let services = self.services.as_ref()?;
        let ui = services.ui.get().cloned()?;
        let client = self.bbk_client()?;
        let epoch = self.connection.epoch;
        let origin = self.origin_revision();
        let registration = self.registration.context.clone()?;
        let future = op(client);
        let task = services.runtime.spawn(async move {
            let result = future.await.map_err(|error| error.to_string());
            ui.update(move |state, _| {
                if state.connection.epoch == epoch
                    && state.origin_revision() == origin
                    && state.apps_supported()
                    && state
                        .registration
                        .context
                        .as_ref()
                        .is_some_and(|current| current.same_request_context(&registration))
                {
                    apply(state, result);
                }
            });
        });
        Some(RequestTask(task.abort_handle()))
    }

    pub(crate) fn migrate_bbk(&mut self, rollback: bool) {
        if self
            .venture
            .migration_request
            .as_ref()
            .is_some_and(|task| !task.0.is_finished())
        {
            return;
        }
        if self.fixture
            || !self.apps_supported()
            || !self.permission(Permission::MaintainBackend)
            || !self.permission(Permission::SubmitInteractive)
        {
            self.venture.migration_status =
                Some("Connect to Embedded with permission to maintain this workspace.".into());
            return;
        }
        let operation = if rollback {
            BbkMigration::Rollback
        } else {
            BbkMigration::Migrate
        };
        self.venture.migration_status = Some("Verifying saved matches…".into());
        self.venture.migration_request = self.bbk_launch(
            move |client| async move { client.bbk_migration(operation).await },
            move |state, result| {
                state.venture.migration_request = None;
                state.refresh_migration_marker();
                let status = match result {
                    Ok(count) if rollback => format!("Restored {count} matches to Embedded."),
                    Ok(count) => format!(
                        "Verified {count} matches in BBK. Embedded retains a read-only copy."
                    ),
                    Err(_) if rollback => {
                        "Close BBK and reconcile any newer progress before trying again.".into()
                    }
                    Err(_) => {
                        "Close BBK, pause games and check available space before trying again."
                            .into()
                    }
                };
                state.venture.migration_status = Some(status);
            },
        );
        if self.venture.migration_request.is_none() {
            self.venture.migration_status = Some("Reconnect to Embedded and try again.".into());
        }
    }
}
