//! Venture-only package operations. Remote executables must be TUF targets.
//! Run on a blocking worker. Launching installed software never needs a catalog.
mod bundled;
mod catalog;
pub use bundled::bundled;
mod install;
mod nightly;
pub mod packs;
mod preview;
use anyhow::{ensure, Context, Result};
use fleetworks_launch::{self as launch, Product, Registry, Release};
use futures_util::StreamExt;
pub use preview::PreviewInstaller;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Refresh,
    Install,
    Update,
    Repair,
    Uninstall,
    Pause,
    Cancel,
    Resume,
    Rollback,
}
#[derive(Default, Clone, Debug)]
pub struct Status {
    pub installed: Option<String>,
    pub available: Option<String>,
    /// The offline bootstrap version, independent of the channel's current target.
    pub bundled_version: Option<String>,
    /// A verified downloaded candidate. Download alone never authorizes activation.
    pub staged: Option<String>,
    /// A newer public installer that the user can download and install manually.
    pub preview_installer: Option<PreviewInstaller>,
    pub catalog: CatalogStatus,
    pub download_bytes: u64,
    pub peak_bytes: u64,
    pub notes: String,
    pub message: String,
    pub fraction: f32,
    pub refreshed_at: u64,
}

/// Result of checking the signed remote catalog for this product and platform.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum CatalogStatus {
    #[default]
    Unchecked,
    Verified,
    Unavailable,
}

