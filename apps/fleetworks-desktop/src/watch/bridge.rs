//! Registered, user-private connection for the standalone Vigil window.
//! Only typed observation commands cross this boundary. Embedded remains
//! the single legacy writer and rechecks registration on every request.
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{ensure, Result};
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::watch::{Command, Observation, WindowFrame, WindowReply, WindowRequest};
use fleetworks_contracts::{Client, ClientError};
use fleetworks_launch::{bridge_socket, preferences, registry, verified_entry, Product};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::time::timeout;

use super::{RequestTask, State, Tx, WorkspaceRoute};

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

impl State {
    pub(crate) fn poll_vigil(&mut self, _tx: &mut Tx) {
        if !self.watch_supported() || self.fixture {
            self.watch.bridge = None;
            return;
        }
        let maintenance = self.watch_can_write();
        if self.watch.bridge.as_ref().is_some_and(|broker| {
            Some(&broker.context) == self.registration.context.as_ref()
                && broker.epoch == self.connection.epoch
                && broker.maintenance == maintenance
                && !broker.task.0.is_finished()
        }) {
            return;
        }
        self.watch.bridge = None;
        self.watch.bridge = self.bind_vigil(maintenance).ok();
    }

    fn bind_vigil(&self, maintenance: bool) -> Result<Broker> {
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
                    maintenance,
                    workspace: &workspace,
                    lease,
                    scope: None,
                };
                while let Ok(Ok(())) = timeout(
                    Duration::from_secs(12),
                    session.exchange(&mut stream, &mut owned),
                )
                .await
                {}
                if owned {
                    let _ = timeout(
                        Duration::from_secs(3),
                        client.watch(&Command::WindowStop { lease }),
                    )
                    .await;
                }
            }
        });
        Ok(Broker {
            context,
            epoch: self.connection.epoch,
            maintenance,
            task: RequestTask(task.abort_handle()),
            socket,
            inode,
        })
    }

    pub(crate) fn open_vigil_handoff(&mut self, id: u64, _tx: &mut Tx) {
        if id == 0
            || !self.watch_supported()
            || !self.supports_vigil_assistant()
            || !self.can_start_inbox_explanation()
        {
            return;
        }
        let (Some(context), Some(services), Some(client)) = (
            self.registration.context.clone(),
            self.services.as_ref(),
            self.client.as_ref(),
        ) else {
            return;
        };
        let (Some(ui), Ok(client)) = (
            services.ui.get().cloned(),
            client.with_registered_context(&context),
        ) else {
            return;
        };
        let epoch = self.connection.epoch;
        let revision = self.watch.revision;
        let task = services.runtime.spawn(async move {
            // Never refresh the age or the scope of a previously cached snapshot
            // based solely on a successful read of one observation.
            let Ok(snapshot) = client.watch(&Command::Status).await else {
                return;
            };
            let exact = if snapshot.observations.iter().any(|row| row.id == id) {
                None
            } else {
                let Ok(row) = client.watch_observation(id).await else {
                    return;
                };
                Some(row)
            };
            let received = std::time::Instant::now();
            ui.update(move |state, tx| {
                if state.connection.epoch != epoch
                    || received.elapsed() >= Duration::from_secs_f64(super::STALE_SECONDS)
                    || state.watch.revision != revision
                    || state.registration.context.as_ref() != Some(&context)
                    || !state.watch_supported()
                    || !state.supports_vigil_assistant()
                    || !state.can_start_inbox_explanation()
                    || state.has_active_confirmation()
                {
                    return;
                }
                state.preserve_suspended_inbox(|state| {
                    state.open_workspace_route(WorkspaceRoute::Assistant, tx);
                    state.watch.reset_exact();
                    state.watch.scope = Some(context.clone());
                    state.watch.snapshot = Some(snapshot);
                    state.watch.exact_observation = exact;
                    state.watch.received_at = Some(state.clock);
                    state.watch.error = None;
                    if state.ask_vigil_assistant(id, tx) {
                        state.focus_assistant_handoff(tx);
                    }
                });
            });
        });
        self.watch.handoff = Some(RequestTask(task.abort_handle()));
    }
}

struct Session<'a> {
    client: &'a Client,
    maintenance: bool,
    workspace: &'a str,
    lease: u64,
    scope: Option<(bool, bool)>,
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
        let snapshot = self.client.watch(&command).await?;
        *owned &= snapshot.enabled && !matches!(command, Command::WindowStop { .. });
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

pub(super) fn allowed(prefs: &serde_json::Value, key: &str) -> bool {
    prefs.get(key).is_none_or(|setting| setting == true)
}

/// Only an expired record is a coverage gap. A transport or permission
/// failure after fetching the snapshot invalidates that whole reply.
fn retained_record(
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
    fn permission_loss_is_not_a_missing_observation() {
        assert!(matches!(
            retained_record(Err(ClientError::Status(404))),
            Ok(None)
        ));
        assert!(retained_record(Err(ClientError::Status(403))).is_err());
        assert!(retained_record(Err(ClientError::Timeout)).is_err());
    }
}
