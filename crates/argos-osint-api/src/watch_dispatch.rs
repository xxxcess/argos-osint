//! Private IPC controller for a single Embedded installation. Monitoring is
//! opt-in and tied to the registration that started the companion session.
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use argos_osint_core::storage::repo::Repository;
use argos_osint_core::watch::CaptureFence;
use argos_osint_core::watch::Sampler;
use argos_osint_core::watch::Session;
use axum::http::StatusCode;
use fleetworks_contracts::context::CredentialPurpose;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::ipc::IpcPayload;
use fleetworks_contracts::watch::sources::SourceSelection;
use fleetworks_contracts::watch::Command;
use tokio::sync::oneshot;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time;
use tokio::time::Instant;

/// Checked before reading and again before persistence, including after blocking
/// IO. No watchdog survives process restart. An expired lease cannot be revived.
struct WindowLease {
    id: u64,
    expires: std::sync::Mutex<Instant>,
}

impl WindowLease {
    const TTL: Duration = Duration::from_secs(5);

    fn new(id: u64) -> Self {
        Self {
            id,
            expires: std::sync::Mutex::new(Instant::now() + Self::TTL),
        }
    }

    fn alive(&self) -> bool {
        self.expires
            .lock()
            .is_ok_and(|expiry| Instant::now() < *expiry)
    }

    fn pulse(&self, id: u64) -> bool {
        let Ok(mut expiry) = self.expires.lock() else {
            return false;
        };
        let now = Instant::now();
        if self.id != id || now >= *expiry {
            return false;
        }
        *expiry = now + Self::TTL;
        true
    }
}

use super::DispatchError;
use super::LocalGateway;
use crate::request_context::ContextFailure;
use crate::request_context::ContextRequirement;
use crate::request_context::ResolvedRequest;
use crate::AuthenticatedPrincipal;

struct Worker {
    lease: Option<Arc<WindowLease>>,
    sources: Option<SourceSelection>,
    session_after_id: u64,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

enum CaptureScope {
    Legacy,
    Window {
        files: bool,
        network: bool,
    },
    Sources {
        sources: SourceSelection,
        epoch: u64,
    },
}

pub(super) struct Controller {
    registration: RegisteredContext,
    session: Arc<Mutex<Session>>,
    worker: Option<Worker>,
}

impl Controller {
    async fn stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.stop.send(());
            let _ = worker.task.await;
        }
        self.session.lock().await.end_sampling();
    }

    fn window_lease(&self) -> Option<&WindowLease> {
        self.worker.as_ref()?.lease.as_deref()
    }

    fn active(&self) -> bool {
        self.worker.as_ref().is_some_and(|worker| {
            !worker.task.is_finished() && worker.lease.as_ref().is_none_or(|lease| lease.alive())
        })
    }

    async fn start(
        &mut self,
        repo: Repository,
        root: PathBuf,
        context: ResolvedRequest,
        window: Option<u64>,
        scope: CaptureScope,
    ) {
        if self.active() {
            return;
        }
        self.stop().await;
        let owner = self.registration.workstation_id.clone();
        let (mut sampler, profile) = match scope {
            CaptureScope::Legacy => (Sampler::new(&repo, &owner), None),
            CaptureScope::Window { files, network } => {
                (Sampler::scoped(&repo, &owner, files, network), None)
            }
            CaptureScope::Sources { sources, epoch } => {
                let Some(sampler) = Sampler::with_sources(&repo, &owner, sources) else {
                    return;
                };
                let profile = (sources, epoch, sampler.catalog());
                (sampler, Some(profile))
            }
        };
        let sources = profile.as_ref().map(|(sources, _, _)| *sources);
        let scoped = sources.is_some();
        let lease = window.map(|id| Arc::new(WindowLease::new(id)));
        let guard = lease.clone();
        let session = self.session.clone();
        let session_after_id = {
            let mut state = session.lock().await;
            let boundary = state.begin_sampling();
            if let Some((_, epoch, catalog)) = profile {
                state.begin_source_profile(epoch, catalog);
            }
            boundary
        };
        let (stop, mut stopped) = oneshot::channel();
        let task = tokio::spawn(async move {
            let expired = || guard.as_ref().is_some_and(|lease| !lease.alive());
            let mut timer = time::interval(Duration::from_secs(5));
            timer.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    _ = &mut stopped => break,
                    _ = timer.tick() => {}
                }
                if context.revalidate(&repo).await.is_err() || expired() {
                    break;
                }
                let dir = root.clone();
                let batch = tokio::task::spawn_blocking(move || {
                    let rows = sampler.sample(&dir);
                    let cutoff = chrono::Utc::now().timestamp_millis().max(0) as u64;
                    let coverage = scoped.then(|| (sampler.catalog(), cutoff));
                    (sampler, rows, coverage)
                })
                .await;
                let Ok((next, rows, coverage)) = batch else {
                    break;
                };
                sampler = next;
                if rows.is_empty() && !scoped {
                    continue;
                }
                let mut state = session.lock().await;
                if !matches!(stopped.try_recv(), Err(oneshot::error::TryRecvError::Empty))
                    || context.revalidate(&repo).await.is_err()
                    || expired()
                {
                    break;
                }
                let committed = match coverage {
                    Some((catalog, cutoff)) => {
                        let Ok(registration) = context.registered() else {
                            break;
                        };
                        let lease_active = || !expired();
                        let fence = CaptureFence {
                            authority: context.authority(),
                            registration,
                            lease_active: &lease_active,
                        };
                        state.record_sample(rows, catalog, cutoff, fence).await
                    }
                    None => state.record(rows).await,
                };
                if committed.is_err() {
                    tracing::warn!("Watch stopped after a storage error");
                    break;
                }
            }
            session.lock().await.end_sampling();
        });
        self.worker = Some(Worker {
            lease,
            sources,
            session_after_id,
            stop,
            task,
        });
    }
}

