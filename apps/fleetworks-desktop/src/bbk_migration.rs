//! Venture requests an owner transfer over the existing registered IPC session.
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::ipc::BbkMigration;

use crate::app::State;

impl State {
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
