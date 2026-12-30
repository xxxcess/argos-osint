//! Operator-selected Dataset Studio policy. Read only once during Embedded startup.
//! The state root has already passed private ownership and permission checks.
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use anyhow::anyhow;
use anyhow::ensure;
use anyhow::Result;
use argos_osint_core::analysis::deep_sets::DeepSetsPolicy;
use argos_osint_core::analysis::deep_sets::MAX_ARTIFACT_BYTES;
use fleetworks_contracts::analysis::ModelActivation;
use fleetworks_contracts::analysis::ModelActivationStatus;
use fleetworks_contracts::analysis::ModelArtifactSource as SampledModelProducer;
use fleetworks_contracts::analysis::ModelRejection;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;

#[cfg(fleetworks_distilled)]
const BUNDLED: &[u8] = include_bytes!("../models/students/analysis-sampled.json");
#[cfg(not(fleetworks_distilled))]
const BUNDLED: &[u8] = include_bytes!("../models/analysis-sampled.json");
const MAX_REGISTRY_BYTES: usize = 8 * 1024;
const MAX_RECEIPT_BYTES: usize = 64 * 1024;

/// Specific reason a promoted or staged checkpoint was rejected during activation.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SampledRejectionReason {
    CorruptManifest,
    InterruptedInstall,
    MissingWeights,
    DigestMismatch,
    IncompatibleEncoder,
    MissingQualificationReceipt,
    InvalidQualificationReceipt,
    RevokedCheckpoint,
    BundledArtifactInvalid,
}

/// Consistent bundled/staged/loaded/fallback identity surface for sampled Dense.
#[allow(dead_code)]
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct SampledModelIdentity {
    pub bundled_digest: String,
    pub staged_digest: Option<String>,
    pub previous_digest: Option<String>,
    pub loaded_digest: Option<String>,
    pub fallback_digest: Option<String>,
    pub actual_producer: SampledModelProducer,
    pub rejected_digest: Option<String>,
    pub rejection_reason: Option<SampledRejectionReason>,
    pub qualification_receipt_sha256: Option<String>,
}

impl SampledModelIdentity {
    #[must_use]
    fn bundled_default(bundled_digest: String) -> Self {
        Self {
            bundled_digest,
            staged_digest: None,
            previous_digest: None,
            loaded_digest: None,
            fallback_digest: None,
            actual_producer: SampledModelProducer::Bundled,
            rejected_digest: None,
            rejection_reason: None,
            qualification_receipt_sha256: None,
        }
    }

