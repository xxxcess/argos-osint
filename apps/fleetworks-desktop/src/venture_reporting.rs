//! Opt-in, write-only installation reporting. Never use the workstation gateway identity.
use std::fs;
use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{ensure, Context, Result};
use fleetworks_launch::{self as launch, Product};
use fleetworks_workstation::native::keychain::{
    KeychainError, KeychainItem, KeychainStore, SecretToken, SystemKeychain,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::runtime::{Builder, Handle};
use tokio::task::{spawn_blocking, JoinHandle};

const POLL: Duration = Duration::from_secs(60);
const HEARTBEAT: Duration = Duration::from_secs(600);

#[derive(Serialize, PartialEq, Eq)]
struct Package {
    state: &'static str,
    version: Option<String>,
}

#[derive(Serialize, PartialEq, Eq)]
struct Report {
    platform: &'static str,
    core: Option<&'static str>,
    bbk: Package,
    vigil: Package,
}

fn platform() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Ok("0"),
        ("macos", "x86_64") => Ok("1"),
        ("linux", "x86_64") => Ok("2"),
        _ => anyhow::bail!("Unsupported dashboard target"),
    }
}

fn package(active: Option<String>, authorized: bool) -> Package {
    match (active, authorized) {
        (Some(version), true) => Package {
            state: "Installed",
            version: Some(version),
        },
        (None, false) => Package {
            state: "Not installed",
            version: None,
        },
        _ => Package {
            state: "Unknown",
            version: None,
        },
    }
}

fn companion(product: Product) -> Package {
    let Ok(registry) = launch::registry(product) else {
        return package(None, true);
    };
    let active = registry.active.map(|release| release.version);
    let installed = launch::installed(product);
    // A concurrent activation must not associate a new install with an old version.
    match launch::registry(product) {
        Ok(next) if next.active.as_ref().map(|release| &release.version) == active.as_ref() => {
            package(active, installed)
        }
        _ => package(None, true),
    }
}

fn snapshot() -> Result<Report> {
    let _settings = launch::settings_lock(false)?;
    Ok(Report {
        platform: platform()?,
        core: option_env!("FLEETWORKS_PACK_VERSION"),
        bbk: companion(Product::Bbk),
        vigil: companion(Product::Vigil),
    })
}

fn validate(origin: &str) -> Result<()> {
    let url = url::Url::parse(origin).context("Invalid receiver")?;
    ensure!(
        url.scheme() == "https"
            && url.domain().is_some_and(|s| s.ends_with(".chatgpt.site"))
            && url.port().is_none()
            && url.origin().ascii_serialization() == origin,
        "Use the exact HTTPS receiver origin from the private dashboard"
    );
    Ok(())
}

fn marker() -> Result<PathBuf> {
    Ok(launch::suite_config()?.join("release-dashboard.json"))
}

fn configured() -> Result<String> {
    let origin: String = serde_json::from_reader(fs::File::open(marker()?)?.take(512))?;
    validate(&origin)?;
    Ok(origin)
}

fn item(origin: &str) -> KeychainItem {
    KeychainItem::for_credential("venture-install-report", origin, "device-v1")
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .build()?)
}