impl Status {
    /// True when a fresh, verified remote catalog offers a newer compatible version.
    pub fn update_available(&self) -> bool {
        self.catalog == CatalogStatus::Verified
            && self
                .installed
                .as_deref()
                .and_then(|version| semver::Version::parse(version).ok())
                .zip(
                    self.available
                        .as_deref()
                        .and_then(|version| semver::Version::parse(version).ok()),
                )
                .is_some_and(|(installed, available)| available > installed)
    }
}
fn control(base: &Path) -> Result<()> {
    match fs::read_to_string(base.join("control")) {
        Ok(flag) if flag == "pause" => anyhow::bail!("Download paused"),
        Ok(flag) if flag == "cancel" => anyhow::bail!("Download cancelled"),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}
const DEFAULT_PARTIAL: &str = "partial";
const NIGHTLY_PARTIAL: &str = "nightly-partial";

fn remove_partial(base: &Path, name: &str) -> Result<()> {
    let path = base.join(name);
    if path.try_exists()? {
        fs::remove_dir_all(path)?;
    }
    Ok(())
}
async fn download(
    base: &Path,
    partial: &str,
    signature: &str,
    hash: &str,
    bytes: u64,
    url: String,
    mut report: impl FnMut(f32),
) -> Result<PathBuf> {
    ensure!(
        signature.ends_with(".zip")
            && !signature.contains(['/', '\\'])
            && hash.len() == 64
            && hash.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Invalid ZIP target"
    );
    let dir = launch::private_dir(base.join(partial))?;
    let path = dir.join(hash);
    use rustix::fs::{Mode, OFlags};
    let handle = rustix::fs::open(
        &path,
        OFlags::CREATE
            | OFlags::WRONLY
            | OFlags::APPEND
            | OFlags::NOFOLLOW
            | OFlags::NONBLOCK
            | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?;
    let mut out = File::from(handle);
    let metadata = out.metadata()?;
    ensure!(metadata.is_file(), "Invalid partial archive");
    let offset = metadata.len();
    ensure!(offset <= bytes, "Invalid partial archive");
    if offset == bytes {
        return Ok(path);
    }
    #[cfg(test)]
    if let Some(source) = std::env::var_os("FLEETWORKS_SIGNED_FIXTURE") {
        let mut archive = File::open(PathBuf::from(source).join(signature))?;
        use std::io::Seek;
        archive.seek(std::io::SeekFrom::Start(offset))?;
        std::io::copy(&mut archive, &mut out)?;
        return Ok(path);
    }
    let client = reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
        .build()?;
    let mut request = client.get(url);
    if offset > 0 {
        request = request.header("Range", format!("bytes={offset}-"));
    }
    let response = request.send().await?.error_for_status()?;
    let mut total = offset;
    if response.status() == reqwest::StatusCode::PARTIAL_CONTENT {
        let range = response
            .headers()
            .get("Content-Range")
            .context("Missing range")?
            .to_str()?;
        ensure!(
            range == format!("bytes {offset}-{}/{}", bytes - 1, bytes),
            "Wrong range"
        );
    } else {
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            "Unexpected response"
        );
        out.set_len(0)?;
        total = 0;
    }
    let mut stream = response.bytes_stream();
    let mut tick = std::time::Instant::now();
    while let Some(chunk) = stream.next().await {
        control(base)?;
        let chunk = chunk?;
        total += chunk.len() as u64;
        ensure!(total <= bytes, "Download too large");
        out.write_all(&chunk)?;
        if tick.elapsed() >= Duration::from_millis(100) {
            report(total as f32 / bytes as f32);
            tick = std::time::Instant::now();
        }
    }
    out.sync_all()?;
    ensure!(total == bytes, "Download interrupted");
    Ok(path)
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

pub fn operate(product: Product, op: Operation, progress: impl Fn(Status)) -> Result<Status> {
    let _settings = launch::settings_lock(false)?;
    let channel = channel()?;
    let nightly = channel == "nightly";
    ensure!(
        product != Product::Venture
            || (nightly
                && matches!(
                    op,
                    Operation::Refresh
                        | Operation::Update
                        | Operation::Pause
                        | Operation::Resume
                        | Operation::Cancel
                )),
        "Venture is managed by the platform installer"
    );
    let base = if product == Product::Venture {
        nightly::core_cache()?
    } else {
        launch::software(product)?
    };
    let partial = if nightly {
        NIGHTLY_PARTIAL
    } else {
        DEFAULT_PARTIAL
    };
    let lock = File::create(base.join("operation.lock"))?;
    let mut status = Status::default();
    if matches!(op, Operation::Cancel | Operation::Pause) {
        let pause = op == Operation::Pause;
        fs::write(base.join("control"), if pause { "pause" } else { "cancel" })?;
        lock.lock()?;
        if !pause {
            remove_partial(&base, partial)?;
        }
        status.message = if pause { "Paused" } else { "Cancelled" }.into();
        return Ok(status);
    }
    lock.try_lock()
        .context("Another app operation is running")?;
    fs::write(base.join("control"), "")?;
    let old = if product == Product::Venture {
        Registry::default()
    } else {
        launch::registry(product)?
    };
    status.installed = old.active.as_ref().map(|r| r.version.clone());
    if let Some(installed) = &status.installed {
        let version = semver::Version::parse(installed)?;
        ensure!(
            catalog::nightly_revision(&version).is_some() == nightly,
            "Current installation belongs to a different release channel"
        );
    }
    if nightly
        && (matches!(
            op,
            Operation::Refresh | Operation::Update | Operation::Resume | Operation::Rollback
        ) || (launch::nightly_activation_supported()
            && matches!(op, Operation::Install | Operation::Repair)))
    {
        if let Some(next) =
            nightly::check_or_stage(product, op, &base, &old, status.clone(), &progress)?
        {
            return Ok(next);
        }
    }
    ensure!(
        !nightly || bundled(),
        "This Nightly build has no authenticated bootstrap packages"
    );
    let refreshed = base.join("refreshed.json");
    status.refreshed_at = fs::read_to_string(&refreshed)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_default();
    progress(status.clone());
    if op == Operation::Uninstall {
        let _running = install::exclusive(&base)?;
        install::commit(
            product,
            &base,
            &old,
            &Registry {
                highest_schema: old.highest_schema,
                ..Default::default()
            },
        )?;
        remove_partial(&base, partial)?;
        status.installed = None;
        status.message = "Removed. History retained".into();
        return Ok(status);
    }
    let (remote, p) = if bundled() {
        (
            None,
            bundled::package(product)
                .context("Incompatible Nightly catalog. Reinstall Venture Nightly.")?,
        )
    } else {
        let runtime = runtime()?;
        #[cfg(test)]
        let fixture = std::env::var_os("FLEETWORKS_SIGNED_FIXTURE").map(PathBuf::from);
        #[cfg(not(test))]
        let fixture: Option<PathBuf> = None;
        let verified = match fixture {
            #[cfg(test)]
            Some(dir) => {
                let root = fs::read(dir.join("stable.root.json"))?;
                let url = url::Url::from_directory_path(dir.join("repo"))
                    .map_err(|_| anyhow::anyhow!("Invalid test feed"))?;
                runtime.block_on(catalog::load(product, "stable", &base, &root, url))?
            }
            _ => runtime.block_on(catalog::refresh(
                product,
                &channel,
                &launch::suite_config()?,
            ))?,
        };
        (Some((runtime, verified.repository)), verified.package)
    };
    ensure!(p.schema >= old.highest_schema, "Storage downgrade refused");
    if remote.is_some() {
        status.refreshed_at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        launch::atomic_json(&refreshed, &status.refreshed_at)?;
        status.catalog = CatalogStatus::Verified;
    } else {
        status.bundled_version = Some(p.version.clone());
    }
    status.available = Some(p.version.clone());
    status.download_bytes = if bundled() { 0 } else { p.bytes };
    status.peak_bytes = p.peak();
    status.notes = p.notes.clone();
    if op == Operation::Refresh {
        if bundled() {
            status.message = "Included with Venture Nightly".into();
        }
        return Ok(status);
    }
    if op == Operation::Rollback {
        let (_, repo) = remote
            .as_ref()
            .context("Bundled Nightly apps can only be repaired")?;
        let previous = old.previous.as_ref().context("No previous version")?;
        ensure!(
            previous.schema >= old.highest_schema
                && catalog::digest(repo, &previous.target)? == previous.archive,
            "Previous release is no longer authorized"
        );
        let _running = install::exclusive(&base)?;
        install::health(&launch::verified_entry(product, previous)?)?;
        install::commit(
            product,
            &base,
            &old,
            &Registry {
                active: old.previous.clone(),
                previous: old.active.clone(),
                highest_schema: old.highest_schema,
            },
        )?;
        status.installed = Some(previous.version.clone());
        status.message = "Previous version restored".into();
        return Ok(status);
    }
    if let Some(active) = &old.active {
        ensure!(
            semver::Version::parse(&p.version)? >= semver::Version::parse(&active.version)?,
            "Downgrade refused"
        );
        ensure!(
            active.version != p.version || active.archive == p.sha256,
            "Published bytes changed for installed version"
        );
    }
    let disk = rustix::fs::statvfs(&base)?;
    ensure!(
        disk.f_bavail.saturating_mul(disk.f_frsize) >= p.peak(),
        "Insufficient space for staged installation"
    );
    control(&base)?;
    let archive = if let Some((runtime, _)) = remote {
        status.message = "Downloading".into();
        progress(status.clone());
        let archive = runtime.block_on(download(
            &base,
            partial,
            &p.signature,
            &p.sha256,
            p.bytes,
            p.download_url(),
            |fraction| {
                status.fraction = fraction;
                progress(status.clone());
            },
        ))?;
        control(&base)?;
        status.message = "Verifying".into();
        progress(status.clone());
        if launch::file_digest(&archive)? != p.sha256 {
            fs::remove_file(archive)?;
            anyhow::bail!("Archive verification failed")
        }
        File::open(archive)?
    } else {
        status.message = "Verifying bundled app".into();
        progress(status.clone());
        bundled::archive(&base, &p)
            .context("Bundled app missing or damaged. Reinstall Venture Nightly.")?
    };
    control(&base)?;
    let _running = install::exclusive(&base)?;
    status.message = "Installing".into();
    progress(status.clone());
    let stage = tempfile::Builder::new()
        .prefix("release-")
        .tempdir_in(&base)?;
    install::extract(archive, stage.path(), p.unpacked_bytes, &product.entry())?;
    let candidate = Release {
        version: p.version.clone(),
        directory: stage
            .path()
            .file_name()
            .context("Missing staging path")?
            .to_string_lossy()
            .into_owned(),
        digest: launch::file_digest(&stage.path().join(product.entry()))?,
        schema: p.schema,
        archive: p.sha256,
        target: p.signature,
    };
    install::health(&launch::verified_entry(product, &candidate)?)?;
    control(&base)?;
    let next = install::next_registry(&old, candidate);
    // Never let TempDir cleanup delete an activated release after an I/O error.
    let _ = stage.keep();
    install::commit(product, &base, &old, &next)?;
    remove_partial(&base, partial)?;
    status.installed = Some(p.version);
    status.fraction = 1.;
    status.message = "Ready to launch".into();
    Ok(status)
}

/// A nightly build never shares stable or preview trust.
pub fn channel() -> Result<String> {
    let build = option_env!("FLEETWORKS_CHANNEL").unwrap_or("stable");
    if build == "nightly" {
        return Ok(build.to_owned());
    }
    ensure!(matches!(build, "stable" | "dev"), "Unknown build channel");
    let file = launch::suite_config()?.join("channel.json");
    if !file.try_exists()? {
        return Ok(build.to_owned());
    }
    let selected: String = serde_json::from_reader(File::open(file)?)?;
    ensure!(
        matches!(selected.as_str(), "stable" | "dev"),
        "Unsupported channel"
    );
    Ok(selected)
}

pub fn set_channel(selected: &str) -> Result<()> {
    let _settings = launch::settings_lock(true)?;
    ensure!(
        channel()? != "nightly" && matches!(selected, "stable" | "dev"),
        "Nightly updates require a separate build"
    );
    if selected == "dev" {
        ensure!(
            !include_bytes!(concat!(env!("OUT_DIR"), "/dev.root.json")).is_empty(),
            "No trusted preview root in this build"
        );
    }
    launch::atomic_json(&launch::suite_config()?.join("channel.json"), &selected)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{operate, Operation};
    use fleetworks_launch::{self as launch, Product};
    use std::fs;
    use std::process::Command;

    #[test]
    #[ignore = "requires Python dependencies from scripts/requirements-products.txt"]
    fn signed_lifecycle() -> anyhow::Result<()> {
        let product = Product::Bbk;
        if std::env::var_os("FLEETWORKS_SIGNED_FIXTURE").is_none() {
            let dir = tempfile::tempdir()?;
            let status = Command::new(std::env::current_exe()?)
                .env("HOME", dir.path())
                .env("XDG_DATA_HOME", dir.path())
                .env(
                    "FLEETWORKS_SIGNED_FIXTURE",
                    dir.path().join("Fleetworks/applications/bbk"),
                )
                .args(["--ignored", "signed_lifecycle"])
                .status()?;
            assert!(status.success());
            return Ok(());
        }
        let base = launch::software(product)?;
        let publish = |release: &str| -> anyhow::Result<()> {
            let result = Command::new("python3")
                .env_remove("GITHUB_ACTIONS")
                .arg("../../scripts/product_update_fixture.py")
                .arg(&base)
                .arg(release)
                .status()?;
            assert!(result.success());
            Ok(())
        };
        let run = |op| operate(product, op, |_| {});
        let history = launch::data_dir(product, "local")?.join("history");
        fs::write(&history, b"saved")?;
        publish("1")?;
        super::packs::test_offline_install(&base)?;
        assert_eq!(run(Operation::Install)?.installed.as_deref(), Some("1.0.1"));
        publish("2")?;
        assert_eq!(run(Operation::Update)?.installed.as_deref(), Some("1.0.2"));
        let entry = base.join("current").join(product.entry());
        fs::write(&entry, "damaged")?;
        run(Operation::Repair)?;
        let before = fs::read(&entry)?;
        assert_eq!(
            run(Operation::Rollback)?.installed.as_deref(),
            Some("1.0.1")
        );
        assert_eq!(
            run(Operation::Rollback)?.installed.as_deref(),
            Some("1.0.2")
        );
        publish("3")?;
        assert!(run(Operation::Rollback).is_err());
        assert!(run(Operation::Update).is_err());
        assert_eq!(fs::read(&entry)?, before);
        fs::write(base.join("repo/metadata/timestamp.json"), "bad")?;
        assert!(run(Operation::Refresh).is_err());
        assert_eq!(fs::read(&entry)?, before);
        run(Operation::Uninstall)?;
        assert!(!entry.exists());
        assert_eq!(fs::read(history)?, b"saved");
        Ok(())
    }
}
