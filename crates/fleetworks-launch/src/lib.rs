//! Per-user launch protocol. IPC transports references, never evidence or credentials.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

mod bundled;
mod ipc;
mod location;
#[cfg(feature = "nightly-authorization")]
mod nightly;
pub use bundled::BUNDLED_CATALOG;
pub use ipc::{
    bridge_socket, launch, report_training_decision, Activity, ActivityHint, ActivityOperation,
    Instance,
};
pub use location::{install_root, set_install_root, settings_lock, software, suite_config};
#[cfg(feature = "nightly-authorization")]
pub use nightly::{
    nightly_activation_supported, nightly_revision, nightly_root, NIGHTLY_AUTHORIZATION_DIR,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Product {
    Venture,
    Bbk,
    Vigil,
}

impl Product {
    pub fn name(self) -> &'static str {
        match self {
            Self::Venture => "venture",
            Self::Bbk => "bbk",
            Self::Vigil => "vigil",
        }
    }
    pub fn executable(self) -> &'static str {
        match self {
            Self::Venture => "fleetworks-desktop",
            Self::Bbk => "fleetworks-bbk",
            Self::Vigil => "fleetworks-vigil",
        }
    }
    pub fn entry(self) -> PathBuf {
        if cfg!(target_os = "macos") {
            let app = match self {
                Self::Venture => "Venture",
                Self::Bbk => "BBK",
                Self::Vigil => "Vigil",
            };
            PathBuf::from(format!("{app}.app/Contents/MacOS/{}", self.executable()))
        } else {
            Path::new("bin").join(self.executable())
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Open,
    Home,
    Workstation,
    OpenBbk,
    OpenVigil,
    Studio,
    Review,
    /// Open the current live BBK head, never a recorded revision.
    Resume,
    Settings,
    Assistant,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub protocol: u16,
    pub product: Product,
    pub workspace: String,
    pub action: Action,
    pub record: Option<String>,
    pub request_id: String,
    pub return_to: Product,
    issued: u64,
}

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}
fn identifier(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

impl Intent {
    pub fn new(
        product: Product,
        workspace: &str,
        action: Action,
        record: Option<String>,
    ) -> Result<Self> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("Cannot create request ID"))?;
        let id = u128::from_be_bytes(bytes);
        let intent = Self {
            protocol: 1,
            product,
            workspace: workspace.into(),
            action,
            record,
            request_id: format!("{id:032x}"),
            return_to: Product::Venture,
            issued: now()?,
        };
        intent.validate(product, workspace)?;
        Ok(intent)
    }
    pub fn returning_to(mut self, product: Product) -> Self {
        self.return_to = product;
        self
    }
    pub fn validate(&self, product: Product, workspace: &str) -> Result<()> {
        ensure!(
            self.protocol == 1
                && self.product == product
                && self.workspace == workspace
                && identifier(workspace),
            "Wrong launch destination or protocol"
        );
        ensure!(
            self.request_id.len() == 32 && self.request_id.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid request ID"
        );
        let time = now()?;
        ensure!(
            self.issued <= time && time - self.issued <= 30,
            "Expired launch request"
        );
        if let Some(record) = &self.record {
            ensure!(
                record.len() <= 256 && record.split(':').all(identifier),
                "Invalid record reference"
            );
        }
        let ok = match self.action {
            Action::Open => self.record.is_none(),
            Action::Home | Action::Workstation | Action::OpenBbk | Action::OpenVigil => {
                product == Product::Venture && self.record.is_none()
            }
            Action::Studio => {
                product != Product::Venture
                    || self
                        .record
                        .as_deref()
                        .and_then(|id| id.parse::<u64>().ok())
                        .is_some_and(|id| id > 0)
            }
            Action::Review => product != Product::Venture && self.record.is_some(),
            Action::Resume => {
                product == Product::Bbk
                    && self.record.is_some()
                    && self.return_to == Product::Venture
            }
            Action::Settings => product == Product::Venture,
            Action::Assistant => product == Product::Venture && self.record.is_some(),
        };
        ensure!(ok, "Action not supported by this product");
        Ok(())
    }
}

