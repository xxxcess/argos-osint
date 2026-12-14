//! Protected per-installation appearance overrides.

use anyhow::Context;
use anyhow::Result;
use rustix::fs::AtFlags;
use serde::Deserialize;
use serde::Serialize;

use super::fs;
use super::fs::ObjectIdentity;
use super::NativeContainer;

const FILE: &str = ".native-appearance.json";
const VERSION: u16 = 1;

/// Presentation overrides selected by the operator. OS overrides are sampled separately.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AppearancePreferences {
    /// Prefer the opaque variant of the default material.
    pub opaque_material: bool,
    /// Use instant transitions even when the host allows motion.
    pub reduced_motion: bool,
    /// Eliminate translucent fills independently of the selected material.
    pub reduced_transparency: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedAppearance {
    version: u16,
    installation_marker: String,
    root_object: ObjectIdentity,
    preferences: AppearancePreferences,
}

impl NativeContainer {
    /// Read this installation's overrides. An installation predating the record uses defaults.
    /// Run on a blocking worker.
    pub fn appearance_preferences(&self) -> Result<AppearancePreferences> {
        let _guard = self.locked_settings()?;
        Ok(self
            .read_appearance()?
            .map_or_else(AppearancePreferences::default, |(saved, _)| {
                saved.preferences
            }))
    }

    /// Atomically save supported overrides if the previously read preferences still match.
    /// Run on a blocking worker.
    pub fn save_appearance_preferences(
        &self,
        expected: AppearancePreferences,
        preferences: AppearancePreferences,
    ) -> Result<()> {
        let _guard = self.locked_settings()?;
        let existing = self.read_appearance()?;
        anyhow::ensure!(
            existing
                .as_ref()
                .map_or_else(AppearancePreferences::default, |(saved, _)| saved
                    .preferences)
                == expected,
            "Appearance preferences changed since they were read"
        );
        let existing = existing.map(|(_, object)| object);
        let saved = SavedAppearance {
            version: VERSION,
            installation_marker: self.installation_marker.clone(),
            root_object: self.catalog_root_object,
            preferences,
        };
        self.revalidate_root()?;
        fs::write_json(&self.root_fd, FILE, &saved, existing)?;
        Ok(())
    }

    fn read_appearance(&self) -> Result<Option<(SavedAppearance, ObjectIdentity)>> {
        match rustix::fs::statat(&self.root_fd, FILE, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => (),
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(error) => return Err(error).context("Inspect protected appearance preferences"),
        }
        let (saved, object) = fs::read_json::<SavedAppearance>(&self.root_fd, FILE)?;
        anyhow::ensure!(
            saved.version == VERSION
                && saved.installation_marker == self.installation_marker
                && saved.root_object == self.catalog_root_object,
            "Appearance preference ownership or format requires repair"
        );
        Ok(Some((saved, object)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_installation_defaults_and_appearance_survives_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let home = directory.path().canonicalize().unwrap();
        let initial = NativeContainer::open_settings(&home).unwrap();
        assert_eq!(
            initial.appearance_preferences().unwrap(),
            AppearancePreferences::default(),
        );
        let preferences = AppearancePreferences {
            opaque_material: true,
            reduced_motion: true,
            reduced_transparency: false,
        };
        initial
            .save_appearance_preferences(AppearancePreferences::default(), preferences)
            .unwrap();
        assert!(initial
            .save_appearance_preferences(
                AppearancePreferences::default(),
                AppearancePreferences::default()
            )
            .is_err());
        drop(initial);
        let reopened = NativeContainer::open_settings(&home).unwrap();
        assert_eq!(reopened.appearance_preferences().unwrap(), preferences);
    }
}
