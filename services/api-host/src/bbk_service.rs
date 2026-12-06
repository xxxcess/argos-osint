//! One BBK service lives on the Embedded companion's existing datastore and private IPC.

use std::io::ErrorKind;
use std::path::Path;

use argos_osint_api::bbk::BbkService;
use argos_osint_core::bbk::policy::ModelError;
use argos_osint_core::bbk::policy::Policy;
use argos_osint_core::bbk::policy::MODEL_BYTES;
use argos_osint_core::storage::repo::Repository;
use fleetworks_contracts::bbk::FallbackReason;
use tokio::io::AsyncReadExt;

const POLICY_FILE: &str = "bbk-policy.f32";

async fn load_policy(path: &Path) -> Result<Policy, FallbackReason> {
    // This optional file is read before the companion can serve IPC.
    let file = tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .await
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound => FallbackReason::MissingPolicy,
            _ => FallbackReason::InvalidPolicy,
        })?;
    let metadata = file
        .metadata()
        .await
        .map_err(|_| FallbackReason::InvalidPolicy)?;
    if !metadata.is_file() {
        return Err(FallbackReason::InvalidPolicy);
    }
    let mut bytes = Vec::with_capacity(MODEL_BYTES);
    file.take(MODEL_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| FallbackReason::InvalidPolicy)?;
    Policy::from_bytes(&bytes).map_err(|error| match error {
        ModelError::Incompatible => FallbackReason::IncompatiblePolicy,
        _ => FallbackReason::InvalidPolicy,
    })
}

/// Owns the companion's BBK service for its lifetime.
pub(crate) struct BbkWorker {
    service: BbkService,
}

impl BbkWorker {
    pub(crate) async fn new(repo: &Repository, state_root: &Path) -> Self {
        let policy = load_policy(&state_root.join(POLICY_FILE)).await;
        match &policy {
            Ok(policy) => tracing::info!(
                app = "bbk",
                checksum = policy.checksum(),
                "BBK policy loaded"
            ),
            Err(reason) => tracing::info!(app = "bbk", %reason, "BBK planner fallback ready"),
        }
        Self {
            service: BbkService::with_policy(repo.clone(), policy),
        }
    }

    pub(crate) fn service(&self) -> BbkService {
        self.service.clone()
    }

    pub(crate) async fn start(&self) {
        if self.service.start().await {
            tracing::info!(role = "local-ipc", app = "bbk", "BBK app ready");
        } else {
            tracing::warn!(
                role = "local-ipc",
                app = "bbk",
                "BBK storage is unavailable"
            );
        }
    }

    pub(crate) fn stop(&self) {
        self.service.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::load_policy;
    use argos_osint_core::bbk::policy::Policy;
    use argos_osint_core::bbk::policy::PARAMETERS;
    use fleetworks_contracts::bbk::FallbackReason;

    #[tokio::test]
    async fn loader_distinguishes_missing_corrupt_and_incompatible_weights() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("bbk-policy.f32");
        assert_eq!(
            load_policy(&path).await.unwrap_err(),
            FallbackReason::MissingPolicy
        );
        let model = Policy::from_parameters(&vec![0.0; PARAMETERS]).unwrap();
        let mut bytes = model.to_bytes();
        tokio::fs::write(&path, &bytes).await.unwrap();
        assert_eq!(
            load_policy(&path).await.unwrap().checksum(),
            model.checksum()
        );
        let index = bytes.len() - 1;
        bytes[index] ^= 1;
        tokio::fs::write(&path, &bytes).await.unwrap();
        assert_eq!(
            load_policy(&path).await.unwrap_err(),
            FallbackReason::InvalidPolicy
        );
        bytes[8] ^= 1;
        tokio::fs::write(&path, &bytes).await.unwrap();
        assert_eq!(
            load_policy(&path).await.unwrap_err(),
            FallbackReason::IncompatiblePolicy
        );
    }

    #[tokio::test]
    async fn loader_rejects_directories_and_symlinks() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            load_policy(root.path()).await.unwrap_err(),
            FallbackReason::InvalidPolicy
        );

        let checkpoint = root.path().join("checkpoint.bbk");
        let model = Policy::from_parameters(&vec![0.0; PARAMETERS]).unwrap();
        tokio::fs::write(&checkpoint, model.to_bytes())
            .await
            .unwrap();
        let path = root.path().join("bbk-policy.f32");
        tokio::fs::symlink(&checkpoint, &path).await.unwrap();
        assert_eq!(
            load_policy(&path).await.unwrap_err(),
            FallbackReason::InvalidPolicy
        );
    }
}
