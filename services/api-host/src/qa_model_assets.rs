//! Provision pinned model data independently of the verified worker and library pack.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use argos_osint_core::hardware;
use fleetworks_contracts::qa_worker::QaModelTarget;
use fleetworks_contracts::qa_worker::QA_MODEL_PINS;
use reqwest::Client;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufWriter;
use tokio::sync::Mutex;

const BLOCK_BYTES: usize = 1024 * 1024;
const WORKSPACE_DISK_RESERVE: u64 = 512 * 1024 * 1024;
static PROVISIONING: Mutex<()> = Mutex::const_new(());

/// Producer that supplied the verified Assistant model assets.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum QaAssetProducer {
    BundledPack,
    CachedProvisioned,
    DownloadedProvisioned,
    FallbackUnavailable,
}

/// Consistent bundled/staged/loaded/fallback identity surface for Assistant assets.
#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct QaModelIdentity {
    pub target: String,
    pub revision: String,
    pub bundled_digest: Option<String>,
    pub staged_digest: Option<String>,
    pub loaded_digest: Option<String>,
    pub fallback_digest: Option<String>,
    pub actual_producer: QaAssetProducer,
    pub manifest_sha256: String,
    pub file_digests: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelPin {
    repository: String,
    revision: String,
    files: BTreeMap<String, AssetPin>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AssetPin {
    bytes: u64,
    sha256: String,
}

struct StagedAsset(PathBuf);

impl Drop for StagedAsset {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn model_pin(target: QaModelTarget) -> Result<ModelPin> {
    let mut pins: BTreeMap<String, ModelPin> = serde_json::from_str(QA_MODEL_PINS)?;
    let pin = pins
        .remove(target.slug())
        .context("unknown QA model target")?;
    ensure!(
        pin.revision == target.revision(),
        "QA model revision mismatch"
    );
    Ok(pin)
}

fn manifest_digest(target: &str, revision: &str, files: &BTreeMap<String, AssetPin>) -> String {
    let mut digest = Sha256::new();
    digest.update(target.as_bytes());
    digest.update([0]);
    digest.update(revision.as_bytes());
    digest.update([0]);
    for (name, pin) in files {
        digest.update(name.as_bytes());
        digest.update([0]);
        digest.update(pin.bytes.to_le_bytes());
        digest.update(pin.sha256.as_bytes());
        digest.update([0]);
    }
    format!("{:x}", digest.finalize())
}

fn file_digests(files: &BTreeMap<String, AssetPin>) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(name, pin)| (name.clone(), pin.sha256.clone()))
        .collect()
}

/// Trusted generator filenames and SHA-256 digests for verified full packs.
pub(crate) fn expected_files(target: QaModelTarget) -> Result<BTreeMap<String, String>> {
    Ok(file_digests(&model_pin(target)?.files))
}

/// Deterministic pinned manifest identity for a QA model target before activation.
#[allow(dead_code)]
pub(crate) fn pinned_identity(target: QaModelTarget) -> Result<QaModelIdentity> {
    let pin = model_pin(target)?;
    let manifest_sha256 = manifest_digest(target.slug(), &pin.revision, &pin.files);
    Ok(QaModelIdentity {
        target: target.slug().to_owned(),
        revision: pin.revision,
        bundled_digest: Some(manifest_sha256.clone()),
        staged_digest: None,
        loaded_digest: None,
        fallback_digest: None,
        actual_producer: QaAssetProducer::FallbackUnavailable,
        manifest_sha256,
        file_digests: file_digests(&pin.files),
    })
}

/// Inspect bundled and provisioned locations to report the verified Assistant
/// model identity without triggering network downloads.
#[allow(dead_code)]
pub(crate) async fn inspect_identity(
    state_dir: &Path,
    target: QaModelTarget,
    bundled_pack_dir: Option<&Path>,
) -> Result<QaModelIdentity> {
    let pin = model_pin(target)?;
    inspect_pinned_identity(state_dir, target.slug(), &pin, bundled_pack_dir).await
}

