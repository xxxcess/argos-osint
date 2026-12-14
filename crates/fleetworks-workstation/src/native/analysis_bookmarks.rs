//! Local Studio positions. The companion authorizes each bookmarked run.

use anyhow::Context;
use anyhow::Result;
use fleetworks_contracts::analysis::Stage;
use rustix::fs::AtFlags;
use serde::Deserialize;
use serde::Serialize;

use super::fs;
use super::fs::ObjectIdentity;
use super::NativeContainer;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AnalysisBookmark {
    pub job_id: String,
    pub stage: Stage,
    pub finding_id: Option<String>,
}

impl AnalysisBookmark {
    fn validate(&self) -> Result<()> {
        let valid_id = |id: &str| {
            (1..=192).contains(&id.len())
                && id.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':')
                })
        };
        anyhow::ensure!(
            valid_id(&self.job_id)
                && self.finding_id.as_deref().is_none_or(valid_id)
                && matches!(
                    self.stage,
                    Stage::Ingest
                        | Stage::Extract
                        | Stage::Analyze
                        | Stage::Verify
                        | Stage::Publish
                ),
            "Invalid analysis bookmark"
        );
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedBookmark {
    version: u16,
    scope_key: String,
    installation_marker: String,
    root_object: ObjectIdentity,
    bookmark: AnalysisBookmark,
}

impl NativeContainer {
    /// Read the position for a hashed authority, dataset and revision key.
    /// Call from a blocking worker.
    pub fn analysis_bookmark(&self, scope_key: &str) -> Result<Option<AnalysisBookmark>> {
        let name = bookmark_file(scope_key)?;
        let _guard = self.locked_settings()?;
        Ok(self
            .read_analysis_bookmark(&name, scope_key)?
            .map(|(saved, _)| saved.bookmark))
    }

    /// Replace the position for the same scope. Call from a blocking worker.
    pub fn save_analysis_bookmark(
        &self,
        scope_key: &str,
        bookmark: AnalysisBookmark,
    ) -> Result<()> {
        let name = bookmark_file(scope_key)?;
        bookmark.validate()?;
        let _guard = self.locked_settings()?;
        let existing = self
            .read_analysis_bookmark(&name, scope_key)?
            .map(|(_, object)| object);
        let saved = SavedBookmark {
            version: 1,
            scope_key: scope_key.to_owned(),
            installation_marker: self.installation_marker.clone(),
            root_object: self.catalog_root_object,
            bookmark,
        };
        self.revalidate_root()?;
        fs::write_json(&self.root_fd, &name, &saved, existing)?;
        Ok(())
    }

    fn read_analysis_bookmark(
        &self,
        name: &str,
        scope_key: &str,
    ) -> Result<Option<(SavedBookmark, ObjectIdentity)>> {
        match rustix::fs::statat(&self.root_fd, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => (),
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(error) => return Err(error).context("Inspect protected analysis bookmark"),
        }
        let (saved, object) = fs::read_json::<SavedBookmark>(&self.root_fd, name)?;
        anyhow::ensure!(
            saved.version == 1
                && saved.scope_key == scope_key
                && saved.installation_marker == self.installation_marker
                && saved.root_object == self.catalog_root_object,
            "Analysis bookmark ownership or format requires repair"
        );
        saved.bookmark.validate()?;
        Ok(Some((saved, object)))
    }
}

fn bookmark_file(scope_key: &str) -> Result<String> {
    anyhow::ensure!(
        super::valid_marker(scope_key),
        "Invalid analysis bookmark scope"
    );
    Ok(format!(".native-analysis-bookmark-{scope_key}.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmark_survives_reopen_and_stays_in_its_scope() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().canonicalize().unwrap();
        let container = NativeContainer::open_settings(&path).unwrap();
        let key = "a".repeat(64);
        let bookmark = AnalysisBookmark {
            job_id: "published-1".to_owned(),
            stage: Stage::Verify,
            finding_id: Some("finding-1".to_owned()),
        };
        container
            .save_analysis_bookmark(&key, bookmark.clone())
            .unwrap();
        drop(container);
        let reopened = NativeContainer::open_settings(&path).unwrap();
        assert_eq!(reopened.analysis_bookmark(&key).unwrap(), Some(bookmark));
        assert!(reopened
            .analysis_bookmark(&"b".repeat(64))
            .unwrap()
            .is_none());
    }
}
