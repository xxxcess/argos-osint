//! The native command palette. Results resolve to typed destinations and source identities.

use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::studio::FindingRef;
use rune::El;
use rune::Key;
use rune::KeyEvent;
use rune::TextEdit;
use rune::Transition;
use rune::Tx;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::app::{Load, Page};
use crate::material;
use crate::material::GlassSurface;
use crate::theme;
use crate::workspace_navigation::WorkspaceRoute;
use crate::State;

const MAX_ROWS: usize = 24;
const MAX_RECORDS_PER_SOURCE: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Command {
    Go(WorkspaceRoute),
    Dataset(DatasetKey),
    Actor(String, u64),
    Job(String),
    Finding(FindingRef),
    OpenActorMaintenance,
    SetupGateway,
    OpenSettings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub command: Command,
    pub group: &'static str,
    pub label: String,
    qualifier: &'static str,
}

impl Entry {
    fn record(command: Command, qualifier: &'static str, label: impl Into<String>) -> Self {
        Self {
            command,
            group: "Records",
            label: label.into(),
            qualifier,
        }
    }

    fn action(command: Command, label: &str) -> Self {
        Self {
            command,
            group: "Commands & Actions",
            label: label.to_owned(),
            qualifier: "",
        }
    }
}

fn entries(connected: bool) -> Vec<Entry> {
    let mut entries = vec![
        Entry::action(Command::SetupGateway, "Workstation Setup"),
        Entry::action(Command::OpenSettings, "Settings"),
    ];
    if connected {
        entries.push(Entry::action(
            Command::OpenActorMaintenance,
            "Actor Maintenance",
        ));
    }
    entries.extend(
        WorkspaceRoute::WORK
            .into_iter()
            .chain(WorkspaceRoute::LIBRARY)
            .chain([WorkspaceRoute::Jobs])
            .chain(WorkspaceRoute::SYSTEM)
            .map(|route| Entry {
                command: Command::Go(route),
                group: "Navigation",
                label: route.title().to_owned(),
                qualifier: "",
            }),
    );
    entries
}

/// Entries whose label, group, or search keyword contains every typed word. Prefer visible names before metadata.
pub(crate) fn filter(all: Vec<Entry>, query: &str) -> Vec<Entry> {
    let words: Vec<String> = query
        .split_whitespace()
        .take(8)
        .map(str::to_lowercase)
        .collect();
    let mut matches: Vec<_> = all
        .into_iter()
        .filter(|entry| {
            let mut haystack =
                format!("{} {} {}", entry.label, entry.group, entry.qualifier).to_lowercase();
            match entry.command {
                Command::Go(WorkspaceRoute::Actors) => haystack.push_str(" search"),
                Command::Go(WorkspaceRoute::Studio) => {
                    haystack.push_str(" data datasets collections import ingest csv")
                }
                Command::Go(WorkspaceRoute::Today) => haystack.push_str(" home status"),
                Command::Go(WorkspaceRoute::Tools) => haystack.push_str(" box"),
                Command::Go(WorkspaceRoute::Jobs) => haystack.push_str(" logs"),
                Command::SetupGateway => haystack.push_str(" gateway backend folder"),
                _ => {}
            }
            words.iter().all(|word| haystack.contains(word))
        })
        .collect();
    if !words.is_empty() {
        let phrase = words.join(" ");
        matches.sort_by_cached_key(|entry| {
            let label = entry.label.to_lowercase();
            if label == phrase {
                0
            } else if label.starts_with(&phrase) {
                if matches!(entry.command, Command::Go(_)) {
                    1
                } else {
                    2
                }
            } else if words.iter().all(|word| label.contains(word)) {
                3
            } else {
                4
            }
        });
    }
    matches.truncate(MAX_ROWS);
    matches
}

#[derive(Default)]
pub struct CommandPanel {
    pub(crate) open: bool,
    pub(crate) query: TextEdit,
    pub(crate) active: usize,
    return_focus: Option<String>,
    authority: u64,
}

impl CommandPanel {
    pub(crate) fn close(&mut self) {
        self.open = false;
        self.query = TextEdit::new("");
        self.active = 0;
        self.return_focus = None;
    }

    /// Move the highlight, wrapping at both ends. An empty list keeps it at 0.
    pub(crate) fn step(&mut self, delta: isize, len: usize) {
        if len == 0 {
            self.active = 0;
            return;
        }
        let len = len as isize;
        self.active = (self.active as isize + delta).rem_euclid(len) as usize;
    }
}