    fn record_on(&self, policy: &mut DeepSetsPolicy, mut activation: ModelActivation) {
        activation.bundled_digest = Some(self.bundled_digest.clone());
        activation.staged_digest.clone_from(&self.staged_digest);
        activation.fallback_digest.clone_from(&self.fallback_digest);
        activation.artifact_source = Some(self.actual_producer);
        policy.record_sampled_activation(activation);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    schema: u8,
    active: String,
    previous: String,
    #[serde(default)]
    staged: Option<String>,
    #[serde(default)]
    revoked: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevocationList {
    schema: u8,
    revoked: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QualificationReceipt {
    schema: u8,
    checkpoint_sha256: String,
    qualified: bool,
    independent_panel: bool,
    protocol: String,
    evaluator: String,
    #[serde(default)]
    panel_sha256: Option<String>,
}

struct VerifiedCandidate {
    bytes: Vec<u8>,
    receipt_sha256: String,
}

struct CandidateRejection {
    reason: SampledRejectionReason,
    error: anyhow::Error,
}

fn valid_digest(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_id(id: &str) -> bool {
    id == "bundled" || valid_digest(id)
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

fn sampled_dir(root: &Path) -> Result<Option<(std::path::PathBuf, u32)>> {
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
    Ok(Some((dir, uid)))
}

fn read_revocations(dir: &Path, uid: u32, inline: &[String]) -> Result<BTreeSet<String>> {
    let mut revoked = BTreeSet::new();
    for digest in inline {
        ensure!(valid_digest(digest), "invalid revoked checkpoint digest");
        revoked.insert(digest.clone());
    }
    let path = dir.join("revoked.json");
    if !matches!(path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        let bytes = read_regular(&path, uid, MAX_REGISTRY_BYTES)?;
        let list: RevocationList = serde_json::from_slice(&bytes)?;
        ensure!(list.schema == 1, "unsupported revocation list schema");
        for digest in list.revoked {
            ensure!(valid_digest(&digest), "invalid revoked checkpoint digest");
            revoked.insert(digest);
        }
    }
    Ok(revoked)
}

struct RegistrySnapshot {
    dir: std::path::PathBuf,
    uid: u32,
    registry: Registry,
    revoked: BTreeSet<String>,
}

fn read_registry(root: &Path) -> Result<Option<RegistrySnapshot>> {
    let Some((dir, uid)) = sampled_dir(root)? else {
        return Ok(None);
    };
    let pointer = dir.join("registry.json");
    if matches!(pointer.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(None);
    }
    let registry: Registry =
        serde_json::from_slice(&read_regular(&pointer, uid, MAX_REGISTRY_BYTES)?)?;
    ensure!(
        registry.schema == 1
            && valid_id(&registry.active)
            && valid_id(&registry.previous)
            && registry.staged.as_deref().is_none_or(valid_id),
        "invalid sampled policy registry"
    );
    let revoked = read_revocations(&dir, uid, &registry.revoked)?;
    Ok(Some(RegistrySnapshot {
        dir,
        uid,
        registry,
        revoked,
    }))
}

fn has_interrupted_install(dir: &Path, id: &str) -> bool {
    [
        format!("{id}.json.tmp"),
        format!("{id}.json.part"),
        format!("{id}.staging"),
    ]
    .into_iter()
    .any(|name| dir.join(name).symlink_metadata().is_ok())
}

fn verify_qualification_receipt(
    dir: &Path,
    uid: u32,
    id: &str,
) -> std::result::Result<String, CandidateRejection> {
    let receipt_path = dir.join(format!("{id}.qualification.json"));
    if matches!(receipt_path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
    {
        return Err(CandidateRejection {
            reason: SampledRejectionReason::MissingQualificationReceipt,
            error: anyhow!(
                "promoted sampled policy {id} is missing an independent qualification receipt"
            ),
        });
    }
    let bytes = read_regular(&receipt_path, uid, MAX_RECEIPT_BYTES).map_err(|error| {
        CandidateRejection {
            reason: SampledRejectionReason::InvalidQualificationReceipt,
            error,
        }
    })?;
    let receipt: QualificationReceipt =
        serde_json::from_slice(&bytes).map_err(|error| CandidateRejection {
            reason: SampledRejectionReason::InvalidQualificationReceipt,
            error: error.into(),
        })?;
    let valid_panel_digest = receipt.panel_sha256.as_deref().is_none_or(valid_digest);
    if receipt.schema != 1
        || receipt.checkpoint_sha256 != id
        || !receipt.qualified
        || !receipt.independent_panel
        || receipt.protocol.trim().is_empty()
        || receipt.evaluator.trim().is_empty()
        || !valid_panel_digest
    {
        return Err(CandidateRejection {
            reason: SampledRejectionReason::InvalidQualificationReceipt,
            error: anyhow!("promoted sampled policy {id} failed independent qualification receipt verification"),
        });
    }
    Ok(format!("{:x}", Sha256::digest(&bytes)))
}

fn load_verified_candidate(
    dir: &Path,
    uid: u32,
    id: &str,
    revoked: &BTreeSet<String>,
) -> std::result::Result<VerifiedCandidate, CandidateRejection> {
    if revoked.contains(id) {
        return Err(CandidateRejection {
            reason: SampledRejectionReason::RevokedCheckpoint,
            error: anyhow!("sampled policy {id} is revoked"),
        });
    }
    if has_interrupted_install(dir, id) {
        return Err(CandidateRejection {
            reason: SampledRejectionReason::InterruptedInstall,
            error: anyhow!("sampled policy {id} has an interrupted installation marker"),
        });
    }
    let path = dir.join(format!("{id}.json"));
    if matches!(path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return Err(CandidateRejection {
            reason: SampledRejectionReason::MissingWeights,
            error: anyhow!("sampled policy weights {id}.json are missing"),
        });
    }
    let bytes =
        read_regular(&path, uid, MAX_ARTIFACT_BYTES).map_err(|error| CandidateRejection {
            reason: SampledRejectionReason::CorruptManifest,
            error,
        })?;
    if format!("{:x}", Sha256::digest(&bytes)) != id {
        return Err(CandidateRejection {
            reason: SampledRejectionReason::DigestMismatch,
            error: anyhow!("sampled policy digest mismatch for {id}"),
        });
    }
    let receipt_sha256 = verify_qualification_receipt(dir, uid, id)?;
    Ok(VerifiedCandidate {
        bytes,
        receipt_sha256,
    })
}

fn install_candidate(
    policy: &mut DeepSetsPolicy,
    dir: &Path,
    uid: u32,
    id: &str,
    revoked: &BTreeSet<String>,
) -> std::result::Result<String, CandidateRejection> {
    let candidate = load_verified_candidate(dir, uid, id, revoked)?;
    policy
        .install_sampled(&candidate.bytes)
        .map_err(|error| CandidateRejection {
            reason: SampledRejectionReason::IncompatibleEncoder,
            error,
        })?;
    Ok(candidate.receipt_sha256)
}

/// Activate the sampled policy and return the unified bundled/staged/loaded/fallback
/// identity surface including the actual producer and SHA-256 digests.
pub(crate) fn activate_with_identity(
    policy: &mut DeepSetsPolicy,
    root: &Path,
) -> Result<SampledModelIdentity> {
    let bundled_digest = format!("{:x}", Sha256::digest(BUNDLED));
    let mut activation = ModelActivation::new(ModelActivationStatus::BundledDefault);
    let mut identity = SampledModelIdentity::bundled_default(bundled_digest.clone());

    match read_registry(root) {
        Ok(None) => {
            activation.requested = Some(bundled_digest.clone());
        }
        Ok(Some(RegistrySnapshot {
            dir,
            uid,
            registry,
            revoked,
        })) => {
            identity.staged_digest = registry
                .staged
                .clone()
                .filter(|id| id != "bundled")
                .or_else(|| (registry.active != "bundled").then(|| registry.active.clone()));
            identity.previous_digest =
                (registry.previous != "bundled").then(|| registry.previous.clone());

            if registry.active == "bundled" {
                activation.requested = Some(bundled_digest.clone());
            } else {
                activation.requested = Some(registry.active.clone());
                match install_candidate(policy, &dir, uid, &registry.active, &revoked) {
                    Ok(receipt_sha256) => {
                        activation.status = ModelActivationStatus::Loaded;
                        identity.actual_producer = SampledModelProducer::Staged;
                        identity.loaded_digest = Some(registry.active);
                        identity.qualification_receipt_sha256 = Some(receipt_sha256);
                        identity.record_on(policy, activation);
                        return Ok(identity);
                    }
                    Err(rejection) => {
                        activation.rejected = Some(registry.active.clone());
                        activation.rejection = Some(ModelRejection::RequestedArtifact);
                        identity.rejected_digest = Some(registry.active.clone());
                        identity.rejection_reason = Some(rejection.reason);
                        tracing::warn!(
                            error = %rejection.error,
                            requested = %registry.active,
                            reason = ?rejection.reason,
                            "Rejected active sampled policy; checking previous checkpoint before bundled fallback"
                        );

                        if registry.previous != "bundled" && registry.previous != registry.active {
                            match install_candidate(policy, &dir, uid, &registry.previous, &revoked)
                            {
                                Ok(receipt_sha256) => {
                                    activation.status = ModelActivationStatus::Loaded;
                                    identity.actual_producer =
                                        SampledModelProducer::RollbackPrevious;
                                    identity.loaded_digest = Some(registry.previous.clone());
                                    identity.fallback_digest = Some(registry.previous);
                                    identity.qualification_receipt_sha256 = Some(receipt_sha256);
                                    identity.record_on(policy, activation);
                                    return Ok(identity);
                                }
                                Err(prev_rejection) => {
                                    tracing::warn!(
                                        error = %prev_rejection.error,
                                        previous = %registry.previous,
                                        reason = ?prev_rejection.reason,
                                        "Previous sampled policy also failed verification; falling back to bundled weights"
                                    );
                                }
                            }
                        }

                        activation.status = ModelActivationStatus::BundledRecovery;
                        identity.actual_producer = SampledModelProducer::BundledFallback;
                    }
                }
            }
        }
        Err(error) => {
            activation.status = ModelActivationStatus::BundledRecovery;
            activation.rejection = Some(ModelRejection::Registry);
            identity.actual_producer = SampledModelProducer::BundledFallback;
            identity.rejection_reason = Some(SampledRejectionReason::CorruptManifest);
            tracing::warn!(
                %error,
                "Rejected local sampled policy registry; trying bundled weights"
            );
        }
    }

    let result = policy.install_sampled(BUNDLED);
    if result.is_ok() {
        identity.loaded_digest = Some(bundled_digest.clone());
        if identity.actual_producer == SampledModelProducer::BundledFallback {
            identity.fallback_digest = Some(bundled_digest);
        }
    } else {
        activation.status = ModelActivationStatus::Unavailable;
        identity.actual_producer = SampledModelProducer::Unavailable;
        if activation.rejection.is_none() {
            activation.rejected = Some(bundled_digest.clone());
            activation.rejection = Some(ModelRejection::BundledArtifact);
            identity.rejected_digest = Some(bundled_digest);
            identity.rejection_reason = Some(SampledRejectionReason::BundledArtifactInvalid);
        }
    }
    identity.record_on(policy, activation);
    result.map(|()| identity)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn write(path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn fresh_policy() -> DeepSetsPolicy {
        DeepSetsPolicy::from_json(include_bytes!("../models/analysis-deep-sets.json")).unwrap()
    }

    fn write_receipt(dir: &Path, id: &str, qualified: bool, independent_panel: bool) -> String {
        let receipt = serde_json::json!({
            "schema": 1,
            "checkpoint_sha256": id,
            "qualified": qualified,
            "independent_panel": independent_panel,
            "protocol": "sampled-task-qualification-v2",
            "evaluator": "independent-reviewer-a",
        });
        let bytes = receipt.to_string().into_bytes();
        let digest = format!("{:x}", Sha256::digest(&bytes));
        write(&dir.join(format!("{id}.qualification.json")), &bytes);
        digest
    }

    fn install_fixture_checkpoint(dir: &Path, bytes: &[u8]) -> (String, String) {
        let id = format!("{:x}", Sha256::digest(bytes));
        write(&dir.join(format!("{id}.json")), bytes);
        let receipt_sha = write_receipt(dir, &id, true, true);
        (id, receipt_sha)
    }

    fn write_registry(dir: &Path, active: &str, previous: &str) {
        let record = serde_json::json!({
            "schema": 1,
            "active": active,
            "previous": previous,
        });
        write(&dir.join("registry.json"), record.to_string().as_bytes());
    }

    fn candidate_a() -> Vec<u8> {
        include_bytes!("../../../tools/dataset-scenarios/checkpoints/sampled-v2/candidate.json")
            .to_vec()
    }

    fn candidate_b() -> Vec<u8> {
        let mut bytes = candidate_a();
        bytes.push(b'\n');
        bytes
    }

    #[test]
    fn loads_exact_version_and_recovers_from_corruption_or_failed_qualification() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut policy = fresh_policy();
        let bundled = format!("{:x}", Sha256::digest(BUNDLED));

        let id_default = activate_with_identity(&mut policy, root).unwrap();
        let activation = policy.sampled_activation();
        assert_eq!(activation.status, ModelActivationStatus::BundledDefault);
        assert_eq!(activation.requested.as_deref(), Some(bundled.as_str()));
        assert_eq!(id_default.actual_producer, SampledModelProducer::Bundled);
        assert_eq!(id_default.loaded_digest.as_deref(), Some(bundled.as_str()));
        let bundled_identity = activation.loaded.clone().unwrap();
        assert!(bundled_identity.ends_with(&bundled));

        let dir = root.join("models/sampled");
        fs::create_dir_all(&dir).unwrap();
        let (id, receipt_sha) = install_fixture_checkpoint(&dir, &candidate_a());
        write_registry(&dir, &id, "bundled");
        assert_ne!(id, bundled);

        let loaded_id = activate_with_identity(&mut policy, root).unwrap();
        let activation = policy.sampled_activation();
        assert_eq!(activation.status, ModelActivationStatus::Loaded);
        assert_eq!(activation.requested.as_deref(), Some(id.as_str()));
        assert!(activation.loaded.as_deref().unwrap().ends_with(&id));
        assert!(activation.rejected.is_none());
        assert_eq!(loaded_id.actual_producer, SampledModelProducer::Staged);
        assert_eq!(loaded_id.loaded_digest.as_deref(), Some(id.as_str()));
        assert_eq!(
            loaded_id.qualification_receipt_sha256.as_deref(),
            Some(receipt_sha.as_str())
        );

        // Corrupt candidate weights -> recover to bundled.
        write(&dir.join(format!("{id}.json")), b"{}");
        let recovered = activate_with_identity(&mut policy, root).unwrap();
        let activation = policy.sampled_activation();
        assert_eq!(activation.status, ModelActivationStatus::BundledRecovery);
        assert_eq!(activation.requested.as_deref(), Some(id.as_str()));
        assert_eq!(activation.rejected.as_deref(), Some(id.as_str()));
        assert_eq!(activation.staged_digest.as_deref(), Some(id.as_str()));
        assert_eq!(activation.bundled_digest.as_deref(), Some(bundled.as_str()));
        assert_eq!(activation.loaded_digest.as_deref(), Some(bundled.as_str()));
        assert_eq!(activation.fallback_digest, activation.loaded_digest);
        assert_eq!(
            activation.artifact_source,
            Some(SampledModelProducer::BundledFallback)
        );
        assert_eq!(
            activation.rejection,
            Some(ModelRejection::RequestedArtifact)
        );
        assert_eq!(
            activation.loaded.as_deref(),
            Some(bundled_identity.as_str())
        );
        assert_eq!(
            recovered.actual_producer,
            SampledModelProducer::BundledFallback
        );
        assert_eq!(
            recovered.rejection_reason,
            Some(SampledRejectionReason::DigestMismatch)
        );

        // Invalid JSON artifact with matching digest + valid receipt -> incompatible encoder.
        let bad = format!("{:x}", Sha256::digest(b"{}"));
        write(&dir.join(format!("{bad}.json")), b"{}");
        write_receipt(&dir, &bad, true, true);
        write_registry(&dir, &bad, "bundled");
        let bad_id = activate_with_identity(&mut policy, root).unwrap();
        assert_eq!(
            policy.sampled_activation().rejected.as_deref(),
            Some(bad.as_str())
        );
        assert_eq!(
            bad_id.rejection_reason,
            Some(SampledRejectionReason::IncompatibleEncoder)
        );

        // Path traversal in registry -> rejected at registry boundary.
        write_registry(&dir, "../escape", "bundled");
        let escaped = activate_with_identity(&mut policy, root).unwrap();
        let activation = policy.sampled_activation();
        assert_eq!(activation.rejection, Some(ModelRejection::Registry));
        assert!(activation.requested.is_none());
        assert_eq!(
            activation.loaded.as_deref(),
            Some(bundled_identity.as_str())
        );
        assert_eq!(
            escaped.rejection_reason,
            Some(SampledRejectionReason::CorruptManifest)
        );

        // Explicit bundled selection.
        write_registry(&dir, "bundled", "bundled");
        let explicit_bundled = activate_with_identity(&mut policy, root).unwrap();
        assert_eq!(
            explicit_bundled.actual_producer,
            SampledModelProducer::Bundled
        );

        // Symlinked registry pointer -> rejected.
        let pointer = dir.join("registry.json");
        fs::remove_file(&pointer).unwrap();
        symlink(dir.join(format!("{id}.json")), &pointer).unwrap();
        assert!(read_registry(root).is_err());
    }

    #[test]
    fn rolls_back_to_previous_across_restart_on_all_failure_modes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dir = root.join("models/sampled");
        fs::create_dir_all(&dir).unwrap();

        let (prev_id, prev_receipt_sha) = install_fixture_checkpoint(&dir, &candidate_a());
        let (active_id, _) = install_fixture_checkpoint(&dir, &candidate_b());
        assert_ne!(prev_id, active_id);
        write_registry(&dir, &active_id, &prev_id);

        // 1. Interrupted install (.part marker) rolls back to previous across restart.
        let part = dir.join(format!("{active_id}.json.part"));
        write(&part, b"partial");
        let mut restarted = fresh_policy();
        let identity = activate_with_identity(&mut restarted, root).unwrap();
        assert_eq!(
            identity.actual_producer,
            SampledModelProducer::RollbackPrevious
        );
        assert_eq!(identity.loaded_digest.as_deref(), Some(prev_id.as_str()));
        assert_eq!(identity.fallback_digest.as_deref(), Some(prev_id.as_str()));
        assert_eq!(
            identity.rejected_digest.as_deref(),
            Some(active_id.as_str())
        );
        assert_eq!(
            identity.rejection_reason,
            Some(SampledRejectionReason::InterruptedInstall)
        );
        assert_eq!(
            identity.qualification_receipt_sha256.as_deref(),
            Some(prev_receipt_sha.as_str())
        );
        let activation = restarted.sampled_activation();
        assert_eq!(
            activation.staged_digest.as_deref(),
            Some(active_id.as_str())
        );
        assert_eq!(activation.loaded_digest.as_deref(), Some(prev_id.as_str()));
        assert_eq!(activation.fallback_digest, activation.loaded_digest);
        assert_eq!(
            activation.artifact_source,
            Some(SampledModelProducer::RollbackPrevious)
        );
        assert!(restarted
            .sampled_activation()
            .loaded
            .as_deref()
            .unwrap()
            .ends_with(&prev_id));
        fs::remove_file(&part).unwrap();

        // 2. Missing weights rolls back to previous across restart.
        let active_path = dir.join(format!("{active_id}.json"));
        fs::remove_file(&active_path).unwrap();
        let mut restarted = fresh_policy();
        let identity = activate_with_identity(&mut restarted, root).unwrap();
        assert_eq!(
            identity.actual_producer,
            SampledModelProducer::RollbackPrevious
        );
        assert_eq!(identity.loaded_digest.as_deref(), Some(prev_id.as_str()));
        assert_eq!(
            identity.rejection_reason,
            Some(SampledRejectionReason::MissingWeights)
        );
        write(&active_path, &candidate_b());

        // 3. Incompatible encoder (mutated schema) rolls back to previous across restart.
        let mut incompatible: serde_json::Value = serde_json::from_slice(&candidate_b()).unwrap();
        incompatible["schema"] = serde_json::json!("profile-bottom-k-v99");
        let incompat_bytes = serde_json::to_vec(&incompatible).unwrap();
        let (incompat_id, _) = install_fixture_checkpoint(&dir, &incompat_bytes);
        write_registry(&dir, &incompat_id, &prev_id);
        let mut restarted = fresh_policy();
        let identity = activate_with_identity(&mut restarted, root).unwrap();
        assert_eq!(
            identity.actual_producer,
            SampledModelProducer::RollbackPrevious
        );
        assert_eq!(identity.loaded_digest.as_deref(), Some(prev_id.as_str()));
        assert_eq!(
            identity.rejection_reason,
            Some(SampledRejectionReason::IncompatibleEncoder)
        );
    }

    #[test]
    fn enforces_qualification_receipt_and_revocation_without_silent_substitution() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let dir = root.join("models/sampled");
        fs::create_dir_all(&dir).unwrap();
        let bundled = format!("{:x}", Sha256::digest(BUNDLED));

        let (prev_id, _) = install_fixture_checkpoint(&dir, &candidate_a());
        let active_bytes = candidate_b();
        let active_id = format!("{:x}", Sha256::digest(&active_bytes));
        write(&dir.join(format!("{active_id}.json")), &active_bytes);
        write_registry(&dir, &active_id, &prev_id);

        // Missing qualification receipt -> rejected, rolls back to qualified previous.
        let mut policy = fresh_policy();
        let identity = activate_with_identity(&mut policy, root).unwrap();
        assert_eq!(
            identity.actual_producer,
            SampledModelProducer::RollbackPrevious
        );
        assert_eq!(identity.loaded_digest.as_deref(), Some(prev_id.as_str()));
        assert_eq!(
            identity.rejection_reason,
            Some(SampledRejectionReason::MissingQualificationReceipt)
        );

        // Non-independent / unqualified receipt -> rejected, rolls back to previous.
        write_receipt(&dir, &active_id, true, false);
        let mut policy = fresh_policy();
        let identity = activate_with_identity(&mut policy, root).unwrap();
        assert_eq!(
            identity.actual_producer,
            SampledModelProducer::RollbackPrevious
        );
        assert_eq!(
            identity.rejection_reason,
            Some(SampledRejectionReason::InvalidQualificationReceipt)
        );

        // Valid receipt, but checkpoint revoked via revoked.json -> rolls back to previous.
        write_receipt(&dir, &active_id, true, true);
        let revoked_list = serde_json::json!({"schema": 1, "revoked": [active_id]});
        write(
            &dir.join("revoked.json"),
            revoked_list.to_string().as_bytes(),
        );
        let mut policy = fresh_policy();
        let identity = activate_with_identity(&mut policy, root).unwrap();
        assert_eq!(
            identity.actual_producer,
            SampledModelProducer::RollbackPrevious
        );
        assert_eq!(identity.loaded_digest.as_deref(), Some(prev_id.as_str()));
        assert_eq!(
            identity.rejection_reason,
            Some(SampledRejectionReason::RevokedCheckpoint)
        );

        // Both active and previous revoked -> falls back to bundled weights.
        let both_revoked = serde_json::json!({"schema": 1, "revoked": [active_id, prev_id]});
        write(
            &dir.join("revoked.json"),
            both_revoked.to_string().as_bytes(),
        );
        let mut policy = fresh_policy();
        let identity = activate_with_identity(&mut policy, root).unwrap();
        assert_eq!(
            identity.actual_producer,
            SampledModelProducer::BundledFallback
        );
        assert_eq!(identity.loaded_digest.as_deref(), Some(bundled.as_str()));
        assert_eq!(identity.fallback_digest.as_deref(), Some(bundled.as_str()));
        assert_eq!(
            identity.rejection_reason,
            Some(SampledRejectionReason::RevokedCheckpoint)
        );
        assert_eq!(
            policy.sampled_activation().status,
            ModelActivationStatus::BundledRecovery
        );
    }
}
