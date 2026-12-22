use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn main() {
    if env::var_os("CARGO_FEATURE_NIGHTLY_AUTHORIZATION").is_some() {
        let trust = Path::new("../fleetworks-updater/trust");
        println!("cargo:rerun-if-changed={}", trust.display());
        let root = trust.join("nightly.root.json");
        let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
        let contents = if root.exists() {
            fs::read(root).expect("Unreadable pinned Nightly root")
        } else {
            Vec::new()
        };
        fs::write(output.join("nightly.root.json"), contents).expect("Cannot embed Nightly root");
    }
    println!("cargo:rustc-check-cfg=cfg(bundled_catalog)");
    println!("cargo:rerun-if-env-changed=FLEETWORKS_BUNDLED_CATALOG");
    println!("cargo:rerun-if-env-changed=FLEETWORKS_CHANNEL");
    let Some(file) = env::var_os("FLEETWORKS_BUNDLED_CATALOG") else {
        return;
    };
    assert_eq!(
        env::var("FLEETWORKS_CHANNEL").as_deref(),
        Ok("nightly"),
        "Bundled companions require the Nightly channel"
    );
    let path = Path::new(&file);
    assert!(
        path.is_absolute() && path.is_file(),
        "Invalid companion catalog path"
    );
    assert!(
        (1..=1_048_576).contains(&path.metadata().unwrap().len()),
        "Invalid companion catalog size"
    );
    println!("cargo:rerun-if-changed={}", path.display());
    println!("cargo:rustc-cfg=bundled_catalog");
}