impl State {
    fn command_entries(&self) -> Vec<Entry> {
        if self.startup.active() {
            return filter(
                entries(false)
                    .into_iter()
                    .filter(|entry| {
                        matches!(
                            &entry.command,
                            Command::SetupGateway | Command::OpenSettings
                        )
                    })
                    .collect(),
                &self.commands.query.text,
            );
        }
        let mut all = if self.commands.query.text.trim().is_empty() {
            Vec::new()
        } else {
            self.command_records()
        };
        all.extend(entries(self.connected()));
        filter(all, &self.commands.query.text)
    }

    fn command_records(&self) -> Vec<Entry> {
        if !self.connected() {
            return Vec::new();
        }
        let mut records = Vec::new();
        if self.analysis_supported() {
            if let Load::Ready(datasets) = &self.analysis.datasets {
                records.extend(
                    datasets
                        .iter()
                        .filter(|dataset| !matches!(dataset.key, DatasetKey::Bbk { .. }))
                        .take(MAX_RECORDS_PER_SOURCE)
                        .map(|dataset| {
                            Entry::record(
                                Command::Dataset(dataset.key.clone()),
                                "Dataset",
                                &dataset.title,
                            )
                        }),
                );
            }
            records.extend(
                self.studio_finding_targets()
                    .into_iter()
                    .filter(|(finding, _)| !matches!(finding.dataset, DatasetKey::Bbk { .. }))
                    .take(MAX_RECORDS_PER_SOURCE)
                    .map(|(finding, title)| {
                        Entry::record(Command::Finding(finding), "Finding", title)
                    }),
            );
        }
        if self.search_available() && self.permission(Permission::ReadBackend) {
            let search_hits = match &self.brain.results {
                Load::Ready(results) => results.rows.as_slice(),
                _ => &[],
            };
            let mut seen = std::collections::BTreeSet::new();
            records.extend(
                search_hits
                    .iter()
                    .chain(&self.actor_catalog.rows)
                    .take(MAX_RECORDS_PER_SOURCE)
                    .filter(|hit| seen.insert(&hit.actor_id))
                    .map(|hit| {
                        Entry::record(
                            Command::Actor(hit.actor_id.clone(), hit.projection_revision),
                            "Actor",
                            hit.label.clone(),
                        )
                    }),
            );
        }
        if self.permission(Permission::ReadWorkstationActivity)
            && self.registration.context.as_ref().is_some_and(|context| {
                self.scoped_jobs
                    .bound_to(context, self.connection.epoch, self.origin_revision())
            })
        {
            records.extend(
                self.scoped_jobs
                    .iter_rows()
                    .take(MAX_RECORDS_PER_SOURCE)
                    .map(|job| {
                        Entry::record(Command::Job(job.id.clone()), "Job", job.display_name())
                    }),
            );
        }
        records
    }

    /// Whether any active page confirmation dialog is currently pending.
    /// Commands defers instead of layering over or dismissing pending confirmations.
    pub(crate) fn has_active_confirmation_dialog(&self) -> bool {
        self.maintenance.actor_seed_wizard_open()
            || self.confirm_maintenance_dialog
            || self.maintenance.confirmation.is_some()
            || self.configuration.confirmation.is_some()
            || self.transfer.confirmation.is_some()
            || self.submissions.tools.confirmation.is_some()
            || self.job_actions.confirmation.is_some()
            || self.workspaces.confirmation.is_some()
            || self.rebind.confirmation.is_some()
            || self.connection_profiles.confirmation.is_some()
    }

    /// Open from Cmd/Ctrl+K while keeping the underlying route and its anchors.
    pub(crate) fn open_command_panel(&mut self) {
        if (self.startup.active() && !self.venture.open)
            || self.has_active_confirmation()
            || self.venture_search_blocked()
        {
            return;
        }
        if !self.settings_window.installed() {
            self.settings_open = false;
        }
        self.workspace_areas_open = false;
        self.workstation_menu = None;
        self.host_pulse_open = false;
        self.clear_venture_context_for_search();
        if !self.general_assistant_inline() {
            self.inbox.open = false;
        }
        let mut query = TextEdit::new("");
        query.focused = true;
        self.commands.query = query;
        self.commands.active = 0;
        self.commands.open = true;
        self.commands.authority = self.origin_revision();
    }

    pub(crate) fn open_command_panel_from(&mut self, tx: &mut Tx) {
        self.open_command_panel();
        if self.commands.open {
            self.commands.return_focus = tx.focused().map(str::to_owned);
        }
    }

