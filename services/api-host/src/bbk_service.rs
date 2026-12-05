//! Embedded BBK worker ownership.
//!
//! The companion starts one BBK service on its existing shared repository (same
//! namespace and database, no second datastore and no listener), reports its health
//! to the native client through `apps_list`, and stops it before releasing the
//! datastore on shutdown. Distributed mode does not start BBK.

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

    /// The handle the local gateway dispatches to.
    pub(crate) fn service(&self) -> BbkService {
        self.service.clone()
    }

    /// Verify BBK storage; the app is listed only once this reports ready.
    pub(crate) async fn start(&self) {
        if self.service.start().await {
            tracing::info!(role = "local-ipc", app = "bbk", "BBK app ready");
        } else {
            tracing::warn!(
                role = "local-ipc",
                app = "bbk",
                "BBK storage is unavailable; the app stays unlisted"
            );
        }
    }

    /// Stop accepting BBK work; committed sessions stay authoritative.
    pub(crate) fn stop(&self) {
        self.service.stop();
    }
}
