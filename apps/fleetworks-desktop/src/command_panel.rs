//! The native command panel: a typed list of known navigation and utility actions.
//!
//! Cmd/Ctrl+K opens it. It filters a fixed list, never runs arbitrary text,
//! and never starts work: an action that could accept work (seed, index, train) only navigates to
//! the page whose existing review step owns it. Only this panel owns the overlay while it is open.

use rune::El;
use rune::Key;
use rune::KeyEvent;
use rune::TextEdit;
use rune::Transition;
use rune::Tx;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::app::Page;
use crate::material;
use crate::material::GlassSurface;
use crate::theme;
use crate::State;

/// Rows shown at once. The list is fixed and small, so this is a safety bound.
const MAX_ROWS: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Command {
    Go(Page),
    SetupGateway,
    OpenSettings,
    OpenInbox,
    ToggleAssistant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub command: Command,
    pub group: &'static str,
    pub label: String,
}

/// Every known action for the current connection. Nothing here takes free-form input.
fn entries(connected: bool, assistant_enabled: bool, inbox_available: bool) -> Vec<Entry> {
    let mut out = vec![Entry {
        command: Command::Go(Page::Workstation),
        group: "Go to",
        label: Page::Workstation.title().to_owned(),
    }];
    if connected {
        for page in Page::ALL {
            out.push(Entry {
                command: Command::Go(page),
                group: "Go to",
                label: page.title().to_owned(),
            });
        }
    }
    out.push(Entry {
        command: Command::SetupGateway,
        group: "Connection",
        label: "Workstation Setup".to_owned(),
    });
    out.push(Entry {
        command: Command::OpenSettings,
        group: "App",
        label: "Settings".to_owned(),
    });
    if inbox_available {
        out.push(Entry {
            command: Command::OpenInbox,
            group: "App",
            label: "Open Inbox".to_owned(),
        });
    }
    if assistant_enabled && connected {
        out.push(Entry {
            command: Command::ToggleAssistant,
            group: "App",
            label: "Show or hide Assistant".to_owned(),
        });
    }
    out
}

/// Entries whose label, group, or search keyword contains every typed word, in list order.
pub(crate) fn filter(all: Vec<Entry>, query: &str) -> Vec<Entry> {
    let words: Vec<String> = query
        .split_whitespace()
        .take(8)
        .map(str::to_lowercase)
        .collect();
    all.into_iter()
        .filter(|entry| {
            let mut haystack = format!("{} {}", entry.label, entry.group).to_lowercase();
            match entry.command {
                Command::Go(Page::Brain) => haystack.push_str(" search"),
                Command::Go(Page::Tools) => haystack.push_str(" box"),
                Command::Go(Page::Jobs) => haystack.push_str(" logs"),
                Command::SetupGateway => haystack.push_str(" gateway backend folder"),
                _ => {}
            }
            words.iter().all(|word| haystack.contains(word))
        })
        .take(MAX_ROWS)
        .collect()
}

#[derive(Default)]
pub struct CommandPanel {
    pub(crate) open: bool,
    pub(crate) query: TextEdit,
    pub(crate) active: usize,
}

