use fleetworks_launch::{self as launch, Action, Instance, Intent, Product};
use std::process::Command;

#[test]
fn private_instance() -> anyhow::Result<()> {
    if std::env::var_os("FLEETWORKS_INSTANCE_TEST").is_none() {
        let dir = tempfile::tempdir()?;
        let status = Command::new(std::env::current_exe()?)
            .env("HOME", dir.path())
            .env("XDG_DATA_HOME", dir.path())
            .env("XDG_CONFIG_HOME", dir.path())
            .env("FLEETWORKS_INSTANCE_TEST", "1")
            .status()?;
        assert!(status.success());
        return Ok(());
    }
    let product = Product::Bbk;
    let window = Instance::listen(product, "isolated")?;
    assert!(Instance::listen(product, "isolated").is_err());
    let intent = Intent::new(product, "isolated", Action::Studio, None)?;
    launch::launch(intent.clone())?;
    launch::launch(intent.clone())?;
    assert_eq!(
        window.poll().expect("first intent").request_id,
        intent.request_id
    );
    assert!(window.poll().is_none());
    drop(window);
    let _reopened = Instance::listen(product, "isolated")?;
    let switches = serde_json::json!({"labels":true});
    launch::save_preferences(product, "isolated", &switches)?;
    assert_eq!(launch::preferences(product, "isolated")?, switches);
    assert_eq!(
        launch::preferences(Product::Vigil, "isolated")?,
        serde_json::json!({})
    );
    Ok(())
}
