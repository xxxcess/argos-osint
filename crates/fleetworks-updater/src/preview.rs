//! Discovery of manual installers from the public download site.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{ensure, Result};
use semver::Version;
use serde::Deserialize;

use crate::catalog::{nightly_revision, nightly_target};

const INSTALLER_CATALOG: &str = "https://xxxcess.github.io/noziro/catalog/venture-platforms.json";
const MAX_CATALOG_BYTES: usize = 32 * 1024;

/// A matching Nightly bootstrap offered on the download site for manual installation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewInstaller {
    pub version: String,
    pub download_url: String,
}

#[derive(Deserialize)]
struct Catalog {
    format: u8,
    platforms: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct Platform {
    format: u8,
    channel: String,
    version: String,
    revision: String,
    packages: Vec<Installer>,
}

#[derive(Deserialize)]
struct Installer {
    target: String,
    name: String,
}

fn build_key(version: &Version) -> Option<(u64, u64, u64, u64)> {
    nightly_revision(version)?;
    let run = version.pre.as_str().split('.').nth(1)?.parse().ok()?;
    Some((version.major, version.minor, version.patch, run))
}

fn select(
    bytes: &[u8],
    os: &str,
    arch: &str,
    installed: &str,
    signed: Option<&str>,
) -> Result<Option<PreviewInstaller>> {
    let target = nightly_target(os, arch)?;
    let catalog: Catalog = serde_json::from_slice(bytes)?;
    ensure!(
        catalog.format == 1,
        "Unknown preview installer catalog format"
    );
    let Some(entry) = catalog.platforms.get(target) else {
        return Ok(None);
    };
    let entry = Platform::deserialize(entry)?;
    let version = Version::parse(&entry.version)?;
    ensure!(
        entry.format == 1
            && entry.channel == "nightly"
            && nightly_revision(&version) == Some(entry.revision.as_str()),
        "Invalid Nightly preview identity"
    );
    let candidate = build_key(&version);
    let current = build_key(&Version::parse(installed)?);
    let signed = signed.and_then(|version| Version::parse(version).ok());
    let newest = current.max(signed.as_ref().and_then(build_key));
    if current.is_none() || candidate <= newest {
        return Ok(None);
    }

    let extension = if os == "macos" { "dmg" } else { "run" };
    let filename = format!("Venture-{version}-{target}.{extension}");
    let [installer] = entry.packages.as_slice() else {
        return Ok(None);
    };
    ensure!(
        installer.target == target && installer.name == filename,
        "Mismatched Nightly preview package"
    );
    // Construct the known release URL. Catalog data never supplies a URL or
    // enters the signed package installation path.
    let download_url = format!(
        "https://github.com/xxxcess/argos-osint/releases/download/venture-platform-{target}-v{version}/{filename}"
    );
    Ok(Some(PreviewInstaller {
        version: entry.version,
        download_url,
    }))
}

pub(super) async fn discover(
    installed: &str,
    signed: Option<&str>,
) -> Result<Option<PreviewInstaller>> {
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(8))
        .build()?;
    let mut response = client
        .get(INSTALLER_CATALOG)
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes.len() + chunk.len() <= MAX_CATALOG_BYTES,
            "Preview installer catalog too large"
        );
        bytes.extend_from_slice(&chunk);
    }
    select(
        &bytes,
        std::env::consts::OS,
        std::env::consts::ARCH,
        installed,
        signed,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn discovers_only_a_newer_matching_manual_installer() -> Result<()> {
        let apple = "aarch64-apple-darwin";
        let revision = "a".repeat(40);
        let version = format!("1.0.1-nightly.46.g{revision}");
        let current = format!("1.0.1-nightly.42.g{revision}");
        let conflicting = format!("1.0.1-nightly.46.g{}", "0".repeat(40));
        let name = format!("Venture-{version}-{apple}.dmg");
        let mut catalog = json!({
            "format": 1,
            "platforms": {
                apple: {
                    "format": 1, "channel": "nightly", "revision": revision, "version": version,
                    "packages": [{"target": apple, "name": name, "url": "https://example.org/"}]
                }
            }
        });
        let bytes = catalog.to_string();
        let offer = select(bytes.as_bytes(), "macos", "aarch64", &current, None)?
            .expect("matching newer preview");
        assert_eq!(offer.version, version);
        assert!(offer
            .download_url
            .starts_with("https://github.com/xxxcess/argos-osint/releases/download/"));
        assert!(offer.download_url.ends_with(&name));
        for (os, arch, installed, signed) in [
            ("macos", "aarch64", conflicting.as_str(), None),
            ("macos", "aarch64", current.as_str(), Some(version.as_str())),
            ("macos", "x86_64", current.as_str(), None),
            ("macos", "aarch64", "1.0.1", None),
        ] {
            assert!(select(bytes.as_bytes(), os, arch, installed, signed)?.is_none());
        }
        catalog["platforms"][apple]["packages"][0]["name"] = json!("other.dmg");
        assert!(select(
            catalog.to_string().as_bytes(),
            "macos",
            "aarch64",
            &current,
            None
        )
        .is_err());
        Ok(())
    }
}