async fn inspect_pinned_identity(
    state_dir: &Path,
    model_name: &str,
    pin: &ModelPin,
    bundled_pack_dir: Option<&Path>,
) -> Result<QaModelIdentity> {
    let manifest_sha256 = manifest_digest(model_name, &pin.revision, &pin.files);
    let digests = file_digests(&pin.files);

    if let Some(pack_dir) = bundled_pack_dir {
        if all_verified(pack_dir, &pin.files, false).await {
            return Ok(QaModelIdentity {
                target: model_name.to_owned(),
                revision: pin.revision.clone(),
                bundled_digest: Some(manifest_sha256.clone()),
                staged_digest: None,
                loaded_digest: Some(manifest_sha256.clone()),
                fallback_digest: None,
                actual_producer: QaAssetProducer::BundledPack,
                manifest_sha256,
                file_digests: digests,
            });
        }
    }

    let cached_dir = state_dir.join("qa-model-assets").join(model_name);
    if check_private_dir(state_dir).await.is_ok()
        && check_private_dir(&state_dir.join("qa-model-assets"))
            .await
            .is_ok()
        && check_private_dir(&cached_dir).await.is_ok()
        && all_verified(&cached_dir, &pin.files, true).await
    {
        return Ok(QaModelIdentity {
            target: model_name.to_owned(),
            revision: pin.revision.clone(),
            bundled_digest: None,
            staged_digest: Some(manifest_sha256.clone()),
            loaded_digest: Some(manifest_sha256.clone()),
            fallback_digest: None,
            actual_producer: QaAssetProducer::CachedProvisioned,
            manifest_sha256,
            file_digests: digests,
        });
    }

    Ok(QaModelIdentity {
        target: model_name.to_owned(),
        revision: pin.revision.clone(),
        bundled_digest: None,
        staged_digest: None,
        loaded_digest: None,
        fallback_digest: None,
        actual_producer: QaAssetProducer::FallbackUnavailable,
        manifest_sha256,
        file_digests: digests,
    })
}

async fn all_verified(
    dir: &Path,
    files: &BTreeMap<String, AssetPin>,
    require_private: bool,
) -> bool {
    for (name, asset) in files {
        let path = dir.join(name);
        let ok = if require_private {
            cached(&path, asset).await.unwrap_or(false)
        } else {
            verified_file(&path, asset).await.unwrap_or(false)
        };
        if !ok {
            return false;
        }
    }
    !files.is_empty()
}

/// Return a private directory with the verified files used by this model.
/// Complete cached assets survive retries. Dropping the future removes partial downloads.
/// Notify the caller immediately before the first needed download.
pub(crate) async fn provision(
    state_dir: &Path,
    target: QaModelTarget,
    on_download: impl Fn(),
) -> Result<PathBuf> {
    let (model, _) = provision_with_identity(state_dir, target, on_download).await?;
    Ok(model)
}

/// Provision pinned assets and return both the verified directory and the
/// unified model identity surface recording the actual producer and digests.
pub(crate) async fn provision_with_identity(
    state_dir: &Path,
    target: QaModelTarget,
    on_download: impl Fn(),
) -> Result<(PathBuf, QaModelIdentity)> {
    let pin = model_pin(target)?;
    provision_pinned(state_dir, target.slug(), pin, on_download).await
}

async fn provision_pinned(
    state_dir: &Path,
    model_name: &str,
    pin: ModelPin,
    on_download: impl Fn(),
) -> Result<(PathBuf, QaModelIdentity)> {
    let _permit = PROVISIONING.lock().await;
    check_private_dir(state_dir).await?;
    let cache = state_dir.join("qa-model-assets");
    private_dir(&cache).await?;
    let model = cache.join(model_name);
    private_dir(&model).await?;

    let mut client = None;
    let mut downloaded = false;
    for (name, asset) in &pin.files {
        let destination = model.join(name);
        if cached(&destination, asset).await? {
            continue;
        }
        let disk_path = cache.clone();
        let available =
            tokio::task::spawn_blocking(move || hardware::filesystem_available_bytes(&disk_path))
                .await?;
        ensure!(
            available
                .is_some_and(|bytes| bytes.saturating_sub(WORKSPACE_DISK_RESERVE) >= asset.bytes),
            "QA asset would exceed the available workspace storage budget"
        );
        if client.is_none() {
            client = Some(download_client()?);
            on_download();
        }
        let url = format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            pin.repository, pin.revision, name
        );
        download(
            client.as_ref().context("missing QA asset client")?,
            &url,
            &cache,
            &destination,
            asset,
        )
        .await?;
        downloaded = true;
    }

    let manifest_sha256 = manifest_digest(model_name, &pin.revision, &pin.files);
    let identity = QaModelIdentity {
        target: model_name.to_owned(),
        revision: pin.revision,
        bundled_digest: None,
        staged_digest: Some(manifest_sha256.clone()),
        loaded_digest: Some(manifest_sha256.clone()),
        fallback_digest: None,
        actual_producer: if downloaded {
            QaAssetProducer::DownloadedProvisioned
        } else {
            QaAssetProducer::CachedProvisioned
        },
        manifest_sha256,
        file_digests: file_digests(&pin.files),
    };
    Ok((model, identity))
}

