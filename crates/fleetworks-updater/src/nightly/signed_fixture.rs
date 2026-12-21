use std::path::Path;
use std::process::Command;

use super::*;

#[test]
#[ignore = "requires Python dependencies from scripts/requirements-products.txt"]
fn signed_nightly_feed_checks_candidates_and_activates_only_healthy_companions() -> Result<()> {
    if std::env::var_os("FLEETWORKS_NIGHTLY_FIXTURE_HOME").is_none() {
        let temp = tempfile::tempdir()?;
        let status = Command::new(std::env::current_exe()?)
            .env("HOME", temp.path())
            .env("XDG_CONFIG_HOME", temp.path())
            .env("XDG_DATA_HOME", temp.path())
            .env("FLEETWORKS_NIGHTLY_FIXTURE_HOME", temp.path())
            .args(["--ignored", "signed_nightly_feed"])
            .status()?;
        assert!(status.success(), "isolated signed Nightly lifecycle");
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/nightly_feed.py");
    let generated = Command::new("python3")
        .arg(script)
        .arg(temp.path())
        .status()?;
    ensure!(
        generated.success(),
        "Could not prepare offline Nightly fixture"
    );
    let root = fs::read(temp.path().join("nightly.root.json"))?;
    let machine = runtime()?;
    let load = |name: &str, cache: &str, channel: &str| {
        let url =
            url::Url::from_directory_path(temp.path().join(name)).expect("absolute feed path");
        machine.block_on(catalog::load(
            Product::Bbk,
            channel,
            &temp.path().join(cache),
            &root,
            url,
        ))
    };

    let product = Product::Bbk;
    let first = load("first", "cache", "nightly")?;
    check_candidate(&first.package, None, &Registry::default(), None)?;
    let package = temp.path().join("first").join(&first.package.signature);
    verify_archive(&package, &first.package)?;
    let second = load("second", "cache", "nightly")?;
    check_candidate(
        &second.package,
        None,
        &Registry::default(),
        Some(&first.package.version),
    )?;
    assert!(load("first", "cache", "nightly").is_err(), "rollback");
    assert!(load("first", "cross-root-cache", "stable").is_err());
    assert!(load("wrong-channel", "wrong-cache", "nightly").is_err());
    assert!(load("expired", "expired-cache", "nightly").is_err());

    let base = launch::software(product)?;
    let saved = launch::data_dir(product, "offline-test")?.join("saved-match");
    fs::write(&saved, b"saved round")?;
    let apply = |name: &str, verified: &VerifiedPackage| {
        let archive = temp.path().join(name).join(&verified.package.signature);
        let archive = bundled::snapshot(
            &base,
            &archive,
            verified.package.bytes,
            &verified.package.sha256,
        )?;
        CompanionInstall {
            product,
            base: &base,
            old: &launch::registry(product)?,
            machine: &machine,
            verified,
            trusted_root: &root,
        }
        .apply(archive, Status::default(), &|_| {})
    };
    assert_eq!(
        apply("first", &first)?.installed.as_deref(),
        Some(first.package.version.as_str())
    );
    let running = install::exclusive(&base)?;
    assert!(
        apply("second", &second).is_err(),
        "running lock must defer activation"
    );
    assert_eq!(
        launch::registry(product)?.active.unwrap().version,
        first.package.version
    );
    drop(running);
    assert_eq!(
        apply("second", &second)?.installed.as_deref(),
        Some(second.package.version.as_str())
    );
    let registry = launch::registry(product)?;
    assert_eq!(
        registry.previous.as_ref().unwrap().version,
        first.package.version
    );
    let active = registry.active.as_ref().unwrap();
    let installed = base.join(&active.directory);
    let entry = launch::verified_nightly_candidate(product, active, &installed, &root)?;
    assert_eq!(entry, installed.join(product.entry()));
    let forged = Release {
        digest: "0".repeat(64),
        ..active.clone()
    };
    assert!(launch::verified_nightly_candidate(product, &forged, &installed, &root).is_err());
    assert!(launch::verified_nightly_candidate(Product::Vigil, active, &installed, &root).is_err());
    let proof = installed
        .join(launch::NIGHTLY_AUTHORIZATION_DIR)
        .join("products.json");
    let original_proof = fs::read(&proof)?;
    fs::write(&proof, b"unsigned inventory")?;
    assert!(launch::verified_nightly_candidate(product, active, &installed, &root).is_err());
    fs::write(proof, original_proof)?;
    let unhealthy = load("unhealthy", "unhealthy-cache", "nightly")?;
    assert!(
        apply("unhealthy", &unhealthy).is_err(),
        "failed health check must preserve current"
    );
    assert_eq!(
        launch::registry(product)?.active.unwrap().version,
        second.package.version
    );
    assert_eq!(
        restore(product, &base, &registry, &second, Status::default())?
            .installed
            .as_deref(),
        Some(first.package.version.as_str())
    );
    assert_eq!(fs::read(saved)?, b"saved round");

    for target in fs::read_dir(temp.path().join("first/targets"))? {
        fs::write(target?.path(), b"changed inventory")?;
    }
    assert!(load("first", "changed-cache", "nightly").is_err());
    fs::write(&package, b"changed archive")?;
    assert!(verify_archive(&package, &first.package).is_err());
    assert!(!temp.path().join("current").exists());
    assert!(!temp.path().join("registry.json").exists());
    Ok(())
}
