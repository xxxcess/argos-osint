//! Install optional Embedded and Assistant resources together. Never replace a
//! running companion. A new Venture process discovers the committed receipt.
mod install;

use super::{catalog, channel, download, remove_partial, DEFAULT_PARTIAL};
use anyhow::{ensure, Context, Result};
use fleetworks_launch::{self as launch, Product};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use tough::{IntoVec, Repository, TargetName};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    format: u8,
    channel: String,
    packages: Vec<Pack>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pack {
    product: String,
    version: String,
    revision: String,
    target: String,
    signature: String,
    sha256: String,
    bytes: u64,
    unpacked_bytes: u64,
    files: BTreeMap<String, Member>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    owner: String,
    version: String,
    sha256: String,
    bytes: u64,
    executable: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    directory: String,
    revision: String,
    version: String,
    companion: String,
    manifest: String,
}

#[cfg(target_os = "linux")]
const HOST: &str = "bin/argos-api-host";
#[cfg(target_os = "macos")]
const HOST: &str = "Contents/MacOS/argos-api-host";
#[cfg(target_os = "linux")]
const MANIFEST: &str = "share/fleetworks/fleetworks-manifest.json";
#[cfg(target_os = "macos")]
const MANIFEST: &str = "Contents/Resources/fleetworks-manifest.json";

fn identity() -> Option<(&'static str, &'static str)> {
    Some((
        option_env!("FLEETWORKS_PACK_VERSION")?,
        option_env!("FLEETWORKS_PACK_REVISION")?,
    ))
}

fn root(feed: &str) -> Result<PathBuf> {
    launch::private_dir(
        launch::software(Product::Venture)?
            .join("resources")
            .join(feed),
    )
}

fn target() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Ok("x86_64-unknown-linux-gnu"),
        ("macos", "x86_64") => Ok("x86_64-apple-darwin"),
        ("macos", "aarch64") => Ok("aarch64-apple-darwin"),
        _ => anyhow::bail!("Embedded resources unavailable on this platform"),
    }
}

fn selected(inventory: Inventory, feed: &str, version: &str, revision: &str) -> Result<Vec<Pack>> {
    let platform = target()?;
    ensure!(
        inventory.format == 1 && inventory.channel == feed,
        "Wrong pack channel"
    );
    let mut pair: Vec<_> = inventory
        .packages
        .into_iter()
        .filter(|p| p.target == platform)
        .collect();
    pair.sort_by(|a, b| a.product.cmp(&b.product));
    ensure!(
        pair.len() == 2 && pair[0].product == "assistant" && pair[1].product == "embedded",
        "A matched Embedded and Assistant release is required"
    );
    for p in &pair {
        ensure!(
            p.version == version
                && p.revision == revision
                && p.signature == format!("{}-{version}-{platform}.zip", p.product)
                && p.sha256.len() == 64
                && p.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                && (1..=2 << 30).contains(&p.bytes)
                && (1..=4 << 30).contains(&p.unpacked_bytes)
                && (1..=4096).contains(&p.files.len()),
            "Incompatible resource inventory. Update Venture first."
        );
    }
    ensure!(
        pair[0].files.contains_key(MANIFEST)
            && pair[1].files.get(HOST).is_some_and(|file| file.executable),
        "Missing paired runtime"
    );
    Ok(pair)
}

async fn authenticated(
    repo: &Repository,
    feed: &str,
    version: &str,
    revision: &str,
) -> Result<Vec<Pack>> {
    let name = "packs.json";
    ensure!(
        catalog::target(repo, name)?.length <= 8 * 1024 * 1024,
        "Resource inventory too large"
    );
    let bytes = repo
        .read_target(&TargetName::new(name)?)
        .await?
        .context("No approved resources")?
        .into_vec()
        .await?;
    let pair = selected(serde_json::from_slice(&bytes)?, feed, version, revision)?;
    for p in &pair {
        ensure!(
            catalog::target(repo, &p.signature)?.length == p.bytes
                && catalog::digest(repo, &p.signature)? == p.sha256,
            "Pack differs from signed target"
        );
    }
    Ok(pair)
}

fn check(root: &Path, receipt: &Receipt) -> Result<PathBuf> {
    ensure!(
        receipt.directory.starts_with("release-")
            && receipt
                .directory
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "Invalid resource location"
    );
    let dir = root.join(&receipt.directory);
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "Missing resource directory"
    );
    let dir = dir.canonicalize()?;
    for (name, expected) in [(HOST, &receipt.companion), (MANIFEST, &receipt.manifest)] {
        let path = dir.join(name);
        ensure!(
            path.canonicalize()? == path
                && path.symlink_metadata()?.is_file()
                && launch::file_digest(&path)? == *expected,
            "Installed resources failed validation"
        );
    }
    let exe = dir.join(HOST);
    #[cfg(target_os = "macos")]
    {
        let team = option_env!("FLEETWORKS_TEAM_ID").context("Missing Developer ID team")?;
        ensure!(
            team.len() == 10
                && team
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()),
            "Invalid signing team"
        );
        let requirement=format!("anchor apple generic and certificate leaf[subject.OU] = \"{team}\" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists");
        for binary in [
            &exe,
            &dir.join("Contents/Resources/inbox-qa-pack/bin/fleetworks-assistant-bert"),
        ] {
            ensure!(
                binary.canonicalize()? == *binary
                    && std::process::Command::new("/usr/bin/codesign")
                        .args(["--verify", "--strict"])
                        .arg(format!("-R={requirement}"))
                        .arg(binary)
                        .status()?
                        .success(),
                "Unexpected resource signature"
            );
        }
    }
    Ok(exe)
}

