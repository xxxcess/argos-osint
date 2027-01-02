//! Registered, user-private connection for the standalone Vigil window.
//! Only typed observation commands cross this boundary. Embedded remains
//! the single legacy writer and rechecks registration on every request.
mod activity;
mod decision;

use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{ensure, Result};
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::watch::sources::{
    SourceCatalog, SourceSelection, WATCH_SOURCE_CATALOG_FEATURE,
};
use fleetworks_contracts::watch::{Command, Observation, WindowFrame, WindowReply, WindowRequest};
use fleetworks_contracts::{Client, ClientError};
use fleetworks_launch::{bridge_socket, preferences, registry, verified_entry, Product};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, watch};
use tokio::time::timeout;

use super::{RequestTask, State, Tx};
use crate::cloud::Source;

/// Expose only the narrow bridge, and only to the currently installed Vigil.
/// The same-directory override is strictly for local debug development.
fn verify_window(pid: libc::pid_t) -> Result<()> {
    ensure!(pid > 0);
    #[cfg(target_os = "linux")]
    let running = fs::read_link(format!("/proc/{pid}/exe"))?;
    #[cfg(target_os = "macos")]
    let running = {
        use std::os::unix::ffi::OsStrExt;
        let mut bytes = [0u8; 4096];
        // SAFETY: the buffer is writable for the entire advertised length.
        let count =
            unsafe { libc::proc_pidpath(pid, bytes.as_mut_ptr().cast(), bytes.len() as u32) };
        ensure!(count > 0 && (count as usize) < bytes.len());
        PathBuf::from(std::ffi::OsStr::from_bytes(&bytes[..count as usize]))
    };
    let expected = match registry(Product::Vigil)?.active {
        Some(release) => verified_entry(Product::Vigil, &release)?,
        None if cfg!(debug_assertions) => {
            std::env::current_exe()?.with_file_name(Product::Vigil.executable())
        }
        None => anyhow::bail!("Vigil is unavailable"),
    };
    ensure!(running == expected.canonicalize()?);
    Ok(())
}

pub(super) struct Broker {
    context: RegisteredContext,
    epoch: u64,
    maintenance: bool,
    source_catalog: bool,
    activity: mpsc::Receiver<activity::Event>,
    monitoring: watch::Receiver<Option<Instant>>,
    shown: bool,
    task: RequestTask,
    socket: PathBuf,
    inode: u64,
}

impl Drop for Broker {
    fn drop(&mut self) {
        self.task.0.abort();
        if fs::symlink_metadata(&self.socket)
            .is_ok_and(|m| m.ino() == self.inode && m.file_type().is_socket())
        {
            let _ = fs::remove_file(&self.socket);
        }
    }
}

const MONITORING_TTL: Duration = Duration::from_secs(6);

impl Broker {
    pub(super) fn is_monitoring(&self, now: Instant) -> bool {
        self.shown && monitoring_fresh(*self.monitoring.borrow(), now)
    }
}

// Match the window's snapshot expiry. A full event queue or a dead window
// must never leave a latched "monitoring" indicator.
fn monitoring_fresh(last: Option<Instant>, now: Instant) -> bool {
    monitoring_remaining(last, now).is_some()
}

fn monitoring_remaining(last: Option<Instant>, now: Instant) -> Option<Duration> {
    let elapsed = now.saturating_duration_since(last?);
    MONITORING_TTL
        .checked_sub(elapsed)
        .filter(|remaining| !remaining.is_zero())
}

impl State {
    pub(crate) fn vigil_monitoring(&self) -> bool {
        let now = Instant::now();
        let bridge_active = self
            .watch
            .bridge
            .as_ref()
            .is_some_and(|broker| broker.is_monitoring(now));
        let status_active = self.watch_supported()
            && self.watch_scope_matches()
            && self.watch.status_shown
            && monitoring_fresh(self.watch.status_monitoring_at, now);
        bridge_active || status_active
    }

