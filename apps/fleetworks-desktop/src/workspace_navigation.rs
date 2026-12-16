//! User-facing destinations and layout decisions, independent of technical page identifiers.

use rune::Icon;
use rune::Tx;

use crate::app::{Page, State};
use crate::icons;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum WorkspaceRoute {
    #[default]
    Today,
    Inbox,
    Studio,
    Vigil,
    Bbk,
    Datasets,
    Actors,
    Collections,
    Jobs,
    Tools,
    Roles,
    Vault,
    Assistant,
}

impl WorkspaceRoute {
    pub(crate) const WORK: [Self; 5] = [
        Self::Today,
        Self::Inbox,
        Self::Studio,
        Self::Vigil,
        Self::Bbk,
    ];
    pub(crate) const LIBRARY: [Self; 3] = [Self::Datasets, Self::Actors, Self::Collections];
    pub(crate) const SYSTEM: [Self; 3] = [Self::Jobs, Self::Tools, Self::Vault];

    pub(crate) fn page(self) -> Page {
        match self {
            Self::Today | Self::Inbox | Self::Assistant => Page::Workstation,
            Self::Studio | Self::Datasets | Self::Actors | Self::Collections => Page::Brain,
            Self::Vigil => Page::Watch,
            Self::Bbk => Page::Bbk,
            Self::Jobs => Page::Jobs,
            Self::Tools => Page::Tools,
            Self::Roles => Page::Models,
            Self::Vault => Page::Vault,
        }
    }

    pub(crate) fn from_page(page: Page) -> Self {
        match page {
            Page::Workstation | Page::Workspaces | Page::Profile => Self::Today,
            Page::Brain | Page::Seed => Self::Datasets,
            Page::Watch => Self::Vigil,
            Page::Bbk => Self::Bbk,
            Page::Jobs => Self::Jobs,
            Page::Tools => Self::Tools,
            Page::Models => Self::Roles,
            Page::Vault => Self::Vault,
        }
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Inbox => "Inbox",
            Self::Studio => "Studio",
            Self::Vigil => "Vigil",
            Self::Bbk => "BBK",
            Self::Datasets => "Datasets",
            Self::Actors => "Actors",
            Self::Collections => "Collections",
            Self::Jobs => "Jobs",
            Self::Tools => "Tools",
            Self::Roles => "Roles",
            Self::Vault => "Vault",
            Self::Assistant => "Assistant",
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Inbox => "inbox",
            Self::Studio => "studio",
            Self::Vigil => "vigil",
            Self::Bbk => "bbk",
            Self::Datasets => "datasets",
            Self::Actors => "actors",
            Self::Collections => "collections",
            Self::Jobs => "jobs",
            Self::Tools => "tools",
            Self::Roles => "roles",
            Self::Vault => "vault",
            Self::Assistant => "assistant",
        }
    }

    pub(crate) fn icon(self, state: &State) -> &'static Icon {
        match self {
            Self::Inbox => &icons::INBOX,
            Self::Studio => &icons::STUDIO,
            Self::Datasets => &icons::DATA,
            Self::Actors => crate::readiness_cards::actor_catalog_icon(state),
            Self::Collections => &icons::WORKSTATION,
            Self::Assistant => &icons::ASSISTANT,
            _ => self.page().icon(),
        }
    }

    pub(crate) fn shortcut(self) -> Option<char> {
        Self::WORK
            .iter()
            .position(|route| *route == self)
            .map(|index| ['1', '2', '3', '4', '5'][index])
    }

    pub(crate) fn shortcut_hint(self) -> String {
        let modifier = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl+"
        };
        self.shortcut()
            .map_or_else(String::new, |digit| format!("{modifier}{digit}"))
    }
}

pub(crate) const COMPACT_WIDTH: f32 = 960.0;
pub(crate) const WIDE_WIDTH: f32 = 1280.0;
pub(crate) const MIN_RESULT_WIDTH: f32 = 440.0;
pub(crate) const WINDOW_PADDING: f32 = 48.0;
pub(crate) const NAVIGATOR_WIDTH: f32 = 204.0;
pub(crate) const INSPECTOR_WIDTH: f32 = 300.0;
const DIVIDER_WIDTH: f32 = 8.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkspacePanes {
    Result,
    NavigatorAndResult,
    ResultAndInspector,
    All,
    FocusedInspector,
}

