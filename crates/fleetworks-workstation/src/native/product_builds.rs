//! Exact confirmed build identities retained for safe local recovery.

use std::collections::HashSet;

use anyhow::Context;
use anyhow::Result;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ProductBuildConfig;
use rustix::fs::AtFlags;
use serde::Deserialize;
use serde::Serialize;

use super::fs;
use super::fs::ObjectIdentity;
use super::NativeContainer;

const VERSION: u16 = 1;
const MAX_BUILDS: usize = 48;
const MAX_FAILURE_REASON_BYTES: usize = 512;

/// The initiating action within one dataset revision.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ProductBuildAction {
    Recommended,
    Lens(Lens),
}

/// Durable facts about admission. The backend remains authoritative for execution and output.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum SavedProductBuildState {
    /// A confirmed request has no known admission response yet.
    Pending,
    /// The request was admitted under this exact job identity.
    Accepted { job_id: String },
    /// The job reached terminal status, or admission was definitively rejected.
    Finished { job_id: Option<String> },
}

/// Original idempotency namespace, confirmed configuration, and local admission state.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct SavedProductBuild {
    pub originating_action: ProductBuildAction,
    pub config: ProductBuildConfig,
    pub plan_id: String,
    pub request_id: String,
    pub registration_id: String,
    pub state: SavedProductBuildState,
    /// A bounded, user-visible reason for a definite rejection before admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
}

impl SavedProductBuild {
    /// Make a pending receipt to save before the first submission.
    #[must_use]
    pub fn new(
        originating_action: ProductBuildAction,
        config: ProductBuildConfig,
        plan_id: String,
        request_id: String,
        registration_id: String,
    ) -> Self {
        Self {
            originating_action,
            config,
            plan_id,
            request_id,
            registration_id,
            state: SavedProductBuildState::Pending,
            failure_reason: None,
        }
    }

    fn slot(&self) -> (&DatasetKey, &str, ProductBuildAction) {
        (
            &self.config.scope.dataset,
            &self.config.scope.revision,
            self.originating_action,
        )
    }

    fn validate(&self) -> Result<()> {
        self.config.validate()?;
        super::require_operation_id(&self.request_id)?;
        anyhow::ensure!(
            super::valid_marker(&self.plan_id)
                && valid_id(&self.registration_id)
                && !matches!(self.originating_action, ProductBuildAction::Lens(lens)
                    if lens != self.config.lens),
            "Invalid product build identity"
        );
        match &self.state {
            SavedProductBuildState::Accepted { job_id }
            | SavedProductBuildState::Finished {
                job_id: Some(job_id),
            } => anyhow::ensure!(valid_id(job_id), "Invalid product build job identity"),
            _ => (),
        }
        if let Some(reason) = &self.failure_reason {
            anyhow::ensure!(
                matches!(
                    self.state,
                    SavedProductBuildState::Finished { job_id: None }
                ) && !reason.trim().is_empty()
                    && reason.len() <= MAX_FAILURE_REASON_BYTES
                    && !reason.chars().any(char::is_control),
                "Invalid product build rejection reason"
            );
        }
        Ok(())
    }

