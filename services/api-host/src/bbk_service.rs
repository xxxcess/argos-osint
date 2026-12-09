//! One BBK service lives on the Embedded companion's existing datastore and private IPC.

use std::path::Path;

use argos_osint_api::bbk::BbkService;
use argos_osint_api::bbk::NeuralPolicyPaths;
use argos_osint_core::storage::repo::Repository;

/// Owns the companion's BBK service for its lifetime.
pub(crate) struct BbkWorker {
    service: BbkService,
}

impl BbkWorker {
    pub(crate) fn new(repo: &Repository, state_root: &Path) -> Self {
        let model = state_root.join("models").join("bbk");
        let paths = NeuralPolicyPaths {
            python: model.join("venv").join("bin").join("python"),
            runner: model.join("runner.py"),
            checkpoint: model.join("imitated.pt"),
        };
        let service = if paths.python.is_file()
            && paths.runner.is_file()
            && model.join("features.py").is_file()
            && paths.checkpoint.is_file()
        {
            BbkService::with_neural_policy(repo.clone(), paths)
        } else {
            BbkService::new(repo.clone())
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
