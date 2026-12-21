//! Entirely local Nightly source. The installed Venture binary authenticates
//! the inventory, and that inventory authenticates each companion archive.
use super::catalog::{self, Package};
use anyhow::{ensure, Context, Result};
use fleetworks_launch::{Product, BUNDLED_CATALOG};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::Path;

/// This build installs BBK and Vigil from its own distribution only.
pub fn bundled() -> bool {
    BUNDLED_CATALOG.is_some() && option_env!("FLEETWORKS_CHANNEL") == Some("nightly")
}

pub(super) fn package(product: Product) -> Result<Package> {
    catalog::companions(
        BUNDLED_CATALOG.context("No bundled catalog")?.as_bytes(),
        product,
        option_env!("FLEETWORKS_PACK_VERSION").context("Missing Venture version")?,
        option_env!("FLEETWORKS_PACK_REVISION").context("Missing Venture revision")?,
    )
}

pub(super) fn archive(base: &Path, package: &Package) -> Result<File> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let root = exe
        .parent()
        .and_then(Path::parent)
        .context("Missing Venture root")?;
    #[cfg(target_os = "linux")]
    let dir = root.join("share/fleetworks/catalog");
    #[cfg(target_os = "macos")]
    let dir = root.join("Resources/catalog");
    let source = dir.join(&package.signature);
    snapshot(base, &source, package.bytes, &package.sha256)
}