impl LocalGateway {
    /// Drain any in-progress sample before the Embedded store closes.
    pub async fn shutdown_watch(&self) {
        let mut guard = self.watch.lock().await;
        if let Some(mut current) = guard.take() {
            current.stop().await;
        }
    }

    pub(super) async fn dispatch_watch(
        &self,
        principal: &AuthenticatedPrincipal,
        registration: Option<&RegisteredContext>,
        command: Command,
    ) -> Result<IpcPayload, DispatchError> {
        let root = self.state.workspace_root.as_ref().ok_or_else(|| {
            DispatchError::new(
                StatusCode::NOT_FOUND,
                "Vigil requires an Embedded workstation",
            )
        })?;
        if principal.purpose() != CredentialPurpose::Native
            || !principal.permits(Permission::ReadWorkstationActivity)
        {
            return Err(ContextFailure::forbidden().into());
        }
        let permission = match &command {
            Command::Status | Command::Run { .. } | Command::RecheckCorrelation { .. } => {
                Permission::ReadWorkstationActivity
            }
            _ => Permission::MaintainBackend,
        };
        let mut guard = self.watch.lock().await;
        let context = self
            .resolve(
                principal,
                registration,
                permission,
                ContextRequirement::Registered,
            )
            .await?;
        let registered = context.registered()?.clone();
        if let Some(previous) = guard.as_mut() {
            if !previous.registration.same_request_context(&registered) {
                if previous.active() {
                    return Err(DispatchError::new(
                        StatusCode::CONFLICT,
                        "Another workstation is using Vigil to monitor this folder",
                    ));
                }
                *guard = None;
            }
        }
        if guard.is_none() {
            let session = Session::load(&self.state.repo, &registered.workstation_id)
                .await
                .map_err(|_| DispatchError::unavailable("Vigil collection is unavailable"))?;
            *guard = Some(Controller {
                registration: registered,
                session: Arc::new(Mutex::new(session)),
                worker: None,
            });
        }
        let current = guard.as_mut().expect("loaded Watch controller");
        match &command {
            Command::Start => {
                current
                    .start(
                        self.state.repo.clone(),
                        root.clone(),
                        context.clone(),
                        None,
                        CaptureScope::Legacy,
                    )
                    .await;
            }
            Command::WindowStart {
                lease,
                files,
                network,
            } => {
                if current.active() || *lease == 0 || !(*files || *network) {
                    return Err(DispatchError::bad_request(
                        "Review the current Vigil scope before starting",
                    ));
                }
                current
                    .start(
                        self.state.repo.clone(),
                        root.clone(),
                        context.clone(),
                        Some(*lease),
                        CaptureScope::Window {
                            files: *files,
                            network: *network,
                        },
                    )
                    .await;
            }
            Command::WindowStartSources { lease, sources } => {
                let active = current.worker.as_ref().filter(|_| current.active());
                if *lease == 0
                    || !sources.is_valid_for(&Sampler::available_sources())
                    || active.is_some()
                        && !current
                            .window_lease()
                            .is_some_and(|owner| owner.id == *lease)
                {
                    return Err(DispatchError::bad_request(
                        "Review the supported Vigil sources before starting",
                    ));
                }
                if !active.is_some_and(|worker| worker.sources == Some(*sources)) {
                    let epoch = getrandom::u64().map_err(|_| {
                        DispatchError::unavailable("Vigil source profile is unavailable")
                    })?;
                    current.stop().await;
                    context.revalidate(&self.state.repo).await?;
                    current
                        .start(
                            self.state.repo.clone(),
                            root.clone(),
                            context.clone(),
                            Some(*lease),
                            CaptureScope::Sources {
                                sources: *sources,
                                epoch,
                            },
                        )
                        .await;
                }
            }
            Command::WindowPulse { lease }
                if !current.active()
                    || !current
                        .window_lease()
                        .is_some_and(|owner| owner.pulse(*lease)) =>
            {
                return Err(DispatchError::bad_request(
                    "Vigil session ended. Confirm scope again.",
                ));
            }
            Command::WindowStop { lease }
                if current
                    .window_lease()
                    .is_some_and(|owner| owner.id == *lease) =>
            {
                current.stop().await;
            }
            Command::Stop => current.stop().await,
            _ => {}
        }
        let mut session = current.session.lock().await;
        context.revalidate(&self.state.repo).await?;
        let correlation_recheck = if let Command::RecheckCorrelation { id } = &command {
            Some(session.recheck_correlation(*id).await.map_err(|_| {
                DispatchError::bad_request(
                    "Correlation recheck is unavailable for this observation",
                )
            })?)
        } else {
            None
        };
        let result = session.command(command).await.map_err(|_| {
            DispatchError::bad_request(
                "Vigil action unavailable. Refresh and review the selected record and permissions.",
            )
        })?;
        let active = current.active();
        let status = if active {
            "Monitoring · 5 s samples"
        } else if current.worker.is_some() {
            "Monitoring interrupted · check registration and storage before restarting"
        } else {
            "Monitoring off"
        };
        let mut snapshot = session
            .snapshot(active, status, result)
            .await
            .map_err(|_| DispatchError::unavailable("Vigil history is unavailable"))?;
        snapshot.session_after_id = current
            .worker
            .as_ref()
            .filter(|_| active)
            .map(|worker| worker.session_after_id);
        snapshot.correlation_recheck = correlation_recheck;
        context.revalidate(&self.state.repo).await?;
        super::json_payload(snapshot)
    }
}

