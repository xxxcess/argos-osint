//! One BBK service lives on the Embedded companion's existing datastore and private IPC.

use std::path::Path;

use argos_osint_api::bbk::BbkService;
use argos_osint_api::bbk::NeuralPolicyPaths;
use argos_osint_core::storage::repo::Repository;

const MOE_CHECKPOINT: &str = "fleetworks-moe.pt";

/// Owns the companion's BBK service for its lifetime.
pub(crate) struct BbkWorker {
    service: BbkService,
}

impl BbkWorker {
    pub(crate) fn new(repo: &Repository, state_root: &Path) -> Self {
        let service = match installed_policy(state_root) {
            Some(paths) => BbkService::with_neural_policy(repo.clone(), paths),
            None => BbkService::new(repo.clone()),
        };
        Self { service }
    }

    pub(crate) fn service(&self) -> BbkService {
        self.service.clone()
    }

    pub(crate) async fn start(&self) {
        if self.service.start().await {
            tracing::info!(role = "local-ipc", app = "bbk", "BBK app ready");
        } else {
            tracing::warn!(
                role = "local-ipc",
                app = "bbk",
                "BBK storage is unavailable"
            );
        }
    }

    pub(crate) fn stop(&self) {
        self.service.stop();
    }
}

fn installed_policy(state_root: &Path) -> Option<NeuralPolicyPaths> {
    let model = state_root.join("models").join("bbk");
    let moe = model.join(MOE_CHECKPOINT);
    // The workstation MoE pack also ships a legacy checkpoint. Its manifest
    // preserves the configured pack identity if the MoE weights are removed.
    let checkpoint = if moe.exists() || model.join("manifest.json").exists() {
        if !model.join("decision_head.py").is_file() {
            return None;
        }
        moe
    } else {
        model.join("imitated.pt")
    };
    let paths = NeuralPolicyPaths {
        python: model.join("venv").join("bin").join("python"),
        runner: model.join("runner.py"),
        checkpoint,
    };
    (paths.python.is_file()
        && paths.runner.is_file()
        && model.join("features.py").is_file()
        && paths.checkpoint.is_file())
    .then_some(paths)
}

#[cfg(test)]
mod tests {
    use super::installed_policy;
    use super::MOE_CHECKPOINT;
    use std::fs;

    #[test]
    fn incomplete_moe_pack_does_not_activate_its_legacy_checkpoint() {
        let root = tempfile::tempdir().unwrap();
        let model = root.path().join("models/bbk");
        fs::create_dir_all(model.join("venv/bin")).unwrap();
        for file in ["venv/bin/python", "runner.py", "features.py", "imitated.pt"] {
            fs::write(model.join(file), file).unwrap();
        }
        let legacy = installed_policy(root.path()).unwrap();
        assert_eq!(legacy.checkpoint, model.join("imitated.pt"));

        let manifest = model.join("manifest.json");
        let head = model.join("decision_head.py");
        let checkpoint = model.join(MOE_CHECKPOINT);
        fs::write(manifest, br#"{"checkpoint":"fleetworks-moe.pt"}"#).unwrap();
        fs::write(&head, b"head").unwrap();
        fs::write(&checkpoint, b"checkpoint").unwrap();
        assert_eq!(
            installed_policy(root.path()).unwrap().checkpoint,
            checkpoint
        );

        fs::remove_file(&checkpoint).unwrap();
        assert!(installed_policy(root.path()).is_none());

        fs::write(&checkpoint, b"restored").unwrap();
        fs::remove_file(&head).unwrap();
        assert!(installed_policy(root.path()).is_none());

        fs::write(head, b"head").unwrap();
        assert_eq!(
            installed_policy(root.path()).unwrap().checkpoint,
            checkpoint
        );
    }
}
