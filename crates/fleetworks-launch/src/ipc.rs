mod activity;
pub use activity::{report_training_decision, Activity, ActivityHint, ActivityOperation};

use super::{
    data_dir, development, private_dir, registry, software, verified_entry, Action, Intent, Product,
};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use std::{env, thread};

fn endpoint(product: Product, workspace: &str) -> Result<PathBuf> {
    // Hash paths to stay within sockaddr_un on both supported platforms.
    let digest = Sha256::digest(data_dir(product, workspace)?.as_os_str().as_encoded_bytes());
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let dir = private_dir(PathBuf::from(format!("/tmp/fleetworks-{uid}")))?;
    Ok(dir.join(format!("{digest:x}")))
}
fn authenticate(stream: &UnixStream) -> Result<()> {
    use std::os::fd::AsRawFd;
    let timeout = Some(Duration::from_secs(1));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    // SAFETY: socket is live, writable credential buffers match the platform API.
    unsafe {
        #[cfg(target_os = "linux")]
        {
            let mut cred: libc::ucred = std::mem::zeroed();
            let mut len = std::mem::size_of_val(&cred) as libc::socklen_t;
            ensure!(
                libc::getsockopt(
                    stream.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    (&mut cred as *mut libc::ucred).cast(),
                    &mut len
                ) == 0
                    && cred.uid == libc::geteuid(),
                "Wrong IPC user"
            );
        }
        #[cfg(target_os = "macos")]
        {
            let (mut uid, mut gid) = (0, 0);
            ensure!(
                libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) == 0
                    && uid == libc::geteuid(),
                "Wrong IPC user"
            );
        }
    }
    Ok(())
}
fn deliver(mut stream: UnixStream, intent: &Intent) -> Result<()> {
    authenticate(&stream)?;
    serde_json::to_writer(&stream, intent)?;
    stream.shutdown(Shutdown::Write)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut ack = [0; 32];
    stream
        .read_exact(&mut ack)
        .context("Application unavailable. Retry or open Diagnostics")?;
    ensure!(
        ack == intent.request_id.as_bytes(),
        "Product did not acknowledge the launch request"
    );
    Ok(())
}
type Pending = (Intent, mpsc::Sender<bool>);
fn receive(
    mut stream: UnixStream,
    product: Product,
    workspace: &str,
    queue: &Mutex<VecDeque<Pending>>,
    seen: &mut VecDeque<String>,
) -> Result<()> {
    authenticate(&stream)?;
    let mut bytes = Vec::new();
    (&mut stream).take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4096, "Oversized intent");
    let intent: Intent = serde_json::from_slice(&bytes)?;
    intent.validate(product, workspace)?;
    let id = intent.request_id.clone();
    if !seen.contains(&id) {
        let mut pending = queue
            .lock()
            .map_err(|_| anyhow::anyhow!("Listener unavailable"))?;
        ensure!(pending.len() < 32, "Application is busy");
        // Binding the socket alone is insufficient. Wait for the application
        // event loop to accept this request before acknowledging readiness.
        let (send, ready) = mpsc::channel();
        pending.push_back((intent, send));
        drop(pending);
        ensure!(
            ready.recv_timeout(Duration::from_secs(4))?,
            "Request declined"
        );
        if seen.len() >= 128 {
            seen.pop_front();
        }
        seen.push_back(id.clone());
    }
    stream.write_all(id.as_bytes())?;
    Ok(())
}
/// Held for the lifetime of a product window.
pub struct Instance {
    workspace: String,
    queue: Arc<Mutex<VecDeque<Pending>>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    socket: PathBuf,
    activity: activity::Channel,
    _scope: File,
    _running: File,
}
impl Instance {
    pub fn workspace(&self) -> &str {
        &self.workspace
    }
    /// Publish a local BBK operation without blocking or affecting gameplay.
    pub fn report_activity(&self, operation: ActivityOperation) {
        self.activity.publish(operation);
    }
    /// Receive at most one display hint for this Venture workspace, without waiting.
    pub fn poll_activity(&self) -> Option<Activity> {
        self.activity.poll()
    }
    pub fn report_decision(&self, decision: fleetworks_bbk_contracts::telemetry::Decision) {
        self.activity.report(decision);
    }
    pub fn poll_hint(&self) -> Option<ActivityHint> {
        self.activity.poll_hint()
    }
    pub fn poll(&self) -> Option<Intent> {
        self.poll_if(|_| true)
    }
    pub fn poll_if(&self, accept: impl Fn(&Intent) -> bool) -> Option<Intent> {
        loop {
            let (intent, ready) = self.queue.lock().ok()?.pop_front()?;
            let allowed = accept(&intent);
            if ready.send(allowed).is_ok() && allowed {
                return Some(intent);
            }
        }
    }
    pub fn listen(product: Product, workspace: &str) -> Result<Self> {
        let dir = data_dir(product, workspace)?;
        let _settings = super::settings_lock(false)?;
        let running = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(software(product)?.join("running.lock"))?;
        running
            .try_lock_shared()
            .context("Installation in progress")?;
        let scope = File::create(dir.join("instance.lock"))?;
        scope.try_lock().context("Application already running")?;
        let socket = endpoint(product, workspace)?;
        if socket.try_exists()? {
            fs::remove_file(&socket)?;
        }
        let listener = UnixListener::bind(&socket)?;
        listener.set_nonblocking(true)?;
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (inbox, done, owner) = (queue.clone(), stop.clone(), workspace.to_owned());
        let worker = thread::Builder::new()
            .name("product-launch".into())
            .spawn(move || {
                let mut seen = VecDeque::new();
                while !done.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = receive(stream, product, &owner, &inbox, &mut seen);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::park_timeout(Duration::from_millis(60))
                        }
                        Err(_) => break,
                    }
                }
            })?;
        Ok(Self {
            workspace: workspace.into(),
            queue,
            stop,
            worker: Some(worker),
            activity: activity::Channel::open(product, workspace, &socket)
                .unwrap_or(activity::Channel::Disabled),
            socket,
            _scope: scope,
            _running: running,
        })
    }
    pub fn start(product: Product) -> Result<Option<Self>> {
        let args: Vec<_> = env::args_os().skip(1).collect();
        if args == ["--health-check"] {
            std::process::exit(0)
        }
        ensure!(args.is_empty(), "Unexpected launch arguments");
        let workspace = env::var("FLEETWORKS_WORKSPACE").unwrap_or_else(|_| "default".into());
        let socket = endpoint(product, &workspace)?;
        let open = Intent::new(product, &workspace, Action::Open, None)?;
        if let Ok(stream) = UnixStream::connect(&socket) {
            deliver(stream, &open)?;
            return Ok(None);
        }
        match Self::listen(product, &workspace) {
            Ok(instance) => Ok(Some(instance)),
            Err(error) => {
                for _ in 0..20 {
                    if let Ok(stream) = UnixStream::connect(&socket) {
                        deliver(stream, &open)?;
                        return Ok(None);
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(error)
            }
        }
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(mut queue) = self.queue.lock() {
            queue.clear();
        }
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
        let _ = fs::remove_file(&self.socket);
    }
}
fn product_command(
    path: &Path,
    mut lookup: impl FnMut(&str) -> Option<std::ffi::OsString>,
) -> std::process::Command {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(path);
    cmd.env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for name in [
        "HOME",
        "USER",
        "PATH",
        "LANG",
        "LC_ALL",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        // Standalone windows need the same explicit Vulkan driver selection
        // as Venture. The driver must resolve without LD_LIBRARY_PATH, e.g.
        // via an absolute library_path in the manifest.
        #[cfg(target_os = "linux")]
        "VK_DRIVER_FILES",
        #[cfg(target_os = "linux")]
        "VK_ICD_FILENAMES",
        #[cfg(target_os = "linux")]
        "VK_ADD_DRIVER_FILES",
        "XDG_RUNTIME_DIR",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "XAUTHORITY",
        "DBUS_SESSION_BUS_ADDRESS",
        "TMPDIR",
    ] {
        if let Some(value) = lookup(name) {
            cmd.env(name, value);
        }
    }
    cmd
}
fn spawn(path: &Path, workspace: &str) -> Result<()> {
    let mut cmd = product_command(path, |name| env::var_os(name));
    let mut child = cmd.env("FLEETWORKS_WORKSPACE", workspace).spawn()?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
pub fn launch(intent: Intent) -> Result<()> {
    let product = intent.product;
    intent.validate(product, &intent.workspace)?;
    let socket = endpoint(product, &intent.workspace)?;
    if let Ok(stream) = UnixStream::connect(&socket) {
        return deliver(stream, &intent);
    }
    ensure!(
        product != Product::Venture,
        "Open Venture for this workspace and retry"
    );
    let _settings = super::settings_lock(false)?;
    let lock = File::create(software(product)?.join("launch.lock"))?;
    lock.lock()?;
    if let Ok(stream) = UnixStream::connect(&socket) {
        return deliver(stream, &intent);
    }
    let guard = File::create(software(product)?.join("running.lock"))?;
    guard
        .try_lock_shared()
        .context("Installation in progress")?;
    let path = match registry(product)?.active {
        Some(release) => verified_entry(product, &release)?,
        None => development(product).context("Install this application first")?,
    };
    spawn(&path, &intent.workspace)?;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if let Ok(stream) = UnixStream::connect(&socket) {
            return deliver(stream, &intent);
        }
        thread::sleep(Duration::from_millis(40));
    }
    anyhow::bail!("Launch timed out. Retry or open Diagnostics")
}
pub fn bridge_socket(product: Product, workspace: &str) -> Result<PathBuf> {
    Ok(endpoint(product, workspace)?.with_extension("v1"))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn product_command_preserves_vulkan_manifests_without_loader_overrides() {
        let cmd = product_command(Path::new("product"), |name| {
            Some(format!("/drivers/{name}.json:/drivers/second.json").into())
        });
        let vars: std::collections::HashMap<_, _> = cmd.get_envs().collect();
        for name in ["VK_DRIVER_FILES", "VK_ICD_FILENAMES", "VK_ADD_DRIVER_FILES"] {
            let value = format!("/drivers/{name}.json:/drivers/second.json");
            assert_eq!(vars[OsStr::new(name)], Some(OsStr::new(&value)));
        }
        for name in ["LD_LIBRARY_PATH", "LD_PRELOAD", "VK_LAYER_PATH", "GH_TOKEN"] {
            assert!(!vars.contains_key(OsStr::new(name)));
        }
        let empty = product_command(Path::new("product"), |_| None);
        assert_eq!(empty.get_envs().count(), 0);
    }
}
