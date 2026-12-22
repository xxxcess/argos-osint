//! Offline launch authorization for an already activated Nightly companion.

use anyhow::{ensure, Context, Result};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use tough::schema::decoded::{Encode, Hex};
use tough::schema::{Root, Signed, Targets};
use tough::TargetName;

use super::{Product, Release};

/// The immutable launch proof sits next to the installed package's receipt.
pub const NIGHTLY_AUTHORIZATION_DIR: &str = ".nightly-authorization";

/// The Nightly trust anchor reviewed offline and embedded in this build.
pub fn nightly_root() -> &'static [u8] {
    include_bytes!(concat!(env!("OUT_DIR"), "/nightly.root.json"))
}

/// Whether this build can activate signed companion updates on this platform.
pub fn nightly_activation_supported() -> bool {
    !nightly_root().is_empty()
        && (cfg!(all(target_os = "linux", target_arch = "x86_64"))
            || (cfg!(target_os = "macos")
                && option_env!("FLEETWORKS_TEAM_ID").is_some_and(super::valid_team_id)))
}

#[derive(Deserialize)]
struct Inventory {
    format: u8,
    packages: Vec<Pin>,
}

#[derive(Deserialize)]
struct Pin {
    product: Product,
    os: String,
    arch: String,
    channel: String,
    format: String,
    rollout: String,
    version: String,
    revision: String,
    launcher_min: String,
    launcher_max: String,
    protocol_min: u16,
    protocol_max: u16,
    schema: u32,
    signature: String,
    bytes: u64,
    sha256: String,
    executable_sha256: String,
}

fn read(path: &Path, max: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    ensure!(
        file.metadata()?.is_file(),
        "Invalid Nightly authorization file"
    );
    file.take(max + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= max,
        "Nightly authorization file too large"
    );
    Ok(bytes)
}

/// Verify the retained target grant against a caller's trusted Nightly root.
/// Freshness and rollback checks are required before activation. An offline
/// launch uses the installed release's original grant without a metadata refresh.
pub fn verify_nightly_authorization(
    proof: &Path,
    product: Product,
    release: &Release,
    trusted_root: &[u8],
) -> Result<()> {
    ensure!(product != Product::Venture, "Expected a Nightly companion");
    ensure!(
        proof.symlink_metadata()?.is_dir(),
        "Missing Nightly authorization"
    );
    let mut root: Signed<Root> =
        serde_json::from_slice(trusted_root).context("Missing pinned Nightly trust root")?;
    root.signed.verify_role(&root)?;
    let mut remaining = 64;
    while let Some(version) = root.signed.version.get().checked_add(1) {
        let path = proof.join(format!("{version}.root.json"));
        match path.symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            other => other?,
        };
        ensure!(remaining > 0, "Nightly root rotation chain too long");
        remaining -= 1;
        let next: Signed<Root> = serde_json::from_slice(&read(&path, 1 << 20)?)?;
        ensure!(
            next.signed.version.get() == version,
            "Invalid Nightly root rotation"
        );
        root.signed.verify_role(&next)?;
        next.signed.verify_role(&next)?;
        root = next;
    }
    let targets: Signed<Targets> =
        serde_json::from_slice(&read(&proof.join("authorized-targets.json"), 10 << 20)?)?;
    root.signed.verify_role(&targets)?;
    let inventory = read(&proof.join("products.json"), 4 << 20)?;
    let catalog = targets
        .signed
        .targets
        .get(&TargetName::new("products.json")?)
        .context("Nightly inventory target missing")?;
    let inventory_hash: [u8; 32] = Sha256::digest(&inventory).into();
    ensure!(
        catalog.length == inventory.len() as u64
            && catalog.hashes.sha256.as_ref() == inventory_hash,
        "Nightly inventory differs from signed metadata"
    );
    let inventory: Inventory = serde_json::from_slice(&inventory)?;
    ensure!(inventory.format == 3, "Invalid Nightly inventory format");
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let mut matching = inventory.packages.iter().filter(|pin| {
        pin.product == product && pin.os == os && pin.arch == arch && pin.format == "zip"
    });
    let pin = matching.next().context("Nightly product target missing")?;
    ensure!(
        matching.next().is_none(),
        "Ambiguous Nightly product target"
    );
    let version = Version::parse(&pin.version)?;
    let launcher = Version::parse(env!("CARGO_PKG_VERSION"))?;
    if let Some(packaged) = option_env!("FLEETWORKS_PACK_VERSION") {
        let packaged = Version::parse(packaged)?;
        if nightly_revision(&packaged).is_some() {
            ensure!(version >= packaged, "Companion predates this Nightly build");
        }
    }
    let platform = match (os, arch) {
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        _ => anyhow::bail!("Unsupported Nightly platform"),
    };
    ensure!(
        pin.channel == "nightly"
            && pin.rollout == "active"
            && nightly_revision(&version) == Some(pin.revision.as_str())
            && pin.version == release.version
            && pin.schema == 1
            && pin.schema == release.schema
            && Version::parse(&pin.launcher_min)? <= launcher
            && launcher <= Version::parse(&pin.launcher_max)?
            && pin.protocol_min <= 1
            && pin.protocol_max >= 1
            && pin.signature == release.target
            && pin.signature == format!("{}-{version}-{platform}.zip", product.name())
            && pin.sha256 == release.archive
            && pin.executable_sha256 == release.digest,
        "Installed companion differs from its signed Nightly target"
    );
    let target = targets
        .signed
        .targets
        .get(&TargetName::new(&pin.signature)?)
        .context("Nightly package target missing")?;
    ensure!(
        target.length == pin.bytes && Hex::encode(&target.hashes.sha256) == pin.sha256,
        "Nightly package differs from signed metadata"
    );
    Ok(())
}

/// Returns the full source revision for a versioned Nightly package identity.
pub fn nightly_revision(version: &Version) -> Option<&str> {
    if !version.build.is_empty() {
        return None;
    }
    let mut parts = version.pre.as_str().split('.');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("nightly"), Some(run), Some(revision), None)
            if !run.is_empty() && run != "0" && run.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            let digest = revision.strip_prefix('g')?;
            (digest.len() == 40
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
            .then_some(digest)
        }
        _ => None,
    }
}
