//! Nightly companions are built first. Only Venture embeds their catalog.
//! Neither a mutable installation receipt nor the presence of a nearby
//! executable grants launch authority in this channel.
use super::{Product, Release};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;

#[cfg(bundled_catalog)]
pub const BUNDLED_CATALOG: Option<&str> = Some(include_str!(env!("FLEETWORKS_BUNDLED_CATALOG")));
#[cfg(not(bundled_catalog))]
pub const BUNDLED_CATALOG: Option<&str> = None;

#[derive(Deserialize)]
struct Catalog {
    format: u32,
    packages: Vec<Pin>,
}

#[derive(Deserialize)]
struct Pin {
    product: Product,
    channel: String,
    version: String,
    revision: String,
    os: String,
    arch: String,
    format: String,
    rollout: String,
    signature: String,
    sha256: String,
    executable_sha256: String,
    schema: u32,
}

fn hex(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|c| c.is_ascii_hexdigit())
}

fn matches_catalog(
    contents: &str,
    product: Product,
    release: &Release,
    version: &str,
    revision: &str,
) -> Result<()> {
    let catalog: Catalog = serde_json::from_str(contents)?;
    ensure!(
        product != Product::Venture
            && catalog.format == 3
            && catalog.packages.len() == 2
            && hex(revision, 40)
            && version.contains("-nightly.")
            && version.ends_with(&format!(".g{revision}")),
        "Invalid Nightly catalog"
    );
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let target = if cfg!(target_os = "macos") {
        "apple-darwin"
    } else {
        "unknown-linux-gnu"
    };
    for companion in [Product::Bbk, Product::Vigil] {
        let pin = catalog
            .packages
            .iter()
            .find(|p| p.product == companion)
            .context("Missing Nightly companion")?;
        ensure!(
            pin.channel == "nightly"
                && pin.version == version
                && pin.revision == revision
                && pin.os == os
                && pin.arch == arch
                && pin.format == "zip"
                && pin.rollout == "active"
                && pin.schema == 1
                && pin.signature == format!("{}-{version}-{arch}-{target}.zip", companion.name())
                && hex(&pin.sha256, 64)
                && hex(&pin.executable_sha256, 64),
            "Invalid Nightly package pin"
        );
        if companion == product {
            ensure!(
                pin.sha256 == release.archive
                    && pin.executable_sha256 == release.digest
                    && pin.version == release.version
                    && pin.signature == release.target
                    && pin.schema == release.schema,
                "Installed package differs from this Nightly. Reinstall the companion"
            );
        }
    }
    Ok(())
}

pub(super) fn authenticate(product: Product, release: &Release) -> Result<()> {
    if let Some(contents) = BUNDLED_CATALOG {
        matches_catalog(
            contents,
            product,
            release,
            option_env!("FLEETWORKS_PACK_VERSION").context("Missing Nightly version")?,
            option_env!("FLEETWORKS_PACK_REVISION").context("Missing Nightly revision")?,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nightly_binds_both_archive_and_program_to_one_product_and_revision() {
        let revision = "a".repeat(40);
        let version = format!("1.2.3-nightly.5.g{revision}");
        let target = if cfg!(target_os = "macos") {
            "apple-darwin"
        } else {
            "unknown-linux-gnu"
        };
        let arch = std::env::consts::ARCH;
        let package = |product: &str| {
            json!({
                "product": product, "channel":"nightly", "version":version, "revision":revision,
                "os":std::env::consts::OS, "arch":arch, "format":"zip", "rollout":"active",
                "signature":format!("{product}-{version}-{arch}-{target}.zip"),
                "sha256":"b".repeat(64), "executable_sha256":"c".repeat(64), "schema":1,
            })
        };
        let mut catalog = json!({"format":3, "packages":[package("bbk"), package("vigil")]});
        let receipt = Release {
            version: version.clone(),
            directory: "release-game".to_owned(),
            digest: "c".repeat(64),
            schema: 1,
            archive: "b".repeat(64),
            target: format!("bbk-{version}-{arch}-{target}.zip"),
        };
        let valid = |data: &serde_json::Value, product, release: &Release| {
            matches_catalog(&data.to_string(), product, release, &version, &revision).is_ok()
        };
        assert!(valid(&catalog, Product::Bbk, &receipt));
        assert!(!valid(&catalog, Product::Vigil, &receipt));
        assert!(!valid(&catalog, Product::Venture, &receipt));
        for changed in [
            Release {
                digest: "d".repeat(64),
                ..receipt.clone()
            },
            Release {
                archive: "d".repeat(64),
                ..receipt.clone()
            },
            Release {
                version: "1.2.3".to_owned(),
                ..receipt.clone()
            },
            Release {
                schema: 2,
                ..receipt.clone()
            },
        ] {
            assert!(!valid(&catalog, Product::Bbk, &changed));
        }
        for field in [
            "channel",
            "revision",
            "arch",
            "os",
            "rollout",
            "executable_sha256",
        ] {
            let mut malformed = catalog.clone();
            malformed["packages"][0][field] = json!("different");
            assert!(!valid(&malformed, Product::Bbk, &receipt));
        }
        catalog["packages"][1] = package("bbk");
        assert!(!valid(&catalog, Product::Bbk, &receipt));
    }
}
