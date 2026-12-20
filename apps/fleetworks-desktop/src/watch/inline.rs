//! The combined workstation uses the same consent and expiring sampler
//! contract as a standalone window. Dropping its view ends the renewal task.
use std::time::Duration;

use fleetworks_contracts::watch::{Access, Command};
use fleetworks_contracts::Client;
use fleetworks_launch::{preferences, Product};
use serde_json::Value;
use tokio::sync::oneshot;

use super::{bridge::allowed, State};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Scope {
    pub files: bool,
    pub network: bool,
}

impl Scope {
    fn from_preferences(prefs: &Value) -> Option<Self> {
        let files = allowed(prefs, "files");
        let network = allowed(prefs, "network");
        (prefs.is_object() && allowed(prefs, "retain_history") && (files || network))
            .then_some(Self { files, network })
    }

    pub(super) fn description(self) -> &'static str {
        match (self.files, self.network) {
            (true, true) => "File changes in the selected folder and device network metadata, including registered send attempts. Other apps may appear.",
            (true, false) => "File changes in the selected folder only. Network monitoring is off.",
            (false, true) => "Device network metadata and registered send attempts only. Other apps may appear. File monitoring is off.",
            (false, false) => "No monitoring scope selected.",
        }
    }

    fn start(self, approved: Option<Self>, lease: u64) -> Option<Command> {
        (approved == Some(self) && lease != 0).then_some(Command::WindowStart {
            lease,
            files: self.files,
            network: self.network,
        })
    }
}

fn provider_command(command: &Command) -> bool {
    matches!(
        command,
        Command::Configure {
            access: Access::Updates | Access::Review
        } | Command::Refresh
            | Command::Lookup { .. }
            | Command::WindowRefresh
            | Command::WindowLookup { .. }
    )
}

impl State {
    pub(super) fn inline_scope(&self) -> Option<Scope> {
        if self.fixture {
            return Some(Scope {
                files: true,
                network: true,
            });
        }
        Scope::from_preferences(&preferences(Product::Vigil, &self.suite_workspace()).ok()?)
    }

    pub(super) fn scoped_start(&mut self) -> Option<Command> {
        let approved = self.watch.proposed_scope.take();
        let lease = if self.fixture {
            1
        } else {
            getrandom::u64().ok()?
        };
        self.inline_scope()?.start(approved, lease)
    }

    pub(super) fn provider_allowed(&self) -> bool {
        self.fixture
            || preferences(Product::Vigil, &self.suite_workspace())
                .is_ok_and(|prefs| prefs["providers"] == true)
    }

    pub(super) fn inline_allowed(&self, command: &Command) -> bool {
        !matches!(command, Command::Start)
            && (!provider_command(command) || self.provider_allowed())
    }
}

pub(super) async fn renew(
    client: Client,
    workspace: String,
    lease: u64,
    approved: Scope,
    mut closed: oneshot::Receiver<()>,
) {
    loop {
        tokio::select! {
            biased;
            _ = &mut closed => break,
            _ = tokio::time::sleep(Duration::from_millis(1400)) => {}
        }
        let current = preferences(Product::Vigil, &workspace)
            .ok()
            .and_then(|prefs| Scope::from_preferences(&prefs));
        if current != Some(approved) {
            break;
        }
        let pulse = Command::WindowPulse { lease };
        tokio::select! {
            biased;
            _ = &mut closed => break,
            response = client.watch(&pulse) => {
                if !response.is_ok_and(|snapshot|snapshot.enabled) {break;}
            }
        }
    }
    // On application shutdown, the owner also enforces the five-second
    // deadline independently if this final request cannot finish.
    let _ = client.watch(&Command::WindowStop { lease }).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn combined_window_cannot_expand_or_reuse_a_revoked_scope() {
        let files = Scope::from_preferences(&json!({"network":false})).unwrap();
        let network = Scope::from_preferences(&json!({"files":false})).unwrap();
        assert!(matches!(
            files.start(Some(files), 17),
            Some(Command::WindowStart {
                lease: 17,
                files: true,
                network: false
            })
        ));
        assert!(matches!(
            network.start(Some(network), 19),
            Some(Command::WindowStart {
                lease: 19,
                files: false,
                network: true
            })
        ));
        assert_eq!(files.start(None, 17), None);
        assert_eq!(network.start(Some(files), 17), None);
        assert_eq!(files.start(Some(files), 0), None);
        assert_eq!(
            Scope::from_preferences(&json!({"files":false,"network":false})),
            None
        );
        assert_eq!(
            Scope::from_preferences(&json!({"retain_history":false})),
            None
        );
    }

    #[test]
    fn provider_opt_out_allows_disabling_but_never_enabling_or_egress() {
        assert!(!provider_command(&Command::Configure {
            access: Access::Offline
        }));
        assert!(provider_command(&Command::Configure {
            access: Access::Updates
        }));
        assert!(provider_command(&Command::Configure {
            access: Access::Review
        }));
        assert!(provider_command(&Command::Refresh));
        assert!(provider_command(&Command::Lookup {
            id: 1,
            sha256: "a".repeat(64)
        }));
    }
}