    pub(crate) fn dismiss_command_panel(&mut self, tx: &mut Tx) {
        let focus = self
            .commands
            .return_focus
            .take()
            .unwrap_or_else(|| self.shell_focus_anchor().to_owned());
        self.commands.close();
        tx.focus(focus, tx.focus_visible());
    }

    fn run_command(&mut self, command: Command, tx: &mut Tx) {
        if !self.commands.open
            || self.has_active_confirmation()
            || self.commands.authority != self.origin_revision()
        {
            return;
        }
        let authorized = match &command {
            Command::Go(_) | Command::SetupGateway | Command::OpenSettings => true,
            Command::OpenActorMaintenance => self.connected(),
            _ => self
                .command_records()
                .iter()
                .any(|entry| entry.command == command),
        };
        if !authorized {
            return;
        }
        let from = self.workspace_route();
        let opener = self
            .commands
            .return_focus
            .clone()
            .unwrap_or_else(|| self.shell_focus_anchor().to_owned());
        self.dismiss_command_panel(tx);
        if self.venture.open && !matches!(&command, Command::OpenSettings) {
            self.return_to_workstation(tx);
        }
        match command {
            Command::Go(route) => self.open_workspace_route(route, tx),
            Command::SetupGateway => self.open_workstation_setup(tx),
            Command::OpenSettings => self.open_workstation_settings(),
            Command::OpenActorMaintenance => self.navigate_destination(Page::Seed, tx),
            Command::Dataset(dataset) => {
                self.open_analysis_profile(dataset, tx);
                self.set_workspace_return(from, opener);
            }
            Command::Actor(id, _) => {
                self.open_workspace_route(WorkspaceRoute::Actors, tx);
                self.set_workspace_return(from, opener);
                self.open_actor_record(id, None);
            }
            Command::Job(id) => {
                self.open_workspace_route(WorkspaceRoute::Jobs, tx);
                self.set_workspace_return(from, opener);
                self.open_job(&id);
            }
            Command::Finding(finding) => self.open_studio_finding(finding, tx),
        }
    }

    fn run_active_command(&mut self, tx: &mut Tx) {
        let entries = self.command_entries();
        if let Some(entry) = entries.get(self.commands.active) {
            self.run_command(entry.command.clone(), tx);
        }
    }
}

/// Keys inside the search field: arrows move, Enter runs the highlighted row.
fn on_field_key(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let len = state.command_entries().len();
    match event.key {
        Key::Down | Key::Up => {
            let delta = if event.key == Key::Down { 1 } else { -1 };
            state.commands.step(delta, len);
            if len > 0 {
                tx.scroll_into_view(format!("command-{}", state.commands.active));
            }
        }
        Key::Enter if !state.commands.query.is_composing() && !tx.key_repeat() => {
            state.run_active_command(tx)
        }
        _ => return false,
    }
    true
}

