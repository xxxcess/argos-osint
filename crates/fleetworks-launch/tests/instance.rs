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
    let request = intent.clone();
    let launch = std::thread::spawn(move || launch::launch(request));
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert!(
        !launch.is_finished(),
        "listener acknowledged before polling"
    );
    let received = (0..100).find_map(|_| {
        std::thread::sleep(std::time::Duration::from_millis(10));
        window.poll()
    });
    assert_eq!(
        received.expect("first intent").request_id,
        intent.request_id
    );
    launch.join().unwrap()?;
    launch::launch(intent.clone())?;
    let denied = Intent::new(product, "isolated", Action::Open, None)?;
    let sender = std::thread::spawn(move || launch::launch(denied));
    for _ in 0..100 {
        if sender.is_finished() {
            break;
        }
        assert!(window.poll_if(|_| false).is_none());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(sender.join().unwrap().is_err());
    assert!(window.poll().is_none());
    let chooser = tempfile::tempdir()?;
    assert!(launch::set_install_root(chooser.path()).is_err());
    drop(window);
    let before = launch::data_dir(product, "isolated")?;
    let guard = launch::settings_lock(false)?;
    assert!(launch::set_install_root(chooser.path()).is_err());
    drop(guard);
    launch::set_install_root(chooser.path())?;
    assert_eq!(
        launch::software(product)?,
        chooser.path().canonicalize()?.join("Fleetworks/bbk")
    );
    assert_eq!(launch::data_dir(product, "isolated")?, before);
    let occupied = tempfile::tempdir()?;
    std::fs::create_dir(occupied.path().join("Fleetworks"))?;
    assert!(launch::set_install_root(occupied.path()).is_err());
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
