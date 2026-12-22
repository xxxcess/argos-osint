//! Suite settings shared by the launcher and updater. Applications never
//! accept installation paths from a launch request.
use super::{atomic_json, private_dir, registry, root, Product};
use anyhow::{ensure, Context, Result};
use std::fs::{self, File};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

pub fn suite_config() -> Result<PathBuf> {
    private_dir(
        dirs::config_dir()
            .context("Missing configuration directory")?
            .join("Fleetworks/suite"),
    )
}

/// Readers hold a shared lock through activation. A preference change cannot
/// redirect an in-flight install, or switch channels between verify and commit.
pub fn settings_lock(write: bool) -> Result<File> {
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(suite_config()?.join("settings.lock"))?;
    if write {
        lock.try_lock()
    } else {
        lock.try_lock_shared()
    }
    .context("An application change is in progress")?;
    Ok(lock)
}

fn default_root() -> Result<PathBuf> {
    if cfg!(target_os = "macos") {
        Ok(dirs::home_dir()
            .context("No home directory")?
            .join("Applications/Fleetworks"))
    } else {
        Ok(root()?.join("applications"))
    }
}

fn validate_parent(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && path
                .to_str()
                .is_some_and(|s| !s.chars().any(char::is_control)),
        "Invalid installation location"
    );
    let metadata = path.symlink_metadata()?;
    // SAFETY: geteuid has no preconditions.
    ensure!(
        metadata.is_dir()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o022 == 0,
        "Select a folder owned by your user without shared write access"
    );
    Ok(())
}

pub fn install_root() -> Result<PathBuf> {
    let file = suite_config()?.join("location.json");
    if !file.try_exists()? {
        return default_root();
    }
    let dir: PathBuf = serde_json::from_reader(File::open(file)?)?;
    ensure!(dir.ends_with("Fleetworks"), "Invalid product folder");
    validate_parent(dir.parent().context("Missing parent")?)?;
    // An unmounted volume must never cause a fresh empty install on the
    // underlying disk. Require the original, privately provisioned directory.
    ensure!(dir.is_dir(), "Application folder unavailable");
    private_dir(dir)
}

pub fn set_install_root(parent: &Path) -> Result<()> {
    let _settings = settings_lock(true)?;
    let parent = parent.canonicalize()?;
    validate_parent(&parent)?;
    let next = parent.join("Fleetworks");
    let current = install_root()?;
    if next == current {
        return Ok(());
    }
    let mut guards = Vec::new();
    for product in [Product::Bbk, Product::Vigil] {
        let old = private_dir(current.join(product.name()))?;
        let running = File::create(old.join("running.lock"))?;
        running
            .try_lock()
            .context("Close optional applications before changing folders")?;
        guards.push(running);
        ensure!(
            registry(product)?.active.is_none()
                && !old.join("partial").try_exists()?
                && !old.join("nightly-partial").try_exists()?,
            "Remove optional software and cancel partial downloads before changing folders"
        );
    }
    // Never adopt a pre-populated registry or executables from the chooser.
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&next)
        .context("Choose a folder without an existing Fleetworks subfolder")?;
    atomic_json(&suite_config()?.join("location.json"), &next)
}

pub fn software(product: Product) -> Result<PathBuf> {
    let base = if product == Product::Venture {
        default_root()?
    } else {
        install_root()?
    };
    private_dir(base.join(product.name()))
}