pub fn private_dir(path: PathBuf) -> Result<PathBuf> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&path)?;
    let m = path.symlink_metadata()?;
    // SAFETY: geteuid takes no arguments and has no preconditions.
    ensure!(
        m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0,
        "Expected private application directory"
    );
    Ok(path)
}
fn root() -> Result<PathBuf> {
    Ok(dirs::data_local_dir()
        .context("Missing application data directory")?
        .join("Fleetworks"))
}
pub fn data_dir(product: Product, workspace: &str) -> Result<PathBuf> {
    ensure!(identifier(workspace), "Invalid workspace");
    private_dir(root()?.join(product.name()).join(workspace))
}
fn config(product: Product, workspace: &str) -> Result<PathBuf> {
    ensure!(identifier(workspace), "Invalid workspace");
    Ok(private_dir(
        dirs::config_dir()
            .context("Missing configuration directory")?
            .join("Fleetworks")
            .join(product.name())
            .join(workspace),
    )?
    .join("preferences.json"))
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preferences {
    version: u16,
    product: Product,
    workspace: String,
    values: Value,
}
pub fn preferences(product: Product, workspace: &str) -> Result<Value> {
    let path = config(product, workspace)?;
    if !path.try_exists()? {
        return Ok(serde_json::json!({}));
    }
    let prefs: Preferences = serde_json::from_reader(File::open(path)?.take(1_048_577))?;
    ensure!(
        prefs.version == 1
            && prefs.product == product
            && prefs.workspace == workspace
            && prefs.values.is_object(),
        "Incompatible preferences"
    );
    Ok(prefs.values)
}
pub fn save_preferences(product: Product, workspace: &str, value: &Value) -> Result<()> {
    ensure!(value.is_object(), "Expected a settings object");
    let prefs = Preferences {
        version: 1,
        product,
        workspace: workspace.into(),
        values: value.clone(),
    };
    atomic_json(&config(product, workspace)?, &prefs)
}
pub fn atomic_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path.parent().context("Invalid destination")?;
    let bytes = serde_json::to_vec(value)?;
    ensure!(bytes.len() <= 1_048_576, "Record too large");
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    pub directory: String,
    pub digest: String,
    pub schema: u32,
    pub archive: String,
    pub target: String,
}
#[derive(Default, Serialize, Deserialize)]
pub struct Registry {
    pub active: Option<Release>,
    pub previous: Option<Release>,
    pub highest_schema: u32,
}
pub fn registry(product: Product) -> Result<Registry> {
    // Read one snapshot of the atomic selector. Never mix versions if an
    // installer switches the symlink while this window is refreshing.
    let base = software(product)?;
    let selector = base.join("current");
    let selected = match selector.read_link() {
        Ok(dir) => {
            let name = dir
                .file_name()
                .and_then(|s| s.to_str())
                .context("Invalid version path")?;
            ensure!(
                dir.parent() == Some(base.as_path())
                    && name.starts_with("release-")
                    && identifier(name),
                "Invalid version selector"
            );
            Some(dir)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let file = selected.as_ref().unwrap_or(&base).join("registry.json");
    if selected.is_none() && !file.try_exists()? {
        return Ok(Registry::default());
    }
    let registry: Registry = serde_json::from_reader(File::open(file)?.take(65536))?;
    ensure!(
        registry.active.as_ref().map(|r| base.join(&r.directory)) == selected,
        "Inconsistent install receipt"
    );
    Ok(registry)
}
pub fn file_digest(path: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    std::io::copy(&mut File::open(path)?, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}
pub fn installed(product: Product) -> bool {
    registry(product).is_ok_and(|registry| {
        registry.active.is_some_and(|release| {
            release_path(product, &release)
                .and_then(|base| authorize(product, &release, &base))
                .is_ok()
        })
    }) || development(product).is_some()
}
fn development(product: Product) -> Option<PathBuf> {
    if option_env!("FLEETWORKS_CHANNEL") == Some("nightly")
        || !cfg!(debug_assertions)
        || product == Product::Venture
    {
        return None;
    }
    let path = std::env::current_exe()
        .ok()?
        .with_file_name(product.executable());
    path.is_file().then_some(path)
}
pub fn verified_entry(product: Product, release: &Release) -> Result<PathBuf> {
    let base = release_path(product, release)?;
    let platform_pin = authorize(product, release, &base)?;
    verify_entry_path(product, release, &base, platform_pin)
}

fn release_path(product: Product, release: &Release) -> Result<PathBuf> {
    ensure!(identifier(&release.directory), "Invalid installed identity");
    Ok(software(product)?.canonicalize()?.join(&release.directory))
}

enum PlatformPin {
    BundledNightly,
    Signed,
}

fn authorize(product: Product, release: &Release, base: &Path) -> Result<PlatformPin> {
    if option_env!("FLEETWORKS_CHANNEL") != Some("nightly") {
        return Ok(PlatformPin::Signed);
    }
    if BUNDLED_CATALOG.is_some() && bundled::authenticate(product, release).is_ok() {
        return Ok(PlatformPin::BundledNightly);
    }
    #[cfg(feature = "nightly-authorization")]
    {
        nightly::verify_nightly_authorization(
            &base.join(NIGHTLY_AUTHORIZATION_DIR),
            product,
            release,
            nightly_root(),
        )?;
        Ok(PlatformPin::Signed)
    }
    #[cfg(not(feature = "nightly-authorization"))]
    {
        let _ = base;
        anyhow::bail!("This Nightly has no signed companion launch authority")
    }
}

/// Verifies a candidate already admitted by a fresh Nightly catalog, before
/// activation. `trusted_root` must be the trusted channel root, never package data.
#[cfg(feature = "nightly-authorization")]
pub fn verified_nightly_candidate(
    product: Product,
    release: &Release,
    stage: &Path,
    trusted_root: &[u8],
) -> Result<PathBuf> {
    nightly::verify_nightly_authorization(
        &stage.join(NIGHTLY_AUTHORIZATION_DIR),
        product,
        release,
        trusted_root,
    )?;
    let entry = verify_entry_path(product, release, stage, PlatformPin::Signed)?;
    #[cfg(target_os = "macos")]
    ensure!(
        std::process::Command::new("/usr/sbin/spctl")
            .args(["--assess", "--type", "execute"])
            .arg(entry.ancestors().nth(3).context("Invalid bundle")?)
            .output()?
            .status
            .success(),
        "macOS did not approve this signed Nightly companion"
    );
    Ok(entry)
}

#[cfg(any(feature = "nightly-authorization", target_os = "macos"))]
fn valid_team_id(team: &str) -> bool {
    team.len() == 10 && team.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn verify_entry_path(
    product: Product,
    release: &Release,
    base: &Path,
    platform_pin: PlatformPin,
) -> Result<PathBuf> {
    let path = base.join(product.entry());
    ensure!(
        path.canonicalize()? == path && file_digest(&path)? == release.digest,
        "Invalid package. Repair required"
    );
    #[cfg(target_os = "macos")]
    {
        let requirement = if matches!(platform_pin, PlatformPin::BundledNightly) {
            // Ad hoc signatures are only accepted after the executable and
            // archive match the pins compiled into this exact Nightly.
            format!("identifier \"com.fleetworks.{}\"", product.name())
        } else {
            let team = option_env!("FLEETWORKS_TEAM_ID").context("No pinned developer team")?;
            ensure!(valid_team_id(team), "Invalid team ID");
            let developer_id = if option_env!("FLEETWORKS_CHANNEL") == Some("nightly") {
                " and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"
            } else {
                ""
            };
            format!("anchor apple generic and identifier \"com.fleetworks.{}\" and certificate leaf[subject.OU] = \"{team}\"{developer_id}", product.name())
        };
        let bundle = path.ancestors().nth(3).context("Invalid bundle")?;
        ensure!(
            std::process::Command::new("/usr/bin/codesign")
                .args(["--verify", "--strict", "--deep"])
                .arg(format!("-R={requirement}"))
                .arg(bundle)
                .status()?
                .success(),
            "Invalid bundle identity"
        );
    }
    #[cfg(not(target_os = "macos"))]
    let _ = platform_pin;
    Ok(path)
}

/// Reports an existing window without opening it or sending an intent.
pub fn running(product: Product, workspace: &str) -> bool {
    let Ok(path) = data_dir(product, workspace) else {
        return false;
    };
    let Ok(lock) = File::open(path.join("instance.lock")) else {
        return false;
    };
    matches!(
        lock.try_lock_shared(),
        Err(std::fs::TryLockError::WouldBlock)
    )
}

#[cfg(test)]
mod tests {
    use super::{Action, Intent, Product};

    #[test]
    fn suite_navigation_accepts_only_recordless_venture_intents() -> anyhow::Result<()> {
        for (action, source) in [
            (Action::Home, Product::Bbk),
            (Action::Workstation, Product::Vigil),
            (Action::OpenBbk, Product::Vigil),
            (Action::OpenVigil, Product::Bbk),
        ] {
            let intent = Intent::new(Product::Venture, "work", action, None)?.returning_to(source);
            let received: Intent = serde_json::from_slice(&serde_json::to_vec(&intent)?)?;
            assert_eq!(received.action, action);
            received.validate(Product::Venture, "work")?;
            assert!(received.validate(Product::Venture, "other").is_err());
            assert!(Intent::new(Product::Venture, "work", action, Some("21".into())).is_err());
            assert!(Intent::new(Product::Vigil, "work", action, None).is_err());
        }
        Ok(())
    }

    #[test]
    fn venture_studio_requires_a_positive_observation_id() -> anyhow::Result<()> {
        let intent = Intent::new(Product::Venture, "work", Action::Studio, Some("21".into()))?
            .returning_to(Product::Vigil);
        intent.validate(Product::Venture, "work")?;
        assert!(intent.validate(Product::Venture, "other").is_err());
        for id in [None, Some("0"), Some("job-1"), Some("18446744073709551616")] {
            assert!(Intent::new(
                Product::Venture,
                "work",
                Action::Studio,
                id.map(String::from)
            )
            .is_err());
        }
        Ok(())
    }

    #[test]
    fn resume_requires_a_bbk_record_in_the_same_workspace() -> anyhow::Result<()> {
        let resume = Intent::new(Product::Bbk, "work", Action::Resume, Some("game-1".into()))?;
        let wire = serde_json::to_vec(&resume)?;
        let received: Intent = serde_json::from_slice(&wire)?;
        assert_eq!(received.action, Action::Resume);
        received.validate(Product::Bbk, "work")?;
        assert!(received.validate(Product::Bbk, "other").is_err());
        assert!(Intent::new(Product::Bbk, "work", Action::Resume, None).is_err());
        for product in [Product::Vigil, Product::Venture] {
            assert!(Intent::new(product, "work", Action::Resume, Some("game-1".into())).is_err());
        }
        Ok(())
    }

    #[test]
    fn rejects_stale_wrong_scope_and_arbitrary_paths() -> anyhow::Result<()> {
        let mut intent = Intent::new(
            Product::Bbk,
            "local",
            Action::Review,
            Some("bbk:0123".into()),
        )?;
        assert!(intent.validate(Product::Bbk, "other").is_err());
        assert!(intent.validate(Product::Vigil, "local").is_err());
        intent.protocol = 2;
        assert!(intent.validate(Product::Bbk, "local").is_err());
        intent.protocol = 1;
        intent.issued -= 31;
        assert!(intent.validate(Product::Bbk, "local").is_err());
        assert!(Intent::new(Product::Bbk, "local", Action::Assistant, Some("id".into())).is_err());
        assert!(Intent::new(
            Product::Bbk,
            "local",
            Action::Review,
            Some("../path".into())
        )
        .is_err());
        assert!(Intent::new(Product::Bbk, "..", Action::Open, None).is_err());
        Ok(())
    }
}
