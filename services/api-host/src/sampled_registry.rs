//! Operator-selected Dataset Studio policy. Read only once during Embedded startup.
//! The state root has already passed private ownership and permission checks.
use std::fs;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use anyhow::ensure;
use anyhow::Result;
use argos_osint_core::analysis::deep_sets::{DeepSetsPolicy, MAX_ARTIFACT_BYTES};
use fleetworks_contracts::analysis::ModelActivation;
use fleetworks_contracts::analysis::ModelActivationStatus;
use fleetworks_contracts::analysis::ModelRejection;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const BUNDLED: &[u8] = include_bytes!("../models/analysis-sampled.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    schema: u8,
    active: String,
    previous: String,
}

fn valid_id(id: &str) -> bool {
    id == "bundled"
        || (id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

fn read_regular(path: &Path, uid: u32, limit: usize) -> Result<Vec<u8>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == uid && meta.mode() & 0o077 == 0 && meta.nlink() == 1,
        "expected a private sampled policy file"
    );
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "oversized sampled policy file");
    Ok(bytes)
}

fn selected(root: &Path, requested: &mut Option<String>) -> Result<Option<Vec<u8>>> {
    let uid = fs::metadata(root)?.uid();
    let mut dir = root.to_owned();
    for part in ["models", "sampled"] {
        dir.push(part);
        let meta = match dir.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        ensure!(
            meta.is_dir() && meta.uid() == uid && meta.mode() & 0o022 == 0,
            "unsafe sampled policy directory"
        );
    }
    let pointer = dir.join("registry.json");
    if matches!(pointer.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(None);
    }
    let registry: Registry = serde_json::from_slice(&read_regular(&pointer, uid, 1024)?)?;
    ensure!(
        registry.schema == 1 && valid_id(&registry.active) && valid_id(&registry.previous),
        "invalid sampled policy registry"
    );
    if registry.active == "bundled" {
        return Ok(None);
    }
    *requested = Some(registry.active.clone());
    let path = dir.join(format!("{}.json", registry.active));
    let bytes = read_regular(&path, uid, MAX_ARTIFACT_BYTES)?;
    ensure!(
        format!("{:x}", Sha256::digest(&bytes)) == registry.active,
        "sampled policy digest mismatch"
    );
    Ok(Some(bytes))
}

/// Recheck qualification and parity independently of the CLI. Record the
/// request and loaded artifact even when activation recovers to bundled weights.
pub(super) fn activate(policy: &mut DeepSetsPolicy, root: &Path) -> Result<()> {
    let mut activation = ModelActivation::new(ModelActivationStatus::BundledDefault);
    let bundled_digest = format!("{:x}", Sha256::digest(BUNDLED));
    let installed = selected(root, &mut activation.requested).and_then(|candidate| {
        candidate
            .map(|bytes| policy.install_sampled(&bytes))
            .transpose()
    });
    match installed {
        Ok(Some(())) => {
            activation.status = ModelActivationStatus::Loaded;
            policy.record_sampled_activation(activation);
            return Ok(());
        }
        Ok(None) => activation.requested = Some(bundled_digest.clone()),
        Err(error) => {
            activation.status = ModelActivationStatus::BundledRecovery;
            activation.rejected.clone_from(&activation.requested);
            activation.rejection = Some(if activation.rejected.is_some() {
                ModelRejection::RequestedArtifact
            } else {
                ModelRejection::Registry
            });
            tracing::warn!(
                %error,
                requested = ?activation.requested,
                rejection = ?activation.rejection,
                "Rejected local sampled policy; trying bundled weights"
            );
        }
    }
    let result = policy.install_sampled(BUNDLED);
    if result.is_err() {
        activation.status = ModelActivationStatus::Unavailable;
        if activation.rejection.is_none() {
            activation.rejected = Some(bundled_digest);
            activation.rejection = Some(ModelRejection::BundledArtifact);
        }
    }
    policy.record_sampled_activation(activation);
    result
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{symlink, PermissionsExt};

    use super::*;

    fn write(path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[test]
    fn loads_exact_version_and_recovers_from_corruption_or_failed_qualification() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut policy =
            DeepSetsPolicy::from_json(include_bytes!("../models/analysis-deep-sets.json")).unwrap();
        let bundled = format!("{:x}", Sha256::digest(BUNDLED));
        activate(&mut policy, root).unwrap();
        let activation = policy.sampled_activation();
        assert_eq!(activation.status, ModelActivationStatus::BundledDefault);
        assert_eq!(activation.requested.as_deref(), Some(bundled.as_str()));
        let bundled_identity = activation.loaded.clone().unwrap();
        assert!(bundled_identity.ends_with(&bundled));
        let dir = root.join("models/sampled");
        fs::create_dir_all(&dir).unwrap();
        let pointer = dir.join("registry.json");
        let select = |id: &str| {
            let record = serde_json::json!({"schema":1, "active":id, "previous":"bundled"});
            write(&pointer, record.to_string().as_bytes());
        };
        let candidate = include_bytes!(
            "../../../tools/dataset-scenarios/checkpoints/sampled-v2/candidate.json"
        )
        .as_slice();
        let id = format!("{:x}", Sha256::digest(candidate));
        let file = dir.join(format!("{id}.json"));
        write(&file, candidate);
        select(&id);
        assert_ne!(id, bundled);
        activate(&mut policy, root).unwrap();
        let activation = policy.sampled_activation();
        assert_eq!(activation.status, ModelActivationStatus::Loaded);
        assert_eq!(activation.requested.as_deref(), Some(id.as_str()));
        assert!(activation.loaded.as_deref().unwrap().ends_with(&id));
        assert!(activation.rejected.is_none());
        write(&file, b"{}");
        activate(&mut policy, root).unwrap();
        let activation = policy.sampled_activation();
        assert_eq!(activation.status, ModelActivationStatus::BundledRecovery);
        assert_eq!(activation.requested.as_deref(), Some(id.as_str()));
        assert_eq!(activation.rejected.as_deref(), Some(id.as_str()));
        assert_eq!(
            activation.rejection,
            Some(ModelRejection::RequestedArtifact)
        );
        assert_eq!(
            activation.loaded.as_deref(),
            Some(bundled_identity.as_str())
        );
        let bad = format!("{:x}", Sha256::digest(b"{}"));
        write(&dir.join(format!("{bad}.json")), b"{}");
        select(&bad);
        activate(&mut policy, root).unwrap();
        assert_eq!(
            policy.sampled_activation().rejected.as_deref(),
            Some(bad.as_str())
        );
        select("../escape");
        activate(&mut policy, root).unwrap();
        let activation = policy.sampled_activation();
        assert_eq!(activation.rejection, Some(ModelRejection::Registry));
        assert!(activation.requested.is_none());
        assert_eq!(
            activation.loaded.as_deref(),
            Some(bundled_identity.as_str())
        );
        select("bundled");
        assert!(selected(root, &mut None).unwrap().is_none());
        fs::remove_file(&pointer).unwrap();
        symlink(&file, &pointer).unwrap();
        assert!(selected(root, &mut None).is_err());
    }
}