    pub(crate) fn poll_vigil(&mut self, tx: &mut Tx) -> bool {
        let now = Instant::now();
        if !self.watch_supported() || self.fixture {
            let status_changed = std::mem::take(&mut self.watch.status_shown);
            self.watch.status_monitoring_at = None;
            let bridge_changed = self.watch.bridge.take().is_some_and(|broker| broker.shown);
            return bridge_changed || status_changed;
        }
        let status_remaining = self
            .watch_scope_matches()
            .then(|| monitoring_remaining(self.watch.status_monitoring_at, now))
            .flatten();
        let status_active = status_remaining.is_some();
        if !status_active {
            self.watch.status_monitoring_at = None;
        }
        let mut changed = status_active != self.watch.status_shown;
        self.watch.status_shown = status_active;
        let maintenance = self.watch_can_write();
        let source_catalog = self.connection.capabilities.as_ref().is_some_and(|caps| {
            caps.features
                .iter()
                .any(|feature| feature == WATCH_SOURCE_CATALOG_FEATURE)
        });
        // Discard queued events with the broker on any change of authority.
        if let Some(broker) = self.watch.bridge.as_mut().filter(|broker| {
            Some(&broker.context) == self.registration.context.as_ref()
                && broker.epoch == self.connection.epoch
                && broker.maintenance == maintenance
                && broker.source_catalog == source_catalog
                && !broker.task.0.is_finished()
        }) {
            let bridge_remaining = monitoring_remaining(*broker.monitoring.borrow(), now);
            let active = bridge_remaining.is_some();
            if let Some(wait) = match (status_remaining, bridge_remaining) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            } {
                tx.wake_after(wait);
            }
            changed |= active != broker.shown;
            broker.shown = active;
            for _ in 0..activity::CAPACITY {
                let Ok(event) = broker.activity.try_recv() else {
                    break;
                };
                self.cloud.record(
                    Source::Vigil,
                    event.signal,
                    event.label,
                    event.units,
                    self.clock,
                );
                for decision in event.details {
                    self.cloud.record_decision(decision, self.clock);
                }
                changed = true;
            }
            return changed;
        }
        if let Some(wait) = status_remaining {
            tx.wake_after(wait);
        }
        changed |= self.watch.bridge.take().is_some_and(|broker| broker.shown);
        self.watch.bridge = self.bind_vigil(maintenance, source_catalog).ok();
        changed
    }

    fn bind_vigil(&self, maintenance: bool, source_catalog: bool) -> Result<Broker> {
        let context = self
            .registration
            .context
            .clone()
            .ok_or_else(|| anyhow::anyhow!("Registration unavailable"))?;
        let services = self
            .services
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Services unavailable"))?;
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Connection unavailable"))?
            .with_registered_context(&context)?;
        ensure!(client.is_local_ipc());
        let workspace = self.suite_workspace();
        let socket = bridge_socket(Product::Vigil, &workspace)?;
        let dir = socket.parent().expect("private socket path");
        let meta = fs::symlink_metadata(dir)?;
        // SAFETY: geteuid takes no input and does not mutate process state.
        let uid = unsafe { libc::geteuid() };
        ensure!(meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0);
        if let Ok(old) = fs::symlink_metadata(&socket) {
            ensure!(old.file_type().is_socket() && old.uid() == uid);
            let probe = std::os::unix::net::UnixStream::connect(&socket);
            ensure!(matches!(probe, Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused));
            fs::remove_file(&socket)?;
        }
        let _entered = services.runtime.enter();
        let listener = UnixListener::bind(&socket)?;
        fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
        let inode = fs::symlink_metadata(&socket)?.ino();
        let (events, activity) = mpsc::channel(activity::CAPACITY);
        let (status, monitoring) = watch::channel(None);
        let task = services.runtime.spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let Some(pid) = stream
                    .peer_cred()
                    .ok()
                    .filter(|peer| peer.uid() == uid)
                    .and_then(|peer| peer.pid())
                else {
                    continue;
                };
                if !matches!(
                    tokio::task::spawn_blocking(move || verify_window(pid)).await,
                    Ok(Ok(()))
                ) {
                    continue;
                }
                let Ok(lease) = getrandom::u64() else { break };
                let mut owned = false;
                let mut session = Session {
                    client: &client,
                    trace: activity::Trace::new(&events),
                    status: &status,
                    maintenance,
                    source_catalog,
                    workspace: &workspace,
                    lease,
                    scope: None,
                    catalog: None,
                };
                while let Ok(Ok(())) = timeout(
                    Duration::from_secs(12),
                    session.exchange(&mut stream, &mut owned),
                )
                .await
                {}
                status.send_replace(None);
                if owned {
                    let stopped = timeout(
                        Duration::from_secs(3),
                        client.watch(&Command::WindowStop { lease }),
                    )
                    .await;
                    session
                        .trace
                        .finish(matches!(stopped, Ok(Ok(snapshot)) if !snapshot.enabled));
                }
            }
        });
        Ok(Broker {
            activity,
            monitoring,
            shown: false,
            context,
            epoch: self.connection.epoch,
            maintenance,
            source_catalog,
            task: RequestTask(task.abort_handle()),
            socket,
            inode,
        })
    }
}

