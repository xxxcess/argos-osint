//! Signed Nightly package operations. Venture stages for the platform updater.
//! Optional apps activate independently under their existing running lock.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{ensure, Context, Result};
use fleetworks_launch::{self as launch, Product, Registry, Release};
use semver::Version;

use crate::catalog::{self, Package, VerifiedPackage};
use crate::{
    bundled, control, download, install, remove_partial, runtime, CatalogStatus, Operation, Status,
    NIGHTLY_PARTIAL,
};

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod signed_fixture;

pub(super) fn core_cache() -> Result<PathBuf> {
    // A core download must never read or change the platform install selector.
    launch::private_dir(
        dirs::cache_dir()
            .context("Missing cache directory")?
            .join("Fleetworks/nightly/core"),
    )
}

fn installed_core_version() -> Option<String> {
    let packaged = option_env!("FLEETWORKS_PACK_VERSION")?;
    let revision = option_env!("FLEETWORKS_PACK_REVISION")?;
    let version = Version::parse(packaged).ok()?;
    (catalog::nightly_revision(&version) == Some(revision)).then(|| packaged.to_owned())
}

fn check_candidate(
    package: &Package,
    bootstrap: Option<&Package>,
    old: &Registry,
    installed: Option<&str>,
) -> Result<()> {
    let candidate = Version::parse(&package.version)?;
    ensure!(
        package.schema >= old.highest_schema,
        "Storage downgrade refused"
    );
    if let Some(installed) = installed {
        ensure!(
            candidate >= Version::parse(installed)?,
            "Signed catalog is older than the installed build"
        );
    }
    if let Some(active) = &old.active {
        ensure!(
            active.version != package.version || active.archive == package.sha256,
            "Published bytes changed for installed version"
        );
    }
    if let Some(bootstrap) = bootstrap {
        ensure!(
            candidate >= Version::parse(&bootstrap.version)?,
            "Signed catalog is older than the bootstrap package"
        );
        ensure!(
            bootstrap.version != package.version || bootstrap.sha256 == package.sha256,
            "Published bytes differ from the matching bootstrap package"
        );
    }
    Ok(())
}

