//! Run beside Venture in a staging tree, never ship this build probe.
use anyhow::{ensure, Context, Result};
use fleetworks_launch::{self as launch, Product};
use fleetworks_updater::{bundled, channel, operate, Operation};
use std::{env, fs};

fn main() -> Result<()> {
    ensure!(bundled(), "Requires the embedded Nightly inventory");
    let temp = tempfile::tempdir()?;
    let home = temp.path().canonicalize()?;
    // This standalone process is single-threaded. Do this at startup before
    // loading any application state or spawning either health check.
    env::set_var("HOME", &home);
    env::set_var("XDG_DATA_HOME", home.join("data"));
    env::set_var("XDG_CONFIG_HOME", home.join("config"));
    for path in [
        dirs::home_dir(),
        dirs::data_dir(),
        dirs::data_local_dir(),
        dirs::config_dir(),
    ] {
        ensure!(
            path.is_some_and(|p| p.starts_with(&home)),
            "Unsafe probe location"
        );
    }
    ensure!(channel()? == "nightly", "Unexpected channel");
    let version = option_env!("FLEETWORKS_PACK_VERSION").context("Missing Nightly version")?;
    for product in [Product::Bbk, Product::Vigil] {
        let base = launch::software(product)?.canonicalize()?;
        ensure!(
            base.starts_with(&home) && !launch::installed(product),
            "Not an isolated install"
        );
        let status = operate(product, Operation::Refresh, |_| {})?;
        ensure!(
            status.available.as_deref() == Some(version) && status.download_bytes == 0,
            "Missing offline product"
        );
        let mut missing = None;
        for operation in [Operation::Install, Operation::Repair] {
            let status = operate(product, operation, |_| {})?;
            ensure!(
                status.installed.as_deref() == Some(version) && launch::installed(product),
                "Installation failed"
            );
            let release = launch::registry(product)?.active.context("No active app")?;
            let exe = launch::verified_entry(product, &release)?;
            ensure!(
                exe.starts_with(&base)
                    && base.join("current").join(product.entry()).canonicalize()? == exe,
                "Invalid installation selector"
            );
            if operation == Operation::Install {
                fs::remove_file(&exe)?;
                ensure!(
                    launch::verified_entry(product, &release).is_err(),
                    "Damaged install accepted"
                );
                missing = Some(release.directory);
            } else {
                ensure!(
                    missing.as_ref() != Some(&release.directory),
                    "Repair reused damaged release"
                );
            }
        }
        operate(product, Operation::Uninstall, |_| {})?;
        ensure!(
            !launch::installed(product) && !base.join("current").is_symlink(),
            "Uninstall failed"
        );
        println!(
            "Verified offline install, health, repair and removal for {} {version}",
            product.name()
        );
    }
    Ok(())
}
