use anyhow::{ensure, Context, Result};
use fleetworks_launch::{self as launch, Product};
pub(super) use launch::nightly_revision;
use semver::Version;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use tough::{IntoVec, Repository, RepositoryLoader, TargetName};

#[derive(Deserialize)]
struct Inventory {
    format: u8,
    packages: Vec<Package>,
}
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct Package {
    product: Product,
    pub version: String,
    channel: String,
    os: String,
    arch: String,
    format: String,
    revision: String,
    url: String,
    pub bytes: u64,
    pub unpacked_bytes: u64,
    staging_bytes: u64,
    pub sha256: String,
    #[serde(default)]
    executable_sha256: Option<String>,
    pub signature: String,
    minimum_os: String,
    launcher_min: String,
    launcher_max: String,
    protocol_min: u16,
    protocol_max: u16,
    pub schema: u32,
    dependencies: Vec<Product>,
    pub notes: String,
    rollout: String,
}
impl Package {
    pub fn peak(&self) -> u64 {
        self.bytes
            .saturating_add(self.unpacked_bytes)
            .saturating_add(self.staging_bytes)
    }
    pub fn download_url(&self) -> String {
        if self.channel == "nightly" {
            return self.url.clone();
        }
        format!(
            "https://github.com/xxxcess/noziro/releases/download/{}-v{}/{}",
            self.product.name(),
            self.version,
            self.signature
        )
    }
    fn check(&self, channel: &str, source: PackageSource) -> Result<()> {
        let v = Version::parse(&self.version)?;
        let launcher = Version::parse(env!("CARGO_PKG_VERSION"))?;
        let prefix = "https://github.com/xxxcess/argos-osint/releases";
        ensure!(
            self.channel == channel
                && self.revision.len() == 40
                && self.revision.bytes().all(|b| b.is_ascii_hexdigit())
                && v.build.is_empty()
                && match channel {
                    "stable" => v.pre.is_empty(),
                    "dev" =>
                        v.pre.as_str().starts_with("dev.")
                            && v.pre.as_str().ends_with(&format!(".g{}", self.revision)),
                    "nightly" => nightly_revision(&v) == Some(self.revision.as_str()),
                    _ => false,
                },
            "Invalid release identity"
        );
        let release_tag = if channel == "nightly" && source == PackageSource::Remote {
            let platform = nightly_target(&self.os, &self.arch)?;
            ensure!(
                self.signature
                    == format!("{}-{}-{platform}.zip", self.product.name(), self.version)
                    && self
                        .executable_sha256
                        .as_deref()
                        .is_some_and(|pin| ascii_digest(pin, 64)),
                "Missing or invalid signed Nightly executable identity"
            );
            format!("venture-update-platform-{platform}-v{}", self.version)
        } else {
            ensure!(
                self.executable_sha256.is_none(),
                "Unexpected executable identity in package catalog"
            );
            format!("v{}", self.version)
        };
        ensure!(
            self.signature.ends_with(".zip")
                && self
                    .signature
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
                && self.url == format!("{prefix}/download/{release_tag}/{}", self.signature)
                && self.notes == format!("{prefix}/tag/{release_tag}"),
            "Invalid release source"
        );
        ensure!(
            self.bytes > 0
                && self.bytes <= 2 << 30
                && self.unpacked_bytes > 0
                && self.unpacked_bytes <= 4 << 30
                && self.staging_bytes > 0,
            "Invalid package size"
        );
        ensure!(
            self.schema == 1
                && self.protocol_min <= 1
                && self.protocol_max >= 1
                && Version::parse(&self.launcher_min)? <= launcher
                && launcher <= Version::parse(&self.launcher_max)?,
            "Upgrade Venture before installing this version"
        );
        ensure!(self.rollout == "active", "Rollout paused");
        ensure!(
            self.dependencies.iter().all(|&d| d == Product::Venture),
            "Missing product dependency"
        );
        check_os(&self.minimum_os)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PackageSource {
    Bootstrap,
    Remote,
}

fn ascii_digest(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn nightly_target(os: &str, arch: &str) -> Result<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Ok("x86_64-unknown-linux-gnu"),
        ("macos", "x86_64") => Ok("x86_64-apple-darwin"),
        ("macos", "aarch64") => Ok("aarch64-apple-darwin"),
        _ => anyhow::bail!("Unsupported Nightly platform"),
    }
}
/// A bundled catalog is a sealed pair for one Venture build. Unlike the
/// multi-platform TUF inventory, unrelated packages must never be ignored.
pub(super) fn companions(
    bytes: &[u8],
    product: Product,
    version: &str,
    revision: &str,
) -> Result<Package> {
    companions_for(
        bytes,
        product,
        version,
        revision,
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

pub(super) fn companions_for(
    bytes: &[u8],
    product: Product,
    version: &str,
    revision: &str,
    os: &str,
    arch: &str,
) -> Result<Package> {
    let target = nightly_target(os, arch)?;
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct LocalInventory {
        format: u8,
        packages: Vec<serde_json::Map<String, serde_json::Value>>,
    }
    let inventory: LocalInventory = serde_json::from_slice(bytes)?;
    ensure!(
        inventory.format == 3 && inventory.packages.len() == 2,
        "Invalid Nightly catalog"
    );
    let mut selected = None;
    for mut row in inventory.packages {
        // The launcher checks this additional pin before executing a bundled
        // app. Keep the remote format strict and independent of local builds.
        let pin = row
            .remove("executable_sha256")
            .context("Missing executable pin")?;
        ensure!(
            pin.as_str()
                .is_some_and(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit())),
            "Invalid executable pin"
        );
        let p: Package = serde_json::from_value(serde_json::Value::Object(row))?;
        ensure!(
            p.product != Product::Venture
                && p.version == version
                && p.revision == revision
                && p.os == os
                && p.arch == arch
                && p.format == "zip"
                && p.signature == format!("{}-{version}-{target}.zip", p.product.name())
                && p.sha256.len() == 64
                && p.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "Mismatched Nightly package"
        );
        p.check("nightly", PackageSource::Bootstrap)?;
        if p.product == product {
            ensure!(selected.is_none(), "Duplicate Nightly product");
            selected = Some(p);
        }
    }
    let mut package = selected.context("Missing Nightly product")?;
    // Keep the inventory source checks intact. Only the bundled installer
    // publishes its release notes under a platform-specific tag.
    package.notes = format!(
        "https://github.com/xxxcess/argos-osint/releases/tag/venture-platform-{target}-v{version}"
    );
    Ok(package)
}

fn numeric(s: &str) -> Result<[u32; 3]> {
    let mut numbers = [0; 3];
    for (i, value) in s.trim().split('.').enumerate() {
        ensure!(i < 3, "Invalid platform version");
        numbers[i] = value.parse()?;
    }
    Ok(numbers)
}
fn check_os(min: &str) -> Result<()> {
    #[cfg(target_os = "linux")]
    let (current, required) = {
        let output = std::process::Command::new("/usr/bin/getconf")
            .arg("GNU_LIBC_VERSION")
            .output()?;
        (
            String::from_utf8(output.stdout)?,
            min.strip_prefix("glibc ")
                .context("Unknown Linux requirement")?,
        )
    };
    #[cfg(target_os = "macos")]
    let (current, required) = (
        String::from_utf8(
            std::process::Command::new("/usr/bin/sw_vers")
                .arg("-productVersion")
                .output()?
                .stdout,
        )?,
        min,
    );
    ensure!(
        numeric(current.trim_start_matches("glibc "))? >= numeric(required)?,
        "Requires {min}"
    );
    Ok(())
}
pub(super) fn target(repo: &Repository, name: &str) -> Result<tough::schema::Target> {
    let key = TargetName::new(name)?;
    Ok(repo
        .targets()
        .signed
        .targets
        .get(&key)
        .context("Missing signed package target")?
        .clone())
}
pub fn digest(repo: &Repository, name: &str) -> Result<String> {
    let bytes = target(repo, name)?.hashes.sha256;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub(super) struct VerifiedPackage {
    pub repository: Repository,
    pub package: Package,
    pub inventory: Vec<u8>,
    checked_at: SystemTime,
}

impl VerifiedPackage {
    pub fn ensure_current(&self) -> Result<()> {
        let now = SystemTime::now();
        let seconds = i64::try_from(now.duration_since(UNIX_EPOCH)?.as_secs())?;
        let ages = [
            self.repository.root().signed.expires,
            self.repository.timestamp().signed.expires,
            self.repository.snapshot().signed.expires,
            self.repository.targets().signed.expires,
        ];
        ensure!(
            now >= self.checked_at
                && ages
                    .iter()
                    .all(|expiration| seconds < expiration.as_second()),
            "Signed Nightly catalog expired during installation"
        );
        Ok(())
    }
}

pub(super) async fn refresh(
    product: Product,
    channel: &str,
    base: &Path,
) -> Result<VerifiedPackage> {
    let (root, url) = source(channel)?;
    load(product, channel, base, root, url).await
}

pub(super) fn source(channel: &str) -> Result<(&'static [u8], url::Url)> {
    let root: &[u8] = match channel {
        "stable" => include_bytes!(concat!(env!("OUT_DIR"), "/stable.root.json")),
        "dev" => include_bytes!(concat!(env!("OUT_DIR"), "/dev.root.json")),
        "nightly" => launch::nightly_root(),
        _ => anyhow::bail!("Unknown channel"),
    };
    let url = url::Url::parse(&format!("https://xxxcess.github.io/noziro/tuf/{channel}/"))?;
    Ok((root, url))
}

pub(super) async fn load(
    product: Product,
    channel: &str,
    base: &Path,
    root: &[u8],
    url: url::Url,
) -> Result<VerifiedPackage> {
    let (repo, _lock) = repository(channel, base, root, url).await?;
    let name = "products.json";
    ensure!(
        target(&repo, name)?.length <= 4_194_304,
        "Inventory too large"
    );
    let bytes = repo
        .read_target(&TargetName::new(name)?)
        .await?
        .context("Missing inventory")?
        .into_vec()
        .await?;
    let inventory: Inventory = serde_json::from_slice(&bytes)?;
    ensure!(inventory.format == 3, "Unsupported inventory");
    let mut matching = inventory.packages.into_iter().filter(|p| {
        p.product == product
            && p.os == std::env::consts::OS
            && p.arch == std::env::consts::ARCH
            && p.format == "zip"
    });
    let package = matching.next().context("No package for this platform")?;
    ensure!(matching.next().is_none(), "Ambiguous product version");
    package.check(channel, PackageSource::Remote)?;
    ensure!(
        target(&repo, &package.signature)?.length == package.bytes
            && digest(&repo, &package.signature)? == package.sha256,
        "Product metadata disagrees with signed target"
    );
    Ok(VerifiedPackage {
        repository: repo,
        package,
        inventory: bytes,
        checked_at: SystemTime::now(),
    })
}

pub(super) async fn repository(
    channel: &str,
    base: &Path,
    root: &[u8],
    url: url::Url,
) -> Result<(Repository, File)> {
    ensure!(
        !root.is_empty(),
        "No trusted release root for {channel}. Installed apps remain available."
    );
    let cache = launch::private_dir(base.join("metadata").join(channel))?;
    let guard = File::create(cache.join("refresh.lock"))?;
    guard.lock()?;
    let repo = RepositoryLoader::new(&root, url.join("metadata/")?, url.join("targets/")?)
        .datastore(&cache)
        .load()
        .await?;
    let floor = MetadataFloor {
        root: repo.root().signed.version.get(),
        timestamp: repo.timestamp().signed.version.get(),
        snapshot: repo.snapshot().signed.version.get(),
        targets: repo.targets().signed.version.get(),
    };
    // The updater always starts from the compiled anchor. Tough can reset its
    // role caches while replaying a cross-signed root rotation. Retain the
    // last admitted versions separately so that replay cannot lower them.
    tokio::task::spawn_blocking(move || floor.record(&cache)).await??;
    Ok((repo, guard))
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
struct MetadataFloor {
    root: u64,
    timestamp: u64,
    snapshot: u64,
    targets: u64,
}

impl MetadataFloor {
    fn record(&self, cache: &Path) -> Result<()> {
        let path = cache.join("approved-versions.json");
        let previous: Self = match File::open(&path) {
            Ok(file) => serde_json::from_reader(file.take(1024))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error.into()),
        };
        ensure!(
            self.root > previous.root
                || (self.root == previous.root
                    && self.timestamp >= previous.timestamp
                    && self.snapshot >= previous.snapshot
                    && self.targets >= previous.targets),
            "Release catalog metadata is older than the last verified metadata"
        );
        if *self != previous {
            launch::atomic_json(&path, self)?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn nightly_package(
        product: Product,
        run: u32,
        bytes: u64,
        hash: &str,
    ) -> Result<Package> {
        let revision = "a".repeat(40);
        let version = format!("1.0.1-nightly.{run}.g{revision}");
        let signature = format!("{}-{version}-x86_64-unknown-linux-gnu.zip", product.name());
        let github = "https://github.com/xxxcess/argos-osint/releases";
        let tag = format!("venture-update-platform-x86_64-unknown-linux-gnu-v{version}");
        Ok(serde_json::from_value(json!({
            "product": product, "version": version, "revision": revision, "channel": "nightly",
            "os": "linux", "arch": "x86_64", "format": "zip", "signature": signature,
            "url": format!("{github}/download/{tag}/{signature}"),
            "notes": format!("{github}/tag/{tag}"),
            "bytes": bytes, "unpacked_bytes": 16, "staging_bytes": 16,
            "sha256": hash, "executable_sha256": "b".repeat(64), "minimum_os": "glibc 2.17",
            "launcher_min": "1.0.0", "launcher_max": "1.9.9", "schema": 1,
            "protocol_min": 1, "protocol_max": 1, "rollout": "active", "dependencies": []
        }))?)
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn nightly_zip_target_has_an_immutable_platform_identity() -> Result<()> {
        let valid = nightly_package(Product::Venture, 1, 200, &"b".repeat(64))?;
        valid.check("nightly", PackageSource::Remote)?;
        assert_eq!(valid.download_url(), valid.url);
        assert!(valid.check("stable", PackageSource::Remote).is_err());
        assert!(valid.check("nightly", PackageSource::Bootstrap).is_err());
        let mut altered = valid.clone();
        altered.executable_sha256 = None;
        assert!(altered.check("nightly", PackageSource::Remote).is_err());
        let mut altered = valid.clone();
        altered.url = altered
            .url
            .replace("venture-update-platform-", "venture-platform-");
        assert!(altered.check("nightly", PackageSource::Remote).is_err());
        let mut altered = valid;
        altered.signature = altered.signature.replace("venture-", "bbk-");
        assert!(altered.check("nightly", PackageSource::Remote).is_err());
        Ok(())
    }

    #[test]
    fn nightly_builds_require_a_positive_run_and_exact_revision() -> Result<()> {
        let sha = "a".repeat(40);
        let valid = Version::parse(&format!("1.0.1-nightly.2.g{sha}"))?;
        assert_eq!(nightly_revision(&valid), Some(sha.as_str()));
        for version in [
            format!("1.0.1-nightly.0.g{sha}"),
            format!("1.0.1-dev.2.g{sha}"),
            format!("1.0.1-nightly.2.extra.g{sha}"),
            format!("1.0.1-nightly.2.g{sha}+different"),
        ] {
            assert_eq!(nightly_revision(&Version::parse(&version)?), None);
        }
        Ok(())
    }
}