impl CommandPanel {
    pub(crate) fn close(&mut self) {
        self.open = false;
        self.query = TextEdit::new("");
        self.active = 0;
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
        filter(
            entries(
                self.connected(),
                self.assistant.enabled,
                self.inbox_available(),
            ),
            &self.commands.query.text,
        )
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

    /// Open from Cmd/Ctrl+K. This panel becomes the only overlay.
    pub(crate) fn open_command_panel(&mut self) {
        if self.startup.active() || self.has_active_confirmation_dialog() {
            return;
        }
        self.settings_open = false;
        self.inbox.close();
        let mut query = TextEdit::new("");
        query.focused = true;
        self.commands.query = query;
        self.commands.active = 0;
        self.commands.open = true;
    }

    fn run_command(&mut self, command: Command, tx: &mut Tx) {
        self.commands.close();
        match command {
            Command::Go(page) => self.navigate(page),
            Command::SetupGateway => self.open_workstation_setup(tx),
            Command::OpenSettings => self.settings_open = true,
            Command::OpenInbox => self.open_inbox(),
            Command::ToggleAssistant => {
                use crate::assistant::Preference;
                self.assistant.preference = if self.assistant.preference == Preference::Closed {
                    Preference::Open
                } else {
                    Preference::Closed
                };
            }
        }
    }

    fn run_active_command(&mut self, tx: &mut Tx) {
        let entries = self.command_entries();
        if let Some(entry) = entries.get(self.commands.active) {
            self.run_command(entry.command, tx);
        }
    }
}

/// Keys inside the search field: arrows move, Enter runs the highlighted row.
fn on_field_key(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let len = state.command_entries().len();
    match event.key {
        Key::Down => state.commands.step(1, len),
        Key::Up => state.commands.step(-1, len),
        Key::Enter => state.run_active_command(tx),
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
    layers: &mut Vec<El>,
) {
    if !state.commands.open || state.has_active_confirmation_dialog() {
        return;
    }
    let entries = state.command_entries();
    let search = rune_kit::TextInput::new(&state.commands.query)
        .label("Search commands")
        .placeholder("Type to filter")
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
        let command = entry.command;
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
                .on_press_tx(move |state: &mut State, tx| state.run_command(command, tx))
                .child(
                    rune::text(entry.label.clone())
                        .font(kit.ty.small_medium)
                        .color(theme::hex(theme::TEXT_PRIMARY)),
                ),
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
        .on_press(|state: &mut State| state.commands.close())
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
                rune::text("Commands")
                    .font(kit.ty.ui_medium.lh(16.0))
                    .color(kit.c.text_base),
            ),
        )
        .child(material::glass_control(close, preferences));
    let body = rune::col()
        .key("body")
        .w_full()
        .px(16.0)
        .pb(16.0)
        .gap(10.0)
        .child(material::glass_control(search, preferences))
        .child(rune_kit::popover::fit_scroll(list));
    let mut panel = rune::col()
        .key("command-panel-dialog")
        .role("dialog")
        .label("Commands")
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
        .focus_return(state.shell_focus_anchor())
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
    fn disconnected_lists_only_what_can_open() {
        let all = entries(false, false, false);
        assert!(all
            .iter()
            .all(|entry| !matches!(entry.command, Command::Go(page) if page != Page::Workstation)));
        assert!(labels(&all).contains(&"Workstation Setup"));
        assert!(!labels(&all).contains(&"Show or hide Assistant"));
        assert!(!labels(&all).contains(&"Open Inbox"));
        assert!(labels(&entries(false, false, true)).contains(&"Open Inbox"));
    }

    #[test]
    fn connected_lists_current_destinations_and_assistant_only_when_enabled() {
        let all = entries(true, false, true);
        for page in Page::ALL {
            assert!(all.iter().any(|entry| entry.command == Command::Go(page)));
        }
        assert!(filter(all.clone(), "news cycles").is_empty());
        assert!(!labels(&all).contains(&"Show or hide Assistant"));
        assert!(labels(&entries(true, true, true)).contains(&"Show or hide Assistant"));
        assert!(!labels(&entries(false, true, true)).contains(&"Show or hide Assistant"));
    }