/// Resolve one retained observation from the authenticated Embedded registration.
pub(crate) async fn exact_observation(
    state: &crate::ApiState,
    context: &ResolvedRequest,
    id: u64,
) -> Result<fleetworks_contracts::watch::Observation, crate::ApiError> {
    if state.workspace_root.is_none() || id == 0 || i64::try_from(id).is_err() {
        return Err(crate::missing());
    }
    if context.purpose() != CredentialPurpose::Native
        || !context.permits(Permission::ReadWorkstationActivity)
    {
        return Err(ContextFailure::forbidden().into());
    }
    let registration = context.registered()?;
    context.revalidate(&state.repo).await?;
    let observation = argos_osint_core::storage::watch::observation(
        &state.repo,
        &registration.workstation_id,
        id,
    )
    .await
    .map_err(|_| {
        crate::ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "Vigil history is unavailable",
        )
    })?;
    context.revalidate(&state.repo).await?;
    observation.ok_or_else(crate::missing)
}

#[cfg(test)]
mod window_tests {
    use super::*;

    #[test]
    fn window_cannot_resume_an_expired_or_foreign_sampler() {
        let lease = WindowLease::new(41);
        assert!(!lease.pulse(42));
        assert!(lease.pulse(41));
        *lease.expires.lock().unwrap() = Instant::now();
        assert!(!lease.alive());
        assert!(!lease.pulse(41));
    }
}