/// The command overlay, pushed to `layers` while it is open. It keeps the modal contract of a
/// dialog (focus trap, inert background, Escape and outside press close it) but draws its own
/// panel so it can sit on glass.
pub(crate) fn view(
    state: &State,
    kit: &Kit,
    preferences: ViewPreferences,
    narrow: bool,
    height: f32,
    layers: &mut Vec<El>,
) {
    if !state.commands.open || state.has_active_confirmation_dialog() {
        return;
    }
    let entries = state.command_entries();
    let search = rune_kit::TextInput::new(&state.commands.query)
        .label("Search Workstation")
        .placeholder("Search or jump to Workstation data and views")
        .on_edit(|state: &mut State| &mut state.commands.query)
        .on_change(|state: &mut State, _| state.commands.active = 0)
        .on_key(on_field_key)
        .build(kit)
        .key("command-search")
        .w_full();
    let mut list = rune::col().key("command-list").w_full().gap(2.0);
    let mut group = "";
    for (index, entry) in entries.iter().enumerate() {
        if entry.group != group {
            group = entry.group;
            list = list.child(
                rune::text(group.to_uppercase())
                    .font(kit.ty.text_xsmall_medium)
                    .color(kit.c.text_faint)
                    .px(8.0)
                    .pt(8.0),
            );
        }
        let command = entry.command.clone();
        let badge = match &command {
            Command::Go(route) => route.shortcut_hint(),
            Command::SetupGateway | Command::OpenActorMaintenance | Command::OpenSettings => {
                String::new()
            }
            _ => format!("{} · Inspect", entry.qualifier),
        };
        let active = index == state.commands.active;
        list = list.child(
            rune::row()
                .key(format!("command-{index}"))
                .w_full()
                .px(8.0)
                .py(7.0)
                .radius(6.0)
                .fill(if active {
                    theme::hex(theme::SELECTION_SURFACE)
                } else {
                    theme::hex(theme::SURFACE)
                })
                .hover(theme::hex(theme::SURFACE_ELEVATED))
                .press(theme::hex(theme::SELECTION_SURFACE))
                .role("button")
                .label(entry.label.clone())
                .on_press_tx(move |state: &mut State, tx| state.run_command(command.clone(), tx))
                .child(
                    rune::text(entry.label.clone())
                        .font(kit.ty.small_medium)
                        .color(theme::hex(theme::TEXT_PRIMARY))
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .children((!badge.is_empty()).then(|| crate::views::quiet(badge, kit))),
        );
    }
    if entries.is_empty() {
        list = list.child(
            rune::text("No matching command.")
                .key("command-empty")
                .font(kit.ty.small)
                .color(theme::hex(theme::TEXT_MUTED))
                .padding(8.0),
        );
    }
    let close = rune_kit::IconButton::new(kit.glyph.close)
        .variant(rune_kit::IconButtonVariant::Ghost)
        .label("Close")
        .on_press_tx(State::dismiss_command_panel)
        .build(kit)
        .key("close")
        .size(20.0, 20.0)
        .mt(-2.0)
        .mr(-2.0);
    let header = rune::row()
        .key("header")
        .w_full()
        .padding(16.0)
        .items_start()
        .child(
            rune::col().grow(1.0).child(
                rune::text("Jump to Workstation")
                    .font(kit.ty.ui_medium.lh(16.0))
                    .color(kit.c.text_base),
            ),
        )
        .child(material::glass_control(close, preferences));
    // Keep the header and search field fixed. Reserve room for both, body
    // padding and the overlay margins before sizing the scrollable results.
    let results = rune_kit::popover::fit_scroll(list).max_h((height - 152.0).max(64.0));
    let body = rune::col()
        .key("body")
        .w_full()
        .px(16.0)
        .pb(16.0)
        .gap(10.0)
        .child(material::glass_control(search, preferences))
        .child(results);
    let mut panel = rune::col()
        .key("command-panel-dialog")
        .role("dialog")
        .label("Jump to Workstation")
        .w_full()
        .max_w(460.0)
        .radius(10.0)
        .child(header)
        .child(body)
        .transition(crate::app::surface_transition(
            preferences.reduced_motion,
            Transition::offset(0.0, -6.0),
        ))
        .instant_changes()
        .token_motion(kit.motion.overlay);
    for shadow in kit.shadow_layers(&kit.elevation.overlay) {
        panel = panel.box_shadow(shadow);
    }
    let panel = material::glass(panel, GlassSurface::Overlay, preferences)
        .focus_return(
            state
                .commands
                .return_focus
                .as_deref()
                .unwrap_or_else(|| state.shell_focus_anchor()),
        )
        .modal(true, |state: &mut State| state.commands.close())
        .modal_click_outside(true);
    layers.push(
        rune::el()
            .key("command-panel-scrim")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(if narrow {
                kit.c.scrim.alpha(kit.c.scrim.a.max(0.52))
            } else {
                kit.c.scrim
            })
            .transition(if preferences.reduced_motion {
                Transition::none()
            } else {
                Transition::opacity()
            })
            .token_motion(kit.motion.overlay)
            .a11y_hidden(),
    );
    layers.push(
        rune::el()
            .key("command-panel-layer")
            .transition(if preferences.reduced_motion {
                Transition::none()
            } else {
                Transition::identity()
            })
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .padding(16.0)
            .center()
            .child(panel),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|entry| entry.label.as_str()).collect()
    }

    #[test]
    fn disconnected_keeps_areas_discoverable_and_omits_maintenance_actions() {
        let all = entries(false);
        assert!(labels(&all).contains(&"Workstation Setup"));
        assert!(!labels(&all).contains(&"Actor Maintenance"));
        for route in WorkspaceRoute::WORK {
            assert!(all.iter().any(|entry| entry.command == Command::Go(route)));
        }
    }

    #[test]
    fn filtering_matches_labels_groups_and_keywords() {
        let all = entries(true);
        for connected in [false, true] {
            assert_eq!(labels(&filter(entries(connected), "Act"))[0], "Actors");
            assert_eq!(labels(&filter(entries(connected), "roles")), ["Roles"]);
            for query in ["vigil", "bbk"] {
                assert!(filter(entries(connected), query).is_empty());
            }
        }
        assert_eq!(
            labels(&filter(all.clone(), "actor maintenance"))[0],
            "Actor Maintenance"
        );
        assert_eq!(labels(&filter(all.clone(), "job logs")), ["Jobs"]);
        assert!(filter(all.clone(), "run any shell command").is_empty());
        assert_eq!(filter(all.clone(), "").len(), all.len());
        assert_eq!(
            labels(&filter(all.clone(), "navigation search")),
            ["Actors"]
        );
        assert!(filter(all, "navigation nonsense").is_empty());
    }

    #[test]
    fn app_datasets_are_only_listed_in_studio() {
        use fleetworks_contracts::analysis::{DatasetRef, DATASET_ANALYSIS_FEATURE};

        let mut state = crate::tests::registered_fixture();
        state.backend_kind = fleetworks_workstation::native::BackendKind::Local;
        state
            .connection
            .capabilities
            .as_mut()
            .unwrap()
            .features
            .push(DATASET_ANALYSIS_FEATURE.to_owned());
        let dataset =
            |key, name: &str| DatasetRef::new(key, name.to_owned(), "v1".into(), vec!["id".into()]);
        state.analysis.datasets = Load::Ready(vec![
            dataset(DatasetKey::Bbk { session_id: None }, "Battle history"),
            dataset(DatasetKey::Actors, "Actor catalog"),
        ]);
        let records = state.command_records();
        assert!(labels(&records).contains(&"Actor catalog"));
        assert!(!labels(&records).contains(&"Battle history"));
    }

    #[test]
    fn arrows_wrap_and_an_empty_list_stays_put() {
        let mut panel = CommandPanel::default();
        panel.step(1, 3);
        panel.step(1, 3);
        assert_eq!(panel.active, 2);
        panel.step(1, 3);
        assert_eq!(panel.active, 0);
        panel.step(-1, 3);
        assert_eq!(panel.active, 2);
        panel.step(1, 0);
        assert_eq!(panel.active, 0);
    }

    #[test]
    fn keyboard_command_search_navigates_and_escape_returns_to_the_shell() {
        use rune::Env;
        use rune::Mods;
        use rune::Runtime;

        for size in [(640.0, 480.0), (1280.0, 800.0), (1364.0, 1024.0)] {
            let mut runtime = Runtime::new(
                crate::tests::registered_fixture(),
                crate::app::view,
                size,
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.on_key = crate::app::spec().on_key;
            runtime.frame(0.0);
            let open = || KeyEvent {
                key: Key::Command('k'),
                mods: Mods {
                    cmd: true,
                    ..Mods::default()
                },
            };
            runtime.key(open());
            runtime.frame(1.0 / 60.0);
            assert!(runtime.find("command-panel-dialog").is_some());
            let close = runtime
                .elements()
                .into_iter()
                .find(|element| {
                    element.path.ends_with("command-panel-dialog/header/close") && !element.exiting
                })
                .expect("command panel close button");
            let [x, y, w, h] = close.rect;
            assert_eq!(close.visible, close.rect);
            assert!(
                x >= 0.0 && y >= 0.0 && w > 0.0 && h > 0.0 && x + w <= size.0 && y + h <= size.1,
                "close button {:?} outside {size:?}",
                close.rect
            );
            runtime.paste("jobs logs");
            runtime.frame(1.0 / 60.0);
            assert_eq!(runtime.state.commands.query.text, "jobs logs");
            assert_eq!(runtime.state.command_entries().len(), 1);
            runtime.key(KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            });
            runtime.frame(1.0 / 60.0);
            assert_eq!(runtime.state.page, Page::Jobs);
            assert!(!runtime.state.commands.open);
            assert!(runtime.state.commands.query.text.is_empty());

            runtime.key(open());
            runtime.frame(1.0 / 60.0);
            assert!(runtime.state.commands.open);
            runtime.key(KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            });
            runtime.frame(1.0 / 60.0);
            assert!(!runtime.state.commands.open);
            assert_eq!(runtime.state.page, Page::Jobs);
        }
    }

    #[test]
    fn running_a_command_closes_the_panel_and_navigates_without_starting_work() {
        let mut state = crate::tests::registered_fixture();
        state.open_command_panel();
        assert!(state.commands.open);
        state.run_command(Command::OpenActorMaintenance, &mut Tx::default());
        assert!(!state.commands.open);
        assert_eq!(state.page, Page::Seed);
        assert!(state.maintenance.confirmation.is_none());
        state.open_command_panel();
        state.run_command(Command::SetupGateway, &mut Tx::default());
        assert!(state.startup.active());
        assert!(state.connected());
        assert!(!state.settings_open);
    }

    #[test]
    fn opening_takes_the_overlay_from_settings_and_the_inbox() {
        let mut state = crate::tests::registered_fixture();
        state.settings_open = true;
        state.inbox.open = true;
        state.open_command_panel();
        assert!(!state.settings_open);
        assert!(!state.inbox.open);
        assert!(state.commands.open);
    }

    #[test]
    fn opening_is_deferred_while_a_page_confirmation_dialog_is_pending() {
        let mut state = crate::tests::registered_fixture();
        state.confirm_maintenance_dialog = true;
        state.open_command_panel();
        assert!(!state.commands.open);
        assert!(state.confirm_maintenance_dialog);

        state.confirm_maintenance_dialog = false;
        state.open_command_panel();
        assert!(state.commands.open);
    }

    #[test]
    fn real_view_opens_filters_and_runs_from_the_keyboard_and_pointer() {
        let mut state = crate::tests::registered_fixture();
        state.page = Page::Workstation;
        let mut runtime = rune::Runtime::new(
            state,
            crate::app::view,
            (1280.0, 800.0),
            rune::Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        assert!(runtime.find("command-open").is_none());
        assert!(runtime.find("command-list").is_none());

        runtime.update(|state, _| state.open_command_panel());
        runtime.frame(1.0 / 60.0);
        runtime.frame(2.0 / 60.0);
        assert!(runtime.find("command-search").is_some());
        assert!(runtime.find("command-panel-dialog").is_some());
        assert!(runtime.find("command-panel-scrim").is_some());
        assert!(runtime.find("close").is_some());
        assert!(runtime.find("command-0").is_some());

        let (x, y) = runtime.find("command-search").expect("search field");
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.update(|state, _| {
            state.commands.query = TextEdit::new("jobs");
            state.commands.active = 0;
        });
        runtime.frame(3.0 / 60.0);
        assert!(runtime.find("command-1").is_none());
        let (x, y) = runtime.find("command-0").expect("filtered row");
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        runtime.frame(4.0 / 60.0);
        assert!(!runtime.state.commands.open);
        assert_eq!(runtime.state.page, Page::Jobs);
    }

    #[test]
    fn opening_the_panel_puts_keyboard_focus_in_the_filter_without_a_click() {
        let mut runtime = rune::Runtime::new(
            crate::tests::registered_fixture(),
            crate::app::view,
            (1280.0, 800.0),
            rune::Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        let focused_filter = |runtime: &rune::Runtime<State>| {
            runtime.elements().iter().any(|element| {
                element.focused
                    && element.key.as_deref() == Some("input")
                    && element.path.contains("command-search")
            })
        };
        runtime.frame(0.0);
        assert!(!focused_filter(&runtime));
        for opening in 0..2 {
            runtime.update(|state, _| state.open_command_panel());
            for step in 1..5 {
                runtime.frame(f64::from(opening * 10 + step) / 60.0);
            }
            assert!(
                focused_filter(&runtime),
                "the filter has focus after opening {opening}"
            );
            assert!(runtime.state.commands.query.focused);
            runtime.update(|state, _| state.commands.close());
            runtime.frame(f64::from(opening * 10 + 6) / 60.0);
            assert!(!runtime.state.commands.query.focused);
        }
    }

    #[test]
    fn navigation_dossier_and_command_motion_preserve_the_shell_and_accept_input() {
        for reduced_motion in [false, true] {
            let mut state = crate::tests::registered_fixture();
            state.page = Page::Workstation;
            let mut runtime = rune::Runtime::new(
                state,
                crate::app::view,
                (1280.0, 800.0),
                rune::Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.set_system_reduced_motion(reduced_motion);
            runtime.on_key = crate::app::spec().on_key;
            runtime.frame(0.0);

            let assert_entrance = |runtime: &rune::Runtime<State>, key| {
                let (_, opacity) = runtime.presented(key).expect("surface is mounted");
                if reduced_motion {
                    assert_eq!(opacity, 1.0, "{key} appears whole under reduced motion");
                } else {
                    assert!(opacity > 0.0 && opacity < 1.0, "{key} fades in: {opacity}");
                }
            };
            let stable_shell = runtime.presented("app-shell").expect("connected shell");
            runtime.update(|state, tx| {
                state.navigate_destination(Page::Brain, tx);
                state.fixture_show_actor_search();
                state.brain.results =
                    crate::app::Load::Ready(crate::tests::brain_search_response_fixture());
            });
            runtime.frame(0.0);
            assert_entrance(&runtime, "screen-brain");
            let (x, y) = runtime.find("actor-hit-first").expect("incoming result");
            assert!(
                runtime.element_at_in("actor-hit-first", x, y).is_some(),
                "the incoming page accepts pointer input during its entrance"
            );
            assert!(
                runtime
                    .presented("screen-workstation")
                    .is_none_or(|(_, opacity)| opacity == 0.0),
                "the outgoing page is no longer painted"
            );
            assert_eq!(runtime.presented("app-shell"), Some(stable_shell));
            for _ in 0..24 {
                runtime.frame(1.0 / 60.0);
            }

            assert!(runtime.find("actor-hit-first").is_some());
            runtime.update(|state, _| state.toggle_actor(0));
            runtime.frame(1.0 / 60.0);
            let (bounds, _) = runtime
                .presented("actor-dossier")
                .expect("actor dossier mounts");
            assert!(bounds[2] > 0.0 && bounds[3] > 0.0);
            let Load::Ready(results) = &runtime.state.brain.results else {
                panic!("actor results")
            };
            assert_eq!(
                runtime.state.brain.selected_actor.as_deref(),
                Some(results.rows[0].actor_id.as_str())
            );
            assert!(runtime.find("actor-hit-first").is_some());
            for _ in 0..24 {
                runtime.frame(1.0 / 60.0);
            }
            let settled = runtime
                .presented("actor-dossier")
                .expect("settled dossier")
                .1;
            runtime.update(|state, _| {
                state
                    .brain
                    .complete_dossier(state.brain.detail_revision, Err("Gateway busy".into()));
            });
            runtime.frame(0.0);
            assert!(runtime.find("dossier-retry").is_some());
            let (_, opacity) = runtime.presented("actor-dossier").unwrap();
            assert!(
                opacity + 0.001 >= settled,
                "a response does not reset the current reveal ({settled} to {opacity})"
            );
            assert!(runtime.find("actor-hit-first").is_some());

            runtime.key(KeyEvent {
                key: Key::Command('k'),
                mods: rune::Mods {
                    ctrl: true,
                    ..rune::Mods::default()
                },
            });
            runtime.frame(0.0);
            assert_entrance(&runtime, "command-panel-dialog");
            runtime.key(KeyEvent {
                key: Key::Text("jobs".into()),
                mods: rune::Mods::default(),
            });
            runtime.frame(0.0);
            assert_eq!(runtime.state.commands.query.text, "jobs");
            assert_eq!(runtime.presented("app-shell"), Some(stable_shell));
        }
    }

    #[test]
    fn shell_controls_fit_and_palette_restores_its_trigger_at_supported_widths() {
        let height = 800.0;
        for width in [640.0, 959.0, 960.0, 1180.0, 1440.0] {
            let mut runtime = rune::Runtime::new(
                crate::tests::registered_fixture(),
                crate::app::view,
                (width, height),
                rune::Env::new(true, 1.0),
            );
            runtime.set_system_reduced_motion(true);
            runtime.on_key = crate::app::spec().on_key;
            runtime.frame(0.0);
            runtime.frame(0.1);
            let bounds = |runtime: &rune::Runtime<State>, key| {
                let element = runtime
                    .elements()
                    .into_iter()
                    .find(|element| element.key.as_deref() == Some(key) && !element.exiting)
                    .unwrap_or_else(|| panic!("missing {key} at {width}"));
                assert_eq!(element.rect, element.visible, "{key} at {width}");
                let [left, top, control_width, control_height] = element.rect;
                assert!(
                    left >= 0.0
                        && top >= 0.0
                        && control_width > 0.0
                        && control_height > 0.0
                        && left + control_width <= width
                        && top + control_height <= height,
                    "{key} is outside the viewport at {width}: {:?}",
                    element.rect
                );
                element.rect
            };
            let search = bounds(&runtime, "workspace-command-trigger");
            let backend = bounds(&runtime, crate::views::WORKSTATION_FOLDER_TOGGLE);
            let bell = bounds(&runtime, "inbox-toggle");
            let header = bounds(&runtime, "toolbar");
            let tabs = bounds(&runtime, "workspace-navigation");
            let rail = bounds(&runtime, "venture-actions");
            assert!(
                bell[1] + bell[3] <= search[1],
                "Inbox overlaps Search at {width}"
            );
            assert!(
                search[1] + search[3] <= backend[1],
                "Search overlaps the backend control at {width}"
            );
            assert!((tabs[0] + tabs[2] / 2.0 - width / 2.0).abs() < 1.0);
            assert!((rail[1] + rail[3] / 2.0 - (height + header[3]) / 2.0).abs() < 1.0);
            let x = search[0] + search[2] / 2.0;
            let y = search[1] + search[3] / 2.0;
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            runtime.frame(0.2);
            assert!(runtime.state.commands.open);
            runtime.key(KeyEvent {
                key: Key::Escape,
                mods: rune::Mods::default(),
            });
            runtime.frame(0.3);
            assert!(!runtime.state.commands.open);
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some("workspace-command-trigger") && element.focused
            }));
        }
    }

    #[test]
    fn home_search_and_backend_disclosure_share_the_workstation_rail() {
        let mut state = crate::tests::registered_fixture();
        state.fixture_venture("applications");
        let mut runtime = rune::Runtime::new(
            state,
            crate::app::view,
            (640.0, 480.0),
            rune::Env::new(true, 1.0),
        );
        runtime.set_system_reduced_motion(true);
        runtime.on_key = crate::app::spec().on_key;
        runtime.poll = crate::app::spec().poll;
        runtime.frame(0.0);
        runtime.frame(0.05);
        let (x, y) = runtime
            .find(crate::views::WORKSTATION_FOLDER_TOGGLE)
            .unwrap();
        runtime.pointer_move(x, y);
        runtime.frame(0.1);
        let (option_x, option_y) = runtime.find("workstation-folder-choose").unwrap();
        runtime.pointer_move(option_x, option_y);
        runtime.frame(0.35);
        assert!(runtime.find("workstation-status-actions").is_some());
        runtime.pointer_move(80.0, 80.0);
        runtime.frame(0.01);
        runtime.frame(0.2);
        assert!(runtime.find("workstation-status-actions").is_none());

        let home_rail = runtime.presented("venture-actions").unwrap().0;
        let (search_x, search_y) = runtime.find("workspace-command-trigger").unwrap();
        runtime.pointer_down(search_x, search_y);
        runtime.pointer_up(search_x, search_y);
        runtime.frame(0.7);
        assert!(runtime.find("command-panel-dialog").is_some());
        runtime.update(|state, tx| state.run_command(Command::Go(WorkspaceRoute::Studio), tx));
        runtime.frame(0.8);
        runtime.frame(0.9);
        assert!(!runtime.state.venture.open);
        assert_eq!(runtime.state.workspace_route(), WorkspaceRoute::Studio);
        assert_eq!(runtime.presented("venture-actions").unwrap().0, home_rail);
    }

    #[test]
    fn typing_in_the_same_frame_as_ctrl_k_open_is_preserved() {
        let mut state = crate::tests::registered_fixture();
        state.page = Page::Workstation;
        let mut runtime = rune::Runtime::new(
            state,
            crate::app::view,
            (1280.0, 800.0),
            rune::Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.on_key = crate::app::spec().on_key;
        runtime.frame(0.0);

        runtime.key(KeyEvent {
            key: Key::Command('k'),
            mods: rune::Mods {
                ctrl: true,
                ..rune::Mods::default()
            },
        });
        // Rune must route the first character to the newly opened editor,
        // even when the shortcut and that character arrive in one frame.
        runtime.key(KeyEvent {
            key: Key::Text("d".into()),
            mods: rune::Mods::default(),
        });
        runtime.frame(4.0 / 60.0);
        assert_eq!(runtime.state.commands.query.text, "d");
        runtime.key(KeyEvent {
            key: Key::Text("ata".into()),
            mods: rune::Mods::default(),
        });
        runtime.frame(5.0 / 60.0);
        assert_eq!(runtime.state.commands.query.text, "data");
        assert!(runtime.find("command-0").is_some());
        assert!(runtime.find("command-1").is_none());
        runtime.key(KeyEvent {
            key: Key::Enter,
            mods: rune::Mods::default(),
        });
        runtime.frame(6.0 / 60.0);
        assert!(!runtime.state.commands.open);
        assert_eq!(runtime.state.page, Page::Brain);
    }
}
