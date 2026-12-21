use anyhow::{ensure, Context, Result};
use fleetworks_launch::{self as launch, Product};
use semver::Version;
use serde::Deserialize;
use std::fs::File;
use std::path::Path;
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
    pub fn mirror(&self) -> String {
        format!(
            "https://github.com/xxxcess/noziro/releases/download/{}-v{}/{}",
            self.product.name(),
            self.version,
            self.signature
        )
    }
    fn check(&self, channel: &str) -> Result<()> {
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
                    "dev" | "nightly" =>
                        v.pre.as_str().starts_with(&format!("{channel}."))
                            && v.pre.as_str().ends_with(&format!(".g{}", self.revision)),
                    _ => false,
                },
            "Invalid release identity"
        );
        ensure!(
            self.signature.ends_with(".zip")
                && self
                    .signature
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
                && self.url == format!("{prefix}/download/v{}/{}", self.version, self.signature)
                && self.notes == format!("{prefix}/tag/v{}", self.version),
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
    let target = match (os, arch) {
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        _ => anyhow::bail!("Unsupported Nightly platform"),
    };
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
        p.check("nightly")?;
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
pub async fn refresh(
    product: Product,
    channel: &str,
    base: &Path,
) -> Result<(Repository, Package)> {
    let (root, url) = source(channel)?;
    load(product, channel, base, root, url).await
}

pub(super) fn source(channel: &str) -> Result<(&'static [u8], url::Url)> {
    let root: &[u8] = match channel {
        "stable" => include_bytes!(concat!(env!("OUT_DIR"), "/stable.root.json")),
        "dev" => include_bytes!(concat!(env!("OUT_DIR"), "/dev.root.json")),
        "nightly" => include_bytes!(concat!(env!("OUT_DIR"), "/nightly.root.json")),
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
) -> Result<(Repository, Package)> {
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
    package.check(channel)?;
    ensure!(
        target(&repo, &package.signature)?.length == package.bytes
            && digest(&repo, &package.signature)? == package.sha256,
        "Product metadata disagrees with signed target"
    );
    Ok((repo, package))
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
        .datastore(cache)
        .load()
        .await?;
    Ok((repo, guard))
}
