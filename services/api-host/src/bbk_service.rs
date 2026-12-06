//! Embedded BBK worker ownership.
//!
//! The companion starts one BBK service on its existing shared repository (same
//! namespace and database, no second datastore and no listener), reports its health
//! to the native client through `apps_list`, and stops it before releasing the
//! datastore on shutdown. Distributed mode does not start BBK.

use std::sync::Arc;

use argos_osint_api::bbk::BbkService;
use argos_osint_api::bbk::ChoiceFuture;
use argos_osint_api::bbk::PlanChooser;
use argos_osint_api::bbk::ReasonFuture;
use argos_osint_core::storage::repo::Repository;
use fleetworks_contracts::bbk::FallbackReason;
use fleetworks_contracts::qa_worker::QaChoiceRequest;
use fleetworks_contracts::qa_worker::QaReasonRequest;

use crate::qa_worker::QaWorkerSupervisor;

/// BBK Auto pilot's view of the one admitted Inbox model owner: the isolated
/// constrained-choice and reason commands only, never Inbox turns or their evidence.
pub(crate) struct ModelChooser(pub(crate) Arc<QaWorkerSupervisor>);

/// The typed reason a worker failure carries, else a plain error.
fn fallback_reason(error: &anyhow::Error) -> FallbackReason {
    error
        .downcast_ref::<FallbackReason>()
        .copied()
        .unwrap_or(FallbackReason::Error)
}

impl PlanChooser for ModelChooser {
    fn choose(&self, request: QaChoiceRequest) -> ChoiceFuture<'_> {
        Box::pin(async move {
            self.0
                .choose(request)
                .await
                .map_err(|error| fallback_reason(&error))
        })
    }

    fn reason(&self, request: QaReasonRequest) -> ReasonFuture<'_> {
        Box::pin(async move {
            self.0
                .reason(request)
                .await
                .map_err(|error| fallback_reason(&error))
        })
    }
}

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

    /// Share the companion's admitted model for Auto pilot choices.
    pub(crate) fn attach_model(&self, model: Arc<QaWorkerSupervisor>) {
        self.service
            .set_chooser(Some(Arc::new(ModelChooser(model))));
    }

    /// Stop accepting BBK work; committed sessions stay authoritative.
    pub(crate) fn stop(&self) {
        self.service.stop();
    }
}