pub(super) fn check_or_stage(
    product: Product,
    op: Operation,
    base: &Path,
    old: &Registry,
    mut status: Status,
    progress: &impl Fn(Status),
) -> Result<Option<Status>> {
    let activate = product != Product::Venture && launch::nightly_activation_supported();
    let bootstrap = if product == Product::Venture {
        status.installed = installed_core_version();
        None
    } else {
        bundled::package(product).ok()
    };
    if let Some(bootstrap) = &bootstrap {
        status.bundled_version = Some(bootstrap.version.clone());
        status.available = Some(bootstrap.version.clone());
        status.peak_bytes = bootstrap.peak();
        status.notes = bootstrap.notes.clone();
    }
    status.message = "Checking signed Nightly catalog".into();
    progress(status.clone());
    let machine = runtime()?;
    let config = launch::suite_config()?;
    let remote = machine
        .block_on(catalog::refresh(product, "nightly", &config))
        .and_then(|verified| {
            check_candidate(
                &verified.package,
                bootstrap.as_ref(),
                old,
                status.installed.as_deref(),
            )?;
            Ok(verified)
        });
    if product == Product::Venture && op == Operation::Refresh {
        if let Some(installed) = &status.installed {
            let signed = remote
                .as_ref()
                .ok()
                .map(|item| item.package.version.as_str());
            if let Ok(preview) = machine.block_on(crate::preview::discover(installed, signed)) {
                status.preview_installer = preview;
                status.refreshed_at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
            }
        }
    }
    let verified = match remote {
        Ok(verified) => verified,
        Err(error) => {
            status.catalog = CatalogStatus::Unavailable;
            status.message = if status.preview_installer.is_some() {
                "New preview installer available".into()
            } else if status.refreshed_at > 0 {
                "No newer preview installer found".into()
            } else if bootstrap.is_some() {
                "Signed Nightly catalog unavailable · Bundled app available".into()
            } else {
                "Signed Nightly catalog unavailable".into()
            };
            if op == Operation::Refresh {
                return Ok(Some(status));
            }
            if matches!(op, Operation::Install | Operation::Repair)
                && bootstrap.as_ref().is_some_and(|package| {
                    old.active.as_ref().is_none_or(|active| {
                        active.version == package.version && active.archive == package.sha256
                    })
                })
            {
                return Ok(None);
            }
            progress(status);
            return Err(error.context("Could not verify a compatible signed Nightly update"));
        }
    };
    let package = &verified.package;

    let already_included = bootstrap
        .as_ref()
        .is_some_and(|item| item.version == package.version && item.sha256 == package.sha256);
    status.catalog = CatalogStatus::Verified;
    status.refreshed_at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    status.available = Some(package.version.clone());
    status.download_bytes = if already_included { 0 } else { package.bytes };
    status.peak_bytes = package.peak();
    status.notes = package.notes.clone();
    status.message = if already_included {
        "Signed Nightly catalog verified · Bundled app available"
    } else {
        "Signed Nightly catalog verified"
    }
    .into();
    if op == Operation::Rollback {
        ensure!(
            activate,
            "Signed Nightly rollback is unavailable on this platform"
        );
        return restore(product, base, old, &verified, status).map(Some);
    }
    let cached_archive = base.join(NIGHTLY_PARTIAL).join(&package.sha256);
    if op == Operation::Refresh && !status.update_available() {
        return Ok(Some(status));
    }
    let cached = verify_archive(&cached_archive, package).is_ok();
    if op == Operation::Refresh {
        if cached {
            status.fraction = 1.0;
            status.staged = Some(package.version.clone());
            status.message = if activate {
                "Verified download · Ready to install"
            } else {
                "Verified download · Installation unavailable"
            }
            .into();
        }
        return Ok(Some(status));
    }

    ensure!(
        status.update_available()
            || (activate
                && matches!(
                    op,
                    Operation::Install | Operation::Repair | Operation::Resume
                )),
        "No newer compatible signed Nightly update"
    );
    let installer = CompanionInstall {
        product,
        base,
        old,
        machine: &machine,
        verified: &verified,
        trusted_root: launch::nightly_root(),
    };
    if activate && already_included {
        if let Ok(archive) = bundled::archive(base, package) {
            return installer.apply(archive, status, progress).map(Some);
        }
        status.download_bytes = package.bytes;
    }
    if cached {
        control(base)?;
        if activate {
            let archive = bundled::snapshot(base, &cached_archive, package.bytes, &package.sha256)?;
            return installer.apply(archive, status, progress).map(Some);
        }
        status.fraction = 1.0;
        status.staged = Some(package.version.clone());
        status.message = "Verified download · Installation unavailable".into();
        return Ok(Some(status));
    }
    let disk = rustix::fs::statvfs(base)?;
    let cached_bytes = cached_archive
        .symlink_metadata()
        .ok()
        .filter(fs::Metadata::is_file)
        .map_or(0, |metadata| metadata.len());
    let cached_bytes = if cached_bytes >= package.bytes {
        // A complete cache entry has already failed verification above.
        fs::remove_file(&cached_archive)?;
        0
    } else {
        cached_bytes
    };
    ensure!(
        disk.f_bavail.saturating_mul(disk.f_frsize) >= package.bytes - cached_bytes,
        "Insufficient space for the Nightly download"
    );
    control(base)?;
    status.message = "Downloading signed Nightly update".into();
    progress(status.clone());
    let archive = machine.block_on(download(
        base,
        NIGHTLY_PARTIAL,
        &package.signature,
        &package.sha256,
        package.bytes,
        package.download_url(),
        |fraction| {
            status.fraction = fraction;
            progress(status.clone());
        },
    ))?;
    control(base)?;
    status.message = "Verifying downloaded Nightly update".into();
    progress(status.clone());
    if let Err(error) = verify_archive(&archive, package) {
        let _ = fs::remove_file(archive);
        return Err(error);
    }
    control(base)?;
    if activate {
        let archive = bundled::snapshot(base, &archive, package.bytes, &package.sha256)?;
        return installer.apply(archive, status, progress).map(Some);
    }
    status.fraction = 1.0;
    status.staged = Some(package.version.clone());
    status.message = "Verified download · Installation unavailable".into();
    Ok(Some(status))
}

struct CompanionInstall<'a> {
    product: Product,
    base: &'a Path,
    old: &'a Registry,
    machine: &'a tokio::runtime::Runtime,
    verified: &'a VerifiedPackage,
    trusted_root: &'a [u8],
}