async fn private_dir(path: &Path) -> Result<()> {
    match tokio::fs::DirBuilder::new().mode(0o700).create(path).await {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    check_private_dir(path).await
}

async fn check_private_dir(path: &Path) -> Result<()> {
    let metadata = tokio::fs::symlink_metadata(path).await?;
    ensure!(
        metadata.is_dir() && metadata.uid() == uid() && (metadata.mode() & 0o7777) == 0o700,
        "QA model directory must be owner-private"
    );
    Ok(())
}

fn uid() -> u32 {
    // SAFETY: geteuid has no arguments or memory effects.
    unsafe { libc::geteuid() }
}

async fn verified_file(path: &Path, asset: &AssetPin) -> Result<bool> {
    let file = match tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .await
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let metadata = file.metadata().await?;
    if !metadata.is_file() || metadata.len() != asset.bytes {
        return Ok(false);
    }
    verify_stream_digest(file, asset).await
}

async fn cached(path: &Path, asset: &AssetPin) -> Result<bool> {
    let file = match tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .await
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let metadata = file.metadata().await?;
    ensure!(
        metadata.is_file()
            && metadata.uid() == uid()
            && metadata.nlink() == 1
            && (metadata.mode() & 0o7777) == 0o600,
        "QA model asset must be an owner-private regular file"
    );
    if metadata.len() != asset.bytes {
        return Ok(false);
    }
    verify_stream_digest(file, asset).await
}

async fn verify_stream_digest(file: tokio::fs::File, asset: &AssetPin) -> Result<bool> {
    let mut file = file.take(asset.bytes + 1);
    let mut digest = Sha256::new();
    let mut received = 0;
    let mut buffer = vec![0; BLOCK_BYTES];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        received += read as u64;
        digest.update(&buffer[..read]);
    }
    Ok(received == asset.bytes && format!("{:x}", digest.finalize()) == asset.sha256)
}

fn download_client() -> Result<Client> {
    let redirect = reqwest::redirect::Policy::custom(|attempt| {
        let url = attempt.url();
        if attempt.previous().len() >= 5
            || url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
        {
            attempt.error("QA asset redirect is outside the download policy")
        } else {
            attempt.follow()
        }
    });
    Ok(Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(redirect)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(90))
        .timeout(Duration::from_secs(20 * 60))
        .build()?)
}

