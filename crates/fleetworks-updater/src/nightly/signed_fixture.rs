use std::path::Path;
use std::process::Command;

use super::*;

#[test]
#[ignore = "requires Python dependencies from scripts/requirements-products.txt"]
fn signed_nightly_feed_checks_candidate_without_activating_it() -> Result<()> {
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

    let (_, first) = load("first", "cache", "nightly")?;
    check_candidate(&first, None, &Registry::default(), None)?;
    let package = temp.path().join("first").join(&first.signature);
    verify_archive(&package, &first)?;
    let (_, second) = load("second", "cache", "nightly")?;
    check_candidate(&second, None, &Registry::default(), Some(&first.version))?;
    assert!(load("first", "cache", "nightly").is_err(), "rollback");
    assert!(load("first", "cross-root-cache", "stable").is_err());
    assert!(load("wrong-channel", "wrong-cache", "nightly").is_err());
    assert!(load("expired", "expired-cache", "nightly").is_err());

    for target in fs::read_dir(temp.path().join("first/targets"))? {
        fs::write(target?.path(), b"changed inventory")?;
    }
    assert!(load("first", "changed-cache", "nightly").is_err());
    fs::write(&package, b"changed archive")?;
    assert!(verify_archive(&package, &first).is_err());
    assert!(!temp.path().join("current").exists());
    assert!(!temp.path().join("registry.json").exists());
    Ok(())
}
