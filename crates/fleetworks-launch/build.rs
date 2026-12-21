use std::{env, path::Path};

fn main() {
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