struct Session<'a> {
    client: &'a Client,
    trace: activity::Trace<'a>,
    status: &'a watch::Sender<Option<Instant>>,
    maintenance: bool,
    source_catalog: bool,
    workspace: &'a str,
    lease: u64,
    scope: Option<(bool, bool)>,
    catalog: Option<SourceCatalog>,
}

impl Session<'_> {
    async fn exchange(&mut self, stream: &mut UnixStream, owned: &mut bool) -> Result<()> {
        let len = stream.read_u32().await? as usize;
        ensure!((1..=4096).contains(&len));
        let mut bytes = vec![0; len];
        stream.read_exact(&mut bytes).await?;
        let WindowFrame { request, selected } = serde_json::from_slice(&bytes)?;
        let lease = self.lease;
        let command = match request {
            WindowRequest::Status if *owned => {
                let prefs = preferences(Product::Vigil, self.workspace)?;
                let (files, network) = self
                    .scope
                    .ok_or_else(|| anyhow::anyhow!("No active scope"))?;
                if !allowed(&prefs, "retain_history")
                    || (files && !allowed(&prefs, "files"))
                    || (network && !allowed(&prefs, "network"))
                {
                    Command::WindowStop { lease }
                } else {
                    Command::WindowPulse { lease }
                }
            }
            WindowRequest::Status => Command::Status,
            WindowRequest::Check { id, action } => Command::Run { id, action },
            WindowRequest::RecheckCorrelation { id } => {
                ensure!(self.source_catalog && selected == Some(id));
                Command::RecheckCorrelation { id }
            }
            _ if !self.maintenance => anyhow::bail!("Maintenance unavailable"),
            WindowRequest::ConfirmStart { files, network } => {
                let prefs = preferences(Product::Vigil, self.workspace)?;
                ensure!(!*owned && (files || network) && allowed(&prefs, "retain_history"));
                ensure!(!files || allowed(&prefs, "files"));
                ensure!(!network || allowed(&prefs, "network"));
                self.scope = Some((files, network));
                *owned = true;
                Command::WindowStart {
                    lease,
                    files,
                    network,
                }
            }
            WindowRequest::ConfirmStartSources { sources } => {
                ensure!(
                    self.source_catalog
                        && self
                            .catalog
                            .as_ref()
                            .is_some_and(|catalog| sources.is_valid_for(catalog))
                );
                let prefs = preferences(Product::Vigil, self.workspace)?;
                let (files, network) = source_groups(sources);
                ensure!(allowed(&prefs, "retain_history"));
                ensure!(!files || allowed(&prefs, "files"));
                ensure!(!network || allowed(&prefs, "network"));
                self.scope = Some((files, network));
                *owned = true;
                Command::WindowStartSources { lease, sources }
            }
            WindowRequest::Stop => {
                ensure!(*owned);
                Command::WindowStop { lease }
            }
            WindowRequest::Review { id, reviewed } => Command::Review { id, reviewed },
            WindowRequest::ConfirmRefresh => {
                ensure!(preferences(Product::Vigil, self.workspace)?["providers"] == true);
                Command::WindowRefresh
            }
            WindowRequest::ConfirmLookup { id, sha256 } => {
                ensure!(preferences(Product::Vigil, self.workspace)?["providers"] == true);
                Command::WindowLookup { id, sha256 }
            }
        };
        let snapshot = self
            .client
            .watch(&command)
            .await
            .inspect_err(|_| self.trace.failed())?;
        self.catalog.clone_from(&snapshot.source_catalog);
        *owned &= snapshot.enabled && !matches!(command, Command::WindowStop { .. });
        self.status.send_replace((*owned).then(Instant::now));
        self.trace.observe(&command, &snapshot, *owned);
        let exact = match selected {
            Some(id) if !snapshot.observations.iter().any(|row| row.id == id) => {
                retained_record(self.client.watch_observation(id).await)?
            }
            _ => None,
        };
        let reply = WindowReply {
            snapshot,
            maintenance: self.maintenance,
            owned: *owned,
            exact,
        };
        let bytes = serde_json::to_vec(&reply)?;
        ensure!(bytes.len() <= 5 * 1024 * 1024);
        stream.write_u32(bytes.len() as u32).await?;
        stream.write_all(&bytes).await?;
        Ok(())
    }
}

