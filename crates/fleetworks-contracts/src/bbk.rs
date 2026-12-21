//! BBK types remain available through the original companion API.

pub use fleetworks_bbk_contracts::*;

pub use crate::apps::AppEntry;
pub use crate::apps::AppPhase;
pub use crate::apps::AppsStatus;
pub use crate::apps::APPS_PATH;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ready_apps_are_listed() {
        let entry = |phase| AppEntry {
            id: BBK_APP_ID.into(),
            title: BBK_TITLE.into(),
            subtitle: BBK_SUBTITLE.into(),
            phase,
            detail: None,
            resume_session: None,
            capabilities: Vec::new(),
        };
        let status = AppsStatus {
            apps: vec![entry(AppPhase::Starting), entry(AppPhase::Unavailable)],
        };
        assert_eq!(status.listed().count(), 0);
        let status = AppsStatus {
            apps: vec![entry(AppPhase::Ready)],
        };
        assert_eq!(status.listed().count(), 1);
    }
}