impl WorkspacePanes {
    pub(crate) fn measure(window: f32, workspace: f32, inspector: bool) -> Self {
        let available = workspace - WINDOW_PADDING;
        let can_fit = |navigator: bool, inspector: bool| {
            let navigator_width = if navigator {
                NAVIGATOR_WIDTH + DIVIDER_WIDTH
            } else {
                0.0
            };
            let inspector_width = if inspector {
                INSPECTOR_WIDTH + DIVIDER_WIDTH
            } else {
                0.0
            };
            available - navigator_width - inspector_width >= MIN_RESULT_WIDTH
        };
        match inspector {
            true if window >= WIDE_WIDTH && can_fit(true, true) => Self::All,
            true if window >= COMPACT_WIDTH && can_fit(false, true) => Self::ResultAndInspector,
            true => Self::FocusedInspector,
            false if window >= COMPACT_WIDTH && can_fit(true, false) => Self::NavigatorAndResult,
            false => Self::Result,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ReturnRoute {
    pub(crate) route: WorkspaceRoute,
    pub(crate) focus: String,
    pub(crate) authority: u64,
}

impl State {
    pub(crate) fn workspace_route(&self) -> WorkspaceRoute {
        self.workspace_destination
            .filter(|route| route.page() == self.page)
            .unwrap_or_else(|| {
                if self.page == Page::Brain {
                    if self.actor_catalog_open {
                        return WorkspaceRoute::Actors;
                    }
                    if self.analysis.data.is_some() {
                        return WorkspaceRoute::Studio;
                    }
                    if self.bbk.data_open {
                        return WorkspaceRoute::Bbk;
                    }
                }
                WorkspaceRoute::from_page(self.page)
            })
    }

    pub(crate) fn open_workspace_route(&mut self, route: WorkspaceRoute, tx: &mut Tx) {
        let from_areas = self.workspace_areas_open;
        let nav_key = format!("nav-{}", route.key());
        let from_sidebar = tx.focused() == Some(nav_key.as_str());
        self.workspace_return = None;
        if self.general_assistant_inline() && route != WorkspaceRoute::Assistant {
            self.inbox.close();
        }
        self.workspace_areas_open = false;
        self.host_pulse_open = false;
        self.navigate_destination(route.page(), tx);
        self.workspace_destination = Some(route);
        if WorkspaceRoute::LIBRARY.contains(&route) {
            self.workspace_library_open = true;
        }
        if WorkspaceRoute::SYSTEM.contains(&route) {
            self.workspace_system_open = true;
        }
        if self.connected() {
            if matches!(route, WorkspaceRoute::Today | WorkspaceRoute::Inbox) {
                self.refresh_studio_review_queue();
            }
            match route {
                WorkspaceRoute::Actors => self.open_actor_catalog_from_library(tx),
                WorkspaceRoute::Vigil => self.open_vigil_destination(tx),
                WorkspaceRoute::Bbk => self.open_bbk_destination(tx),
                WorkspaceRoute::Assistant => self.open_general_assistant_route(tx),
                WorkspaceRoute::Studio => {
                    self.refresh_studio_workspace();
                    self.restore_studio_scroll(tx);
                }
                _ => {}
            }
        }
        if route == WorkspaceRoute::Inbox {
            self.open_triage(tx);
        }
        if from_areas {
            tx.focus("workspace-areas", tx.focus_visible());
        } else if from_sidebar {
            tx.focus(nav_key, tx.focus_visible());
        }
    }

    /// Select a visible production route from an effects-disabled fixture.
    #[doc(hidden)]
    pub fn fixture_open_review_workspace(&mut self, route: &str) -> bool {
        if !self.fixture {
            return false;
        }
        let route = match route {
            "inbox" => WorkspaceRoute::Inbox,
            "vigil" => WorkspaceRoute::Vigil,
            "assistant" => WorkspaceRoute::Assistant,
            _ => return false,
        };
        self.open_workspace_route(route, &mut Tx::default());
        true
    }

    pub(crate) fn set_workspace_return(&mut self, route: WorkspaceRoute, focus: String) {
        self.workspace_return = Some(ReturnRoute {
            route,
            focus,
            authority: self.origin_revision(),
        });
    }

    pub(crate) fn return_to_workspace_route(&mut self, tx: &mut Tx) {
        let Some(point) = self.workspace_return.take() else {
            return;
        };
        if point.authority == self.origin_revision() {
            self.preserve_suspended_inbox(|state| state.open_workspace_route(point.route, tx));
            tx.scroll_into_view(point.focus.as_str());
            tx.focus(point.focus, tx.focus_visible());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_splits_only_when_the_actual_content_fits() {
        use WorkspacePanes::*;
        for (window, workspace, expected) in [
            (959.0, 959.0, FocusedInspector),
            (960.0, 796.0, ResultAndInspector),
            (1279.0, 1100.0, ResultAndInspector),
            (1280.0, 1007.0, ResultAndInspector),
            (1280.0, 1008.0, All),
        ] {
            assert_eq!(WorkspacePanes::measure(window, workspace, true), expected);
        }
    }

    #[test]
    fn layout_reserves_a_result_body_and_uses_a_focused_inspector_on_compact_windows() {
        assert_eq!(
            WorkspacePanes::measure(640.0, 640.0, false),
            WorkspacePanes::Result
        );
        assert_eq!(
            WorkspacePanes::measure(959.0, 959.0, true),
            WorkspacePanes::FocusedInspector
        );
        assert_eq!(
            WorkspacePanes::measure(960.0, 760.0, true),
            WorkspacePanes::FocusedInspector
        );
        assert_eq!(
            WorkspacePanes::measure(1100.0, 900.0, true),
            WorkspacePanes::ResultAndInspector
        );
        assert_eq!(
            WorkspacePanes::measure(1280.0, 1080.0, true),
            WorkspacePanes::All
        );
    }
}