// A mounted distribution can change during installation. Verify and extract
// the same anonymous private copy, and never modify the source or partials.
fn snapshot(base: &Path, source: &Path, bytes: u64, expected: &str) -> Result<File> {
    ensure!(
        source.symlink_metadata()?.is_file() && source.canonicalize()? == source,
        "Invalid bundled archive path"
    );
    let input = File::open(source)?;
    ensure!(
        input.metadata()?.len() == bytes,
        "Incorrect bundled archive size"
    );
    let mut input = input.take(bytes + 1);
    let mut copy = tempfile::tempfile_in(base)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        ensure!(input.limit() > 0, "Bundled archive grew");
        digest.update(&buffer[..n]);
        copy.write_all(&buffer[..n])?;
    }
    ensure!(
        input.limit() == 1 && format!("{:x}", digest.finalize()) == expected,
        "Bundled archive verification failed"
    );
    copy.rewind()?;
    Ok(copy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::os::unix::fs::symlink;
    use zip::{write::SimpleFileOptions, ZipWriter};

    fn inventory(version: &str, revision: &str, os: &str, arch: &str) -> serde_json::Value {
        let suffix = if os == "macos" {
            "apple-darwin"
        } else {
            "unknown-linux-gnu"
        };
        // The OS prerequisite is checked on the host that executes the test.
        let minimum = if cfg!(target_os = "macos") {
            "10.0"
        } else {
            "glibc 2.17"
        };
        let row = |product: &str| {
            let signature = format!("{product}-{version}-{arch}-{suffix}.zip");
            let base = "https://github.com/xxxcess/argos-osint/releases";
            json!({
                "product":product, "channel":"nightly", "os":os, "arch":arch, "format":"zip",
                "version":version, "revision":revision, "signature":signature,
                "bytes":200, "sha256":"b".repeat(64), "executable_sha256":"c".repeat(64),
                "unpacked_bytes":300, "staging_bytes":300, "schema":1, "dependencies":[],
                "protocol_min":1, "protocol_max":1, "launcher_min":"1.0.0", "launcher_max":"1.9.9",
                "url":format!("{base}/download/v{version}/{signature}"),
                "minimum_os":minimum, "notes":format!("{base}/tag/v{version}"), "rollout":"active"
            })
        };
        json!({"format":3,"packages":[row("bbk"),row("vigil")]})
    }

    #[test]
    fn bundled_notes_follow_the_verified_platform_release() -> Result<()> {
        let revision = "a".repeat(40);
        let version = format!("1.0.1-nightly.24.g{revision}");
        for (os, arch, target) in [
            ("linux", "x86_64", "x86_64-unknown-linux-gnu"),
            ("macos", "x86_64", "x86_64-apple-darwin"),
            ("macos", "aarch64", "aarch64-apple-darwin"),
        ] {
            let bytes = inventory(&version, &revision, os, arch).to_string();
            let package = catalog::companions_for(
                bytes.as_bytes(),
                Product::Vigil,
                &version,
                &revision,
                os,
                arch,
            )?;
            assert_eq!(package.notes, format!(
                "https://github.com/xxxcess/argos-osint/releases/tag/venture-platform-{target}-v{version}"
            ));
        }
        Ok(())
    }

    #[test]
    fn only_the_complete_platform_pair_for_this_build_is_eligible() -> Result<()> {
        let revision = "a".repeat(40);
        let version = format!("1.0.1-nightly.24.g{revision}");
        let os = std::env::consts::OS;
        let arch = if os == "linux" {
            "x86_64"
        } else {
            std::env::consts::ARCH
        };
        let valid = inventory(&version, &revision, os, arch);
        let read = |v: &serde_json::Value| {
            catalog::companions_for(
                v.to_string().as_bytes(),
                Product::Bbk,
                &version,
                &revision,
                os,
                arch,
            )
        };
        assert_eq!(read(&valid)?.version, version);
        let bytes = valid.to_string();
        let unsupported = catalog::companions_for(
            bytes.as_bytes(),
            Product::Bbk,
            &version,
            &revision,
            "linux",
            "aarch64",
        );
        assert_eq!(
            unsupported.err().unwrap().to_string(),
            "Unsupported Nightly platform"
        );
        let native = catalog::companions(bytes.as_bytes(), Product::Bbk, &version, &revision);
        if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
            assert_eq!(
                native.err().unwrap().to_string(),
                "Unsupported Nightly platform"
            );
        } else {
            assert_eq!(native?.version, version);
        }
        for (key, value) in [
            ("channel", json!("stable")),
            ("signature", json!("../vigil.zip")),
            ("notes", json!("https://example.org/release")),
            ("revision", json!("b".repeat(40))),
            ("arch", json!("wrong")),
            ("executable_sha256", serde_json::Value::Null),
            ("rollout", json!("paused")),
        ] {
            let mut altered = valid.clone();
            altered["packages"][1][key] = value;
            assert!(read(&altered).is_err(), "{key}");
        }
        let bbk = &valid["packages"][0];
        assert!(read(&json!({"format":3,"packages":[bbk,bbk]})).is_err());
        assert!(serde_json::from_value::<Package>(bbk.clone()).is_err());
        Ok(())
    }

    #[test]
    fn extraction_uses_the_verified_copy_even_if_the_distribution_changes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().canonicalize()?;
        let source = base.join("bbk.zip");
        let mut zip = ZipWriter::new(File::create_new(&source)?);
        zip.start_file("bin/app", SimpleFileOptions::default())?;
        zip.write_all(b"safe")?;
        zip.finish()?;
        let bytes = source.metadata()?.len();
        let digest = fleetworks_launch::file_digest(&source)?;
        let link = base.join("link.zip");
        symlink(&source, &link)?;
        assert!(snapshot(&base, &link, bytes, &digest).is_err());
        assert!(snapshot(&base, &source, bytes + 1, &digest).is_err());
        let verified = snapshot(&base, &source, bytes, &digest)?;
        fs::write(&source, vec![0; bytes as usize])?;
        assert!(snapshot(&base, &source, bytes, &digest).is_err());
        let stage = tempfile::tempdir_in(&base)?;
        crate::install::extract(verified, stage.path(), 4, Path::new("bin/app"))?;
        assert_eq!(fs::read(stage.path().join("bin/app"))?, b"safe");
        Ok(())
    }
}