fn source_groups(sources: SourceSelection) -> (bool, bool) {
    (
        sources.file_metadata || sources.file_hashes || sources.file_hosts,
        sources.interfaces || sources.tcp_sockets || sources.registered_requests,
    )
}

pub(super) fn allowed(prefs: &serde_json::Value, key: &str) -> bool {
    prefs.get(key).is_none_or(|setting| setting == true)
}

/// Only an expired record is a coverage gap. A transport or permission
/// failure after fetching the snapshot invalidates that whole reply.
pub(super) fn retained_record(
    record: Result<Observation, ClientError>,
) -> Result<Option<Observation>, ClientError> {
    match record {
        Ok(record) => Ok(Some(record)),
        Err(ClientError::Status(404)) => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monitoring_expires_even_without_a_stop_message() {
        let now = std::time::Instant::now();
        let at = |s| now + std::time::Duration::from_secs(s);
        assert!(!super::monitoring_fresh(None, now));
        assert!(super::monitoring_fresh(Some(now), at(5)));
        assert!(!super::monitoring_fresh(Some(now), at(6)));
        assert!(super::monitoring_fresh(Some(at(5)), at(6)));
        assert_eq!(super::monitoring_remaining(None, now), None);
        assert_eq!(
            super::monitoring_remaining(Some(now), now),
            Some(MONITORING_TTL)
        );
        assert_eq!(
            super::monitoring_remaining(Some(now), at(5)),
            Some(Duration::from_secs(1))
        );
        assert_eq!(super::monitoring_remaining(Some(now), at(6)), None);
        assert_eq!(super::monitoring_remaining(Some(now), at(9)), None);
        assert_eq!(
            super::monitoring_remaining(Some(at(5)), at(6)),
            Some(Duration::from_secs(5))
        );
    }

    #[test]
    fn permission_loss_is_not_a_missing_observation() {
        assert!(matches!(
            retained_record(Err(ClientError::Status(404))),
            Ok(None)
        ));
        assert!(retained_record(Err(ClientError::Status(403))).is_err());
        assert!(retained_record(Err(ClientError::Timeout)).is_err());
    }
}