fn valid_code(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub(crate) fn pair(origin: &str) -> Result<()> {
    validate(origin)?;
    let path = marker()?;
    ensure!(
        !path.try_exists()?,
        "Disconnect the current dashboard first"
    );
    ensure!(
        !std::io::stdin().is_terminal(),
        "Pipe the one-use code from the clipboard"
    );
    let mut input = String::new();
    std::io::stdin().take(128).read_to_string(&mut input)?;
    let code = input.trim();
    ensure!(valid_code(code), "Invalid pairing code");
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("Device credential unavailable"))?;
    let token = SecretToken::new(format!("{:x}", Sha256::digest(bytes)))?;
    let digest = format!("{:x}", Sha256::digest(token.expose_secret().as_bytes()));
    let report = snapshot()?;
    let runtime = Builder::new_current_thread().enable_all().build()?;
    let status = runtime.block_on(async {
        Ok::<_, anyhow::Error>(
            client()?
                .post(format!("{origin}/api/pair"))
                .bearer_auth(code)
                .json(&serde_json::json!({"digest": digest, "report": report}))
                .send()
                .await
                .context("Pairing request failed")?
                .status(),
        )
    })?;
    ensure!(
        status == reqwest::StatusCode::NO_CONTENT,
        "Pairing failed. Check the receiver and generate a fresh code"
    );
    let key = item(origin);
    SystemKeychain
        .set(&key, &token)
        .context("Revoke this device in the dashboard and retry with an unlocked keychain")?;
    if let Err(error) = launch::atomic_json(&path, &origin) {
        let _ = SystemKeychain.delete(&key);
        return Err(error);
    }
    println!("Installation reporting enabled. Restart Venture to begin background updates.");
    Ok(())
}

pub(crate) fn disconnect() -> Result<()> {
    let origin = configured()?;
    fs::remove_file(marker()?)?;
    match SystemKeychain.delete(&item(&origin)) {
        Ok(()) | Err(KeychainError::Missing) => {}
        Err(error) => {
            return Err(error).context("Reporting stopped. Revoke this device in the dashboard")
        }
    }
    println!("Reporting stopped. Revoke the device in the dashboard to delete its record.");
    Ok(())
}

pub(crate) struct Reporter(JoinHandle<()>);

impl Drop for Reporter {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) fn start(handle: &Handle) -> Reporter {
    Reporter(handle.spawn(async {
        if let Ok(Ok(origin)) = spawn_blocking(configured).await {
            let _ = background(origin).await;
        }
    }))
}

async fn background(origin: String) -> Result<()> {
    let client = client()?;
    let key = item(&origin);
    let token = spawn_blocking(move || SystemKeychain.get(&key)).await??;
    let mut last = None;
    let mut sent = Instant::now();
    loop {
        let result =
            spawn_blocking(|| Ok::<_, anyhow::Error>((configured()?, snapshot()))).await??;
        if result.0 != origin {
            break;
        }
        if let Ok(report) = result.1 {
            if last.as_ref() != Some(&report) || sent.elapsed() >= HEARTBEAT {
                let reply = client
                    .post(format!("{origin}/api/report"))
                    .bearer_auth(token.expose_secret())
                    .json(&report)
                    .send()
                    .await;
                if let Ok(response) = reply {
                    match response.status() {
                        reqwest::StatusCode::NO_CONTENT => {
                            sent = Instant::now();
                            last = Some(report);
                        }
                        reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN => break,
                        _ => {}
                    }
                }
            }
        }
        tokio::time::sleep(POLL).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receiver_is_a_bare_https_site() {
        assert!(validate("https://receiver.demo.chatgpt.site").is_ok());
        for bad in [
            "http://receiver.chatgpt.site",
            "https://receiver.chatgpt.site.evil.org",
            "https://user@receiver.chatgpt.site",
            "https://receiver.chatgpt.site/path",
            "https://receiver.chatgpt.site:9000",
        ] {
            assert!(validate(bad).is_err());
        }
        assert!(valid_code(&"a".repeat(64)));
        assert!(!valid_code(&"0".repeat(63)));
    }

    #[test]
    fn only_authorized_active_versions_leave_the_device() {
        let report = Report {
            platform: "0",
            core: Some("1.2.3"),
            bbk: package(Some("1.0.0".into()), true),
            vigil: package(Some("2.0.0".into()), false),
        };
        assert_eq!(
            serde_json::to_value(report).unwrap(),
            serde_json::json!({
                "platform":"0", "core":"1.2.3",
                "bbk":{"state":"Installed","version":"1.0.0"},
                "vigil":{"state":"Unknown","version":null}
            })
        );
        assert_eq!(package(None, false).state, "Not installed");
        assert_eq!(package(None, true).state, "Unknown");
    }
}