    #[test]
    fn filtering_matches_labels_groups_and_keywords() {
        let all = entries(true, true, true);
        let jobs = filter(all.clone(), "job");
        assert!(!jobs.is_empty());
        assert!(jobs
            .iter()
            .all(|entry| entry.label.to_lowercase().contains("job")));
        // Free-form text is only a filter. It never matches an action or runs anything.
        assert!(filter(all.clone(), "run any shell command").is_empty());
        assert_eq!(filter(all.clone(), "").len(), all.len());
        assert!(!filter(all.clone(), "go to jobs").is_empty());
        let data = filter(all.clone(), "Go to Search");
        assert_eq!(labels(&data), ["Data"]);
        assert_eq!(data[0].command, Command::Go(Page::Brain));
        assert!(filter(all, "go to nonsense").is_empty());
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

        for size in [(640.0, 480.0), (1280.0, 800.0)] {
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
        state.run_command(Command::Go(Page::Seed), &mut Tx::default());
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

            let actor_trigger = runtime.find("actor-hit-first").expect("actor result");
            runtime.update(|state, _| state.toggle_actor(0));
            runtime.frame(0.0);
            assert_entrance(&runtime, "actor-dossier");
            assert_eq!(runtime.find("actor-hit-first"), Some(actor_trigger));
            for _ in 0..24 {
                runtime.frame(1.0 / 60.0);
            }
            runtime.update(|state, _| {
                state
                    .brain
                    .complete_dossier(state.brain.detail_revision, Err("Gateway busy".into()));
            });
            runtime.frame(0.0);
            assert!(runtime.find("dossier-retry").is_some());
            let (_, opacity) = runtime.presented("actor-dossier").unwrap();
            assert!(
                (opacity - 1.0).abs() < 0.001,
                "a response does not replay the reveal"
            );
            assert_eq!(runtime.find("actor-hit-first"), Some(actor_trigger));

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
    fn shell_controls_fit_with_the_workstation_folder_at_supported_widths() {
        use crate::app::Load;
        use crate::workstation_dashboard::HostMetrics;

        let mut state = crate::tests::registered_fixture();
        state.page = Page::Workstation;
        state.assistant.enabled = true;
        state.host_metrics = Load::Ready(HostMetrics {
            cpu_percent: Some(100.0),
            memory_percent: Some(89.0),
            disk_percent: Some(73.0),
            ..HostMetrics::default()
        });
        state.seed_inbox_drawer_fixture();
        state.inbox.close();
        let mut runtime = rune::Runtime::new(
            state,
            crate::app::view,
            (1180.0, 812.0),
            rune::Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.on_key = crate::app::spec().on_key;
        let click = |runtime: &mut rune::Runtime<State>, key, now| {
            let (x, y) = runtime.find(key).unwrap_or_else(|| panic!("missing {key}"));
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            runtime.frame(now);
        };
        for (step, (width, sidebar)) in [
            (1180.0, 188.0),
            (1203.0, 188.0),
            (1205.0, 188.0),
            (1099.0, 188.0),
            (1101.0, 188.0),
            (1180.0, 340.0),
            (819.0, 340.0),
            (821.0, 340.0),
            (640.0, 340.0),
        ]
        .into_iter()
        .enumerate()
        {
            let now = 2.0 * step as f64;
            runtime.update(|state, _| state.sidebar.set_width(sidebar));
            runtime.set_viewport((width, 812.0), 1.0);
            runtime.frame(now);
            runtime.frame(now + 0.5);
            let elements = runtime.elements();
            let element = |key: &str| {
                elements
                    .iter()
                    .find(|element| !element.exiting && element.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing {key} at {width} / {sidebar}"))
            };
            let folder = element(crate::views::WORKSTATION_FOLDER_TOGGLE);
            let connect = element(crate::views::WORKSTATION_CONNECTION_TOGGLE);
            let telemetry = element("toolbar-telemetry");
            let assistant = element("assistant-toggle");
            let bell = element("inbox-toggle");
            for control in [folder, connect, telemetry, assistant, bell] {
                assert!(
                    control
                        .rect
                        .into_iter()
                        .zip(control.visible)
                        .all(|(rect, visible)| (rect - visible).abs() < 0.5),
                    "clipped control at {width} / {sidebar}: {control:?}"
                );
            }
            let strip = element("workstation-control-strip");
            let surface = element("workstation-status-actions");
            let folder_controls = element("workstation-folder-controls");
            assert!(surface.path.starts_with(&format!("{}/", strip.path)));
            assert!(folder_controls
                .path
                .starts_with(&format!("{}/", surface.path)));
            assert!(folder
                .path
                .starts_with(&format!("{}/", folder_controls.path)));
            assert_eq!((folder.rect[2], folder.rect[3]), (44.0, 44.0));
            assert_eq!((connect.rect[2], connect.rect[3]), (44.0, 44.0));
            assert_eq!(connect.rect[1], folder.rect[1]);
            assert!(runtime.find("workstation-connection-options").is_none());
            assert!(runtime.find("workstation-folder-options").is_none());
            let telemetry = telemetry.rect;
            let assistant = assistant.rect;
            let bell = bell.rect;
            if runtime.find("route-tabs-bar").is_some() {
                assert!(
                    assistant[1] + assistant[3] <= telemetry[1],
                    "{width} / {sidebar}"
                );
            } else {
                assert!(
                    assistant[0] + assistant[2] <= telemetry[0],
                    "{width} / {sidebar}"
                );
            }
            assert!(telemetry[0] + telemetry[2] <= bell[0]);
            assert!(bell[0] + bell[2] <= width + 0.5);
            assert!(runtime.find("command-open").is_none());
            click(&mut runtime, "toolbar-telemetry/CPU", now + 0.6);
            assert!(
                !runtime.state.commands.open,
                "telemetry opened Commands at {width}"
            );
            runtime.key(KeyEvent {
                key: Key::Command('k'),
                mods: rune::Mods {
                    ctrl: true,
                    ..rune::Mods::default()
                },
            });
            runtime.frame(now + 0.9);
            assert!(runtime.state.commands.open);
            runtime.key(KeyEvent {
                key: Key::Escape,
                mods: rune::Mods::default(),
            });
            runtime.frame(now + 1.0);
            assert!(!runtime.state.commands.open);
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some("open-workstation-settings") && element.focused
            }));
        }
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
