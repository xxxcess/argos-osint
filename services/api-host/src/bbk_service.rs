//! One BBK service lives on the Embedded companion's existing datastore and private IPC.

use argos_osint_api::bbk::BbkService;
use argos_osint_core::storage::repo::Repository;

/// Owns the companion's BBK service for its lifetime.
pub(crate) struct BbkWorker {
    service: BbkService,
}

impl BbkWorker {
    pub(crate) fn new(repo: &Repository) -> Self {
        Self {
            service: BbkService::new(repo.clone()),
        }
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
