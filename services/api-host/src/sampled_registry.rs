//! Operator-selected Dataset Studio policy. Read only once during Embedded startup.
//! The state root has already passed private ownership and permission checks.
use std::fs;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use anyhow::ensure;
use anyhow::Result;
use argos_osint_core::analysis::deep_sets::{DeepSetsPolicy, MAX_ARTIFACT_BYTES};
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

fn selected(root: &Path) -> Result<Option<Vec<u8>>> {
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
    let path = dir.join(format!("{}.json", registry.active));
    let bytes = read_regular(&path, uid, MAX_ARTIFACT_BYTES)?;
    ensure!(
        format!("{:x}", Sha256::digest(&bytes)) == registry.active,
        "sampled policy digest mismatch"
    );
    Ok(Some(bytes))
}

/// Return the exact loaded digest. Recheck qualification and inference parity
/// independently of the CLI. Invalid local data cannot disable bundled weights.
pub(super) fn activate(policy: &mut DeepSetsPolicy, root: &Path) -> Result<String> {
    let installed = selected(root).and_then(|candidate| {
        candidate
            .map(|bytes| {
                policy.install_sampled(&bytes)?;
                Ok(format!("{:x}", Sha256::digest(&bytes)))
            })
            .transpose()
    });
    match installed {
        Ok(Some(digest)) => return Ok(digest),
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(%error, "Rejected local sampled policy, using bundled weights")
        }
    }
    policy.install_sampled(BUNDLED)?;
    Ok(format!("{:x}", Sha256::digest(BUNDLED)))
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
        let bundled = activate(&mut policy, root).unwrap();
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
        assert_eq!(activate(&mut policy, root).unwrap(), id);
        write(&file, b"{}");
        assert_eq!(activate(&mut policy, root).unwrap(), bundled);
        let bad = format!("{:x}", Sha256::digest(b"{}"));
        write(&dir.join(format!("{bad}.json")), b"{}");
        select(&bad);
        assert_eq!(activate(&mut policy, root).unwrap(), bundled);
        select("../escape");
        assert!(selected(root).is_err());
        select("bundled");
        assert!(selected(root).unwrap().is_none());
        fs::remove_file(&pointer).unwrap();
        symlink(&file, &pointer).unwrap();
        assert!(selected(root).is_err());
    }
}