fn discover(base: &Path, version: &str, revision: &str) -> Result<Option<PathBuf>> {
    let selector = base.join("active.json");
    if !selector.try_exists()? {
        return Ok(None);
    }
    let meta = selector.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() < 4096,
        "Invalid resource selector"
    );
    let receipt: Receipt = serde_json::from_reader(File::open(selector)?)?;
    if receipt.version != version || receipt.revision != revision {
        return Ok(None);
    }
    check(base, &receipt).map(Some)
}

/// Resolve only an exact-build match. A combined install uses its sibling first.
pub fn installed() -> Result<Option<PathBuf>> {
    let Some((version, revision)) = identity() else {
        return Ok(None);
    };
    discover(&root(&channel()?)?, version, revision)
}

/// Blocking worker entry point. Selection affects only future companion starts.
pub fn provision(mut report: impl FnMut(&str)) -> Result<PathBuf> {
    let (version, revision) = identity().context("Install an approved Venture release first")?;
    let _settings = launch::settings_lock(false)?;
    let feed = channel()?;
    let base = root(&feed)?;
    let lock = File::create(base.join("install.lock"))?;
    lock.try_lock()
        .context("Resource installation in progress")?;
    report("Checking signed resource inventory");
    let (pin, url) = catalog::source(&feed)?;
    let config = launch::suite_config()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let pair = runtime.block_on(async {
        let (repo, _guard) = catalog::repository(&feed, &config, pin, url).await?;
        authenticated(&repo, &feed, version, revision).await
    })?;
    let disk = rustix::fs::statvfs(&base)?;
    let peak = pair.iter().map(|p| p.bytes + p.unpacked_bytes).sum::<u64>();
    ensure!(
        disk.f_bavail.saturating_mul(disk.f_frsize) >= peak,
        "Insufficient free space for both packs"
    );
    let mut paths = Vec::new();
    for p in &pair {
        let url = format!(
            "https://github.com/xxxcess/argos-osint/releases/download/v{version}/{}",
            p.signature
        );
        report(&format!("Downloading {} resources", p.product));
        let file = runtime.block_on(download(
            &base,
            DEFAULT_PARTIAL,
            &p.signature,
            &p.sha256,
            p.bytes,
            url,
            |fraction| {
                report(&format!(
                    "Downloading {} · {:.0}%",
                    p.product,
                    100. * fraction
                ));
            },
        ))?;
        if launch::file_digest(&file)? != p.sha256 {
            fs::remove_file(file)?;
            anyhow::bail!("Resource verification failed");
        }
        paths.push(file);
    }
    report("Verifying and installing Embedded and Assistant");
    let result = activate(&base, &pair, &paths)?;
    let _ = remove_partial(&base, DEFAULT_PARTIAL);
    Ok(result)
}

fn activate(base: &Path, pair: &[Pack], paths: &[PathBuf]) -> Result<PathBuf> {
    let dir = install::install(base, pair, paths)?;
    let receipt = Receipt {
        directory: dir
            .file_name()
            .and_then(|p| p.to_str())
            .context("Invalid staging directory")?
            .into(),
        revision: pair[0].revision.clone(),
        version: pair[0].version.clone(),
        companion: pair[1].files[HOST].sha256.clone(),
        manifest: pair[0].files[MANIFEST].sha256.clone(),
    };
    let exe = check(base, &receipt).inspect_err(|_| {
        let _ = fs::remove_dir_all(&dir);
    })?;
    launch::atomic_json(&base.join("active.json"), &receipt)?;
    Ok(exe)
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn test_offline_install(base: &Path) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let version = "1.0.1";
    let revision = "a".repeat(40);
    let pin = fs::read(base.join("stable.root.json"))?;
    let url = url::Url::from_directory_path(base.join("repo")).unwrap();
    let pair = runtime.block_on(async {
        let (repo, _guard) = catalog::repository("stable", base, &pin, url).await?;
        assert!(authenticated(&repo, "stable", "1.0.9", &revision)
            .await
            .is_err());
        assert!(authenticated(&repo, "stable", version, &"b".repeat(40))
            .await
            .is_err());
        assert!(authenticated(&repo, "dev", version, &revision)
            .await
            .is_err());
        authenticated(&repo, "stable", version, &revision).await
    })?;
    let root = launch::private_dir(base.join("offline-packs"))?;
    let files: Vec<_> = pair.iter().map(|p| base.join(&p.signature)).collect();
    let exe = activate(&root, &pair, &files)?;
    assert_eq!(discover(&root, version, &revision)?, Some(exe.clone()));
    assert!(discover(&root, "1.1.0", &revision)?.is_none());
    fs::write(&files[1], b"corrupt")?;
    assert!(activate(&root, &pair, &files).is_err());
    assert_eq!(discover(&root, version, &revision)?, Some(exe.clone()));
    fs::write(exe, b"damaged")?;
    assert!(discover(&root, version, &revision).is_err());
    Ok(())
}
