//! Shared installed-app catalog contract.

use serde::Deserialize;
use serde::Serialize;

/// Installed apps and their service health.
pub const APPS_PATH: &str = "/api/v1/apps";

/// Health of an installed app's service.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AppPhase {
    #[default]
    Starting,
    Ready,
    Unavailable,
}

/// One installed app.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AppEntry {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub phase: AppPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The registered workstation's newest resumable session, when supported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_session: Option<String>,
    /// App-specific capabilities advertised by the serving companion.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

impl AppEntry {
    /// Only a healthy app is listed and launchable.
    #[must_use]
    pub fn launchable(&self) -> bool {
        self.phase == AppPhase::Ready
    }
}

/// Installed apps.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct AppsStatus {
    pub apps: Vec<AppEntry>,
}

impl AppsStatus {
    /// Apps to list in the Apps tab and the Workstation Status row.
    pub fn listed(&self) -> impl Iterator<Item = &AppEntry> {
        self.apps.iter().filter(|app| app.launchable())
    }
}