impl CompanionInstall<'_> {
    fn apply(
        &self,
        archive: File,
        mut status: Status,
        progress: &impl Fn(Status),
    ) -> Result<Status> {
        let Self {
            product,
            base,
            old,
            machine,
            verified,
            trusted_root,
        } = *self;
        let package = &verified.package;
        let disk = rustix::fs::statvfs(base)?;
        ensure!(
            disk.f_bavail.saturating_mul(disk.f_frsize) >= package.peak() - package.bytes,
            "Insufficient space for staged installation"
        );
        status.fraction = 1.0;
        status.staged = Some(package.version.clone());
        status.message = "Verified download · Waiting to install".into();
        progress(status.clone());
        let _running = install::exclusive(base)?;
        control(base)?;
        verified.ensure_current()?;
        status.message = "Installing signed Nightly update".into();
        progress(status.clone());
        let stage = tempfile::Builder::new()
            .prefix("release-")
            .tempdir_in(base)?;
        let stage_root = stage.path().canonicalize()?;
        install::extract(
            archive,
            &stage_root,
            package.unpacked_bytes,
            &product.entry(),
        )?;

        // Keep the signed grant inside the inactive release until the atomic
        // selector changes. The registry receipt never grants executable identity.
        let proof = stage_root.join(launch::NIGHTLY_AUTHORIZATION_DIR);
        fs::create_dir(&proof)?;
        machine.block_on(verified.repository.cache_metadata(&proof, true))?;
        fs::write(proof.join("products.json"), &verified.inventory)?;
        fs::write(
            proof.join("authorized-targets.json"),
            serde_json::to_vec(verified.repository.targets())?,
        )?;
        for file in fs::read_dir(&proof)? {
            File::open(file?.path())?.sync_all()?;
        }
        File::open(&proof)?.sync_all()?;
        let release = Release {
            version: package.version.clone(),
            directory: stage_root
                .file_name()
                .context("Missing staging path")?
                .to_string_lossy()
                .into_owned(),
            digest: launch::file_digest(&stage_root.join(product.entry()))?,
            schema: package.schema,
            archive: package.sha256.clone(),
            target: package.signature.clone(),
        };
        let entry =
            launch::verified_nightly_candidate(product, &release, &stage_root, trusted_root)?;
        install::health(&entry)?;
        control(base)?;
        verified.ensure_current()?;
        let next = install::next_registry(old, release);
        let _ = stage.keep();
        install::commit(product, base, old, &next)?;
        remove_partial(base, NIGHTLY_PARTIAL)?;
        status.installed = Some(package.version.clone());
        status.staged = None;
        status.message = "Ready to launch".into();
        Ok(status)
    }
}

fn restore(
    product: Product,
    base: &Path,
    old: &Registry,
    verified: &VerifiedPackage,
    mut status: Status,
) -> Result<Status> {
    let previous = old.previous.as_ref().context("No previous version")?;
    ensure!(
        previous.schema >= old.highest_schema
            && catalog::digest(&verified.repository, &previous.target)? == previous.archive,
        "Previous release is no longer authorized"
    );
    let _running = install::exclusive(base)?;
    install::health(&launch::verified_entry(product, previous)?)?;
    control(base)?;
    verified.ensure_current()?;
    install::commit(
        product,
        base,
        old,
        &Registry {
            active: old.previous.clone(),
            previous: old.active.clone(),
            highest_schema: old.highest_schema,
        },
    )?;
    status.installed = Some(previous.version.clone());
    status.message = "Previous version restored".into();
    Ok(status)
}

fn verify_archive(archive: &Path, package: &Package) -> Result<()> {
    let metadata = archive.symlink_metadata()?;
    ensure!(
        metadata.is_file()
            && metadata.len() == package.bytes
            && launch::file_digest(archive)? == package.sha256,
        "Nightly archive verification failed"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::catalog::tests::nightly_package;

    #[test]
    fn candidate_availability_does_not_claim_a_local_or_older_version_is_new() -> Result<()> {
        let older = nightly_package(Product::Bbk, 2, 4, &"b".repeat(64))?;
        let current = nightly_package(Product::Bbk, 3, 4, &"c".repeat(64))?;
        let newer = nightly_package(Product::Bbk, 4, 4, &"d".repeat(64))?;
        let old = Registry::default();
        assert!(check_candidate(&older, Some(&current), &old, None).is_err());
        assert!(check_candidate(&older, None, &old, Some(&current.version)).is_err());
        check_candidate(&newer, Some(&current), &old, Some(&current.version))?;
        let mut status = Status {
            installed: Some(current.version.clone()),
            available: Some(newer.version),
            catalog: CatalogStatus::Unavailable,
            ..Default::default()
        };
        assert!(!status.update_available());
        status.catalog = CatalogStatus::Verified;
        assert!(status.update_available());
        status.available = Some(current.version.clone());
        assert!(!status.update_available());
        let mut changed = current.clone();
        changed.sha256 = "f".repeat(64);
        assert!(check_candidate(&changed, Some(&current), &old, None).is_err());
        Ok(())
    }

    #[test]
    fn prepared_bytes_must_match_signed_length_and_digest() -> Result<()> {
        let base = tempfile::tempdir()?;
        let archive = base.path().join("verified.zip");
        fs::write(&archive, b"safe")?;
        let target = nightly_package(Product::Vigil, 1, 4, &launch::file_digest(&archive)?)?;
        verify_archive(&archive, &target)?;
        let link = base.path().join("link.zip");
        symlink(&archive, &link)?;
        assert!(verify_archive(&link, &target).is_err());
        fs::write(&archive, b"fake")?;
        assert!(verify_archive(&archive, &target).is_err());
        fs::write(&archive, b"safee")?;
        assert!(verify_archive(&archive, &target).is_err());
        Ok(())
    }
}