async fn download(
    client: &Client,
    url: &str,
    cache: &Path,
    destination: &Path,
    asset: &AssetPin,
) -> Result<()> {
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(reqwest::Error::without_url)?;
    ensure!(
        response
            .content_length()
            .is_none_or(|bytes| bytes == asset.bytes),
        "QA asset size differs from its pin"
    );

    let path = cache.join(format!(".qa-asset-{}", argos_osint_core::store::new_id()));
    let (stage, file) = tokio::task::spawn_blocking(move || {
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        Ok::<_, io::Error>((StagedAsset(path), file))
    })
    .await??;
    let mut output = BufWriter::with_capacity(BLOCK_BYTES, tokio::fs::File::from_std(file));
    let mut digest = Sha256::new();
    let mut received = 0;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        received += chunk.len() as u64;
        ensure!(received <= asset.bytes, "QA asset exceeded its pinned size");
        digest.update(&chunk);
        output.write_all(&chunk).await?;
    }
    ensure!(
        received == asset.bytes && format!("{:x}", digest.finalize()) == asset.sha256,
        "QA asset differs from its pinned contents"
    );
    output.flush().await?;
    output.get_ref().sync_all().await?;
    drop(output);
    tokio::fs::rename(&stage.0, destination).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn synthetic_pin(name: &str, contents: &[u8]) -> ModelPin {
        ModelPin {
            repository: String::new(),
            revision: "rev-test-1".to_owned(),
            files: BTreeMap::from([(
                name.to_owned(),
                AssetPin {
                    bytes: contents.len() as u64,
                    sha256: format!("{:x}", Sha256::digest(contents)),
                },
            )]),
        }
    }

    #[tokio::test]
    async fn cached_files_are_reused_without_reporting_a_download() {
        let state = tempfile::tempdir().unwrap();
        fs::set_permissions(state.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let cache = state.path().join("qa-model-assets");
        let model = cache.join("test-model");
        private_dir(&cache).await.unwrap();
        private_dir(&model).await.unwrap();
        let contents = b"synthetic local model";
        let name = "model.safetensors";
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(model.join(name))
            .unwrap()
            .write_all(contents)
            .unwrap();
        let pin = synthetic_pin(name, contents);
        let expected_manifest = manifest_digest("test-model", &pin.revision, &pin.files);

        let (loaded, identity) = provision_pinned(state.path(), "test-model", pin, || {
            panic!("verified local model requested a download");
        })
        .await
        .unwrap();

        assert_eq!(loaded, model);
        assert_eq!(
            fs::read(loaded.join(name)).unwrap().as_slice(),
            &contents[..]
        );
        assert_eq!(identity.actual_producer, QaAssetProducer::CachedProvisioned);
        assert_eq!(
            identity.loaded_digest.as_deref(),
            Some(expected_manifest.as_str())
        );
        assert_eq!(
            identity.staged_digest.as_deref(),
            Some(expected_manifest.as_str())
        );
        assert_eq!(identity.manifest_sha256, expected_manifest);
    }

    #[tokio::test]
    async fn inspect_identity_distinguishes_bundled_cached_and_unavailable() {
        let state = tempfile::tempdir().unwrap();
        fs::set_permissions(state.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let bundled = tempfile::tempdir().unwrap();
        let contents = b"bundled qa weights";
        let name = "model.safetensors";
        let pin = synthetic_pin(name, contents);
        let expected_manifest = manifest_digest("test-model", &pin.revision, &pin.files);

        // Missing everywhere -> FallbackUnavailable.
        let unavailable =
            inspect_pinned_identity(state.path(), "test-model", &pin, Some(bundled.path()))
                .await
                .unwrap();
        assert_eq!(
            unavailable.actual_producer,
            QaAssetProducer::FallbackUnavailable
        );
        assert!(unavailable.loaded_digest.is_none());

        // Present in bundled pack -> BundledPack.
        fs::write(bundled.path().join(name), contents).unwrap();
        let from_bundled =
            inspect_pinned_identity(state.path(), "test-model", &pin, Some(bundled.path()))
                .await
                .unwrap();
        assert_eq!(from_bundled.actual_producer, QaAssetProducer::BundledPack);
        assert_eq!(
            from_bundled.bundled_digest.as_deref(),
            Some(expected_manifest.as_str())
        );
        assert_eq!(
            from_bundled.loaded_digest.as_deref(),
            Some(expected_manifest.as_str())
        );

        // Corrupt bundled pack, valid private cache -> CachedProvisioned.
        fs::write(bundled.path().join(name), b"corrupt").unwrap();
        let cache = state.path().join("qa-model-assets");
        let model = cache.join("test-model");
        private_dir(&cache).await.unwrap();
        private_dir(&model).await.unwrap();
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(model.join(name))
            .unwrap()
            .write_all(contents)
            .unwrap();
        let from_cache =
            inspect_pinned_identity(state.path(), "test-model", &pin, Some(bundled.path()))
                .await
                .unwrap();
        assert_eq!(
            from_cache.actual_producer,
            QaAssetProducer::CachedProvisioned
        );
        assert_eq!(
            from_cache.staged_digest.as_deref(),
            Some(expected_manifest.as_str())
        );
        assert_eq!(
            from_cache.loaded_digest.as_deref(),
            Some(expected_manifest.as_str())
        );
    }
}