    fn advance(&self, newer: &Self) -> Result<()> {
        anyhow::ensure!(
            self.config == newer.config
                && self.plan_id == newer.plan_id
                && self.registration_id == newer.registration_id,
            "The confirmed product build request changed"
        );
        match (&self.state, &newer.state) {
            (SavedProductBuildState::Pending, _) => Ok(()),
            (
                SavedProductBuildState::Accepted { job_id },
                SavedProductBuildState::Finished {
                    job_id: Some(completed),
                },
            ) if job_id == completed => Ok(()),
            _ => anyhow::bail!("The saved product build cannot move back or change job identity"),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u16,
    authority: String,
    installation_marker: String,
    root_object: ObjectIdentity,
    attempts: Vec<SavedProductBuild>,
}

impl NativeContainer {
    /// Read confirmed build attempts for the app's verified authority identity.
    /// An empty read creates no journal. Call on a blocking worker.
    pub fn product_builds(&self, authority: &str) -> Result<Vec<SavedProductBuild>> {
        anyhow::ensure!(
            super::valid_marker(authority),
            "Invalid product build authority"
        );
        let _guard = self.locked_settings()?;
        let (journal, _) = self.read_product_builds(&filename(authority), authority)?;
        Ok(journal.attempts)
    }

    /// Save a confirmed request before submission, or advance its known admission state.
    /// A new attempt may replace a finished action only if `expected_previous` matches that
    /// request. Active attempts and uncertain admissions cannot be overwritten by another window.
    /// Call on a blocking worker.
    pub fn save_product_build(
        &self,
        authority: &str,
        build: &SavedProductBuild,
        expected_previous: Option<&str>,
    ) -> Result<()> {
        anyhow::ensure!(
            super::valid_marker(authority),
            "Invalid product build authority"
        );
        build.validate()?;
        let _guard = self.locked_settings()?;
        let name = filename(authority);
        let (mut journal, object) = self.read_product_builds(&name, authority)?;
        let existing = journal
            .attempts
            .iter()
            .position(|attempt| attempt.slot() == build.slot());
        if let Some(index) = existing {
            let previous = &journal.attempts[index];
            if previous.request_id == build.request_id {
                if previous == build {
                    return Ok(());
                }
                previous.advance(build)?;
            } else {
                anyhow::ensure!(
                    expected_previous == Some(previous.request_id.as_str())
                        && matches!(previous.state, SavedProductBuildState::Finished { .. })
                        && build.state == SavedProductBuildState::Pending,
                    "A different product build already occupies this action"
                );
            }
            journal.attempts.remove(index);
        } else {
            anyhow::ensure!(
                expected_previous.is_none() && build.state == SavedProductBuildState::Pending,
                "The previous product build is unavailable"
            );
        }
        anyhow::ensure!(
            journal
                .attempts
                .iter()
                .all(|attempt| attempt.request_id != build.request_id),
            "This product build request belongs to another action"
        );
        if journal.attempts.len() == MAX_BUILDS {
            let oldest_finished = journal
                .attempts
                .iter()
                .position(|attempt| {
                    matches!(attempt.state, SavedProductBuildState::Finished { .. })
                })
                .context("The product build journal is full of unfinished attempts")?;
            journal.attempts.remove(oldest_finished);
        }
        journal.attempts.push(build.clone());
        self.revalidate_root()?;
        fs::write_json(&self.root_fd, &name, &journal, object)?;
        Ok(())
    }

    fn read_product_builds(
        &self,
        name: &str,
        authority: &str,
    ) -> Result<(Journal, Option<ObjectIdentity>)> {
        match rustix::fs::statat(&self.root_fd, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => (),
            Err(rustix::io::Errno::NOENT) => {
                return Ok((
                    Journal {
                        version: VERSION,
                        authority: authority.to_owned(),
                        installation_marker: self.installation_marker.clone(),
                        root_object: self.catalog_root_object,
                        attempts: Vec::new(),
                    },
                    None,
                ));
            }
            Err(error) => return Err(error).context("Inspect protected product builds"),
        }
        let (journal, object) = fs::read_json::<Journal>(&self.root_fd, name)?;
        anyhow::ensure!(
            journal.version == VERSION
                && journal.authority == authority
                && journal.installation_marker == self.installation_marker
                && journal.root_object == self.catalog_root_object
                && journal.attempts.len() <= MAX_BUILDS,
            "Product build journal ownership or format requires repair"
        );
        let mut slots = HashSet::new();
        let mut requests = HashSet::new();
        for attempt in &journal.attempts {
            attempt.validate()?;
            anyhow::ensure!(
                slots.insert(attempt.slot()) && requests.insert(attempt.request_id.as_str()),
                "Product build journal has conflicting attempts"
            );
        }
        Ok((journal, Some(object)))
    }
}

fn filename(authority: &str) -> String {
    format!(".native-product-builds-{authority}.json")
}

fn valid_id(value: &str) -> bool {
    (1..=192).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':' | b'.'))
}

#[cfg(test)]
mod tests;
