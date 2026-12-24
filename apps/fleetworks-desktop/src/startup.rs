//! Guided backend selection and readiness checks before entering the workstation.

use std::sync::Arc;
use std::time::Duration;

use fleetworks_contracts::Client;
use fleetworks_workstation::native::BackendKind;
use rune::El;
use rune::Key;
use rune::KeyEvent;
use rune::Mods;
use rune::TextEdit;
use rune::Transition;
use rune::Tx;
use rune_kit::glyphs;
use rune_kit::Kit;
use rune_kit::TextInput;

use crate::accessibility::ViewPreferences;
use crate::app;
use crate::app::Load;
use crate::connection::ConnectionStatus;
use crate::connection::RequestTask;
use crate::connection_profiles::EmbeddedTarget;
use crate::icons;
use crate::local_backend::BinaryDiscoveryStatus;
use crate::material;
use crate::material::GlassSurface;
use crate::material::MetalFinish;
use crate::orbit;
use crate::pairing::PairingFailure;
use crate::startup_checks;
use crate::startup_checks::CheckStatus;
use crate::theme;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::views;
use crate::State;

pub(crate) const EMBEDDED_UNAVAILABLE: &str = "Embedded isn’t included in this Nightly.";
const LOCAL: &str = "startup-local";
const ADD_FOLDER: &str = "startup-add-folder";
const START_EMBEDDED: &str = "startup-start-embedded";
const DISTRIBUTED: &str = "startup-distributed";
const CONTINUE_OFFLINE: &str = "startup-continue-offline";
const BACK: &str = "startup-back";
const GATEWAY_ORIGIN_INPUT: &str = "gateway-origin/value/input";
const SETUP_MARK: &str = "startup-setup-mark";
const WIRING_HOLD_SECONDS: f64 = 1.0;
const CHOOSER_CONTROLS_MIN_HEIGHT: f32 = 220.0;
const EMBEDDED_STAGE: &str = "startup-embedded-stage";
const ENTER_WORKSTATION: &str = "startup-enter-workstation";
const CONNECTION_DOT: &str = "startup-wiring-step-connection";
const REGISTRATION_DOT: &str = "startup-wiring-step-registration";
const HEALTH_CHECKS_DOT: &str = "startup-wiring-step-health-checks";
const SWITCH_STATUS: &str = "startup-switch-status";

enum Destination {
    Embedded(Option<String>),
    Distributed(String),
}

struct FolderValidation {
    attempt: Arc<()>,
    _request: RequestTask,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum WiringStage {
    #[default]
    Connection,
    Registration,
    HealthChecks,
}

#[derive(Default)]
struct Wiring {
    stage: WiringStage,
    hold_until: Option<f64>,
}

impl Wiring {
    fn hold(&mut self, now: f64, tx: &mut Tx) -> bool {
        let remaining = *self.hold_until.get_or_insert(now + WIRING_HOLD_SECONDS) - now;
        if remaining > 0.0 {
            tx.wake_after(Duration::from_secs_f64(remaining));
            return true;
        }
        false
    }
}

/// Presentation state for cold launch and Workstation Setup.
#[derive(Default)]
pub struct Startup {
    active: bool,
    reentry: bool,
    distributed_dialog: bool,
    return_focus: Option<&'static str>,
    start_default_embedded: bool,
    wiring: Option<Wiring>,
    target_id: Option<String>,
    target_selected: bool,
    pending_destination: Option<Destination>,
    folder_validation: Option<FolderValidation>,
    folder_validation_error: Option<String>,
    pub(crate) distributed_origin_editing: bool,
    pub(crate) distributed_origin: TextEdit,
    pub(crate) distributed_origin_error: Option<String>,
}

impl Startup {
    /// The state for one cold launch of the production executable.
    pub fn cold_launch() -> Self {
        Self {
            active: true,
            ..Self::default()
        }
    }

    pub(crate) fn request_default_embedded(&mut self) {
        self.start_default_embedded = true;
    }

    /// Whether a startup or reentry flow is active.
    pub fn active(&self) -> bool {
        self.active
    }

    pub(crate) fn distributed_dialog_open(&self) -> bool {
        self.distributed_dialog
    }

    pub(crate) fn distributed_switch_pending(&self) -> bool {
        self.distributed_dialog && self.pending_destination.is_some()
    }

    pub(crate) fn finish(&mut self) {
        *self = Self::default();
    }

    fn reset_setup(&mut self) {
        self.start_default_embedded = false;
        self.wiring = None;
        self.distributed_origin_editing = false;
        self.distributed_origin = TextEdit::default();
        self.distributed_origin_error = None;
    }
}

/// Folder selection and setup stages share the same mark.
pub(crate) fn view(
    state: &State,
    cx: &rune::Cx<State>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let window = cx.layout_size("startup");
    let mut root = rune::col()
        .key("startup")
        .w_full()
        .h_full()
        .center()
        .transition(Transition::none());
    if preferences.reduced_motion {
        root = root.instant_changes();
    }
    if state.setup_gateway {
        let embedded = state.is_local_backend() && !state.startup.distributed_origin_editing;
        let (stage, body) = if embedded {
            embedded_stage(state, preferences, kit)
        } else {
            (
                "startup-stage-distributed",
                rune::col()
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .child(
                        rune::row()
                            .px(20.0)
                            .gap(8.0)
                            .child(back_button(
                                !state.can_return_to_startup_choice(),
                                preferences,
                                kit,
                            ))
                            .child(rune::spacer())
                            .children(
                                (state.connected()
                                    && !state.startup.distributed_origin_editing
                                    && state.registration.context.is_some())
                                .then(|| {
                                    ActionButton::new("Open Workstation")
                                        .key("startup-open-workstation")
                                        .finish(MetalFinish::Fractured)
                                        .on_press_tx(State::finish_startup)
                                        .build(kit, preferences, None)
                                }),
                            ),
                    )
                    .child(views::setup_gateway(state, cx, kit)),
            )
        };
        let top_inset = if embedded {
            let height = window.map_or(780.0, |size| size[1]);
            ((height - 440.0) * 0.42).clamp(20.0, 168.0)
        } else {
            20.0
        };
        let setup = rune::col()
            .key("startup-setup")
            .transition(Transition::none())
            .w_full()
            .max_w(820.0)
            .h_full()
            .pt(top_inset)
            .child(
                rune::row()
                    .key("startup-setup-header")
                    .transition(Transition::none())
                    .instant_changes()
                    .w_full()
                    .center()
                    .child(orbit::static_mark(SETUP_MARK, 47.0)),
            )
            .child(
                rune::col()
                    .key(stage)
                    .transition(app::surface_transition(
                        preferences.reduced_motion,
                        Transition::opacity().combined(Transition::offset(18.0, 0.0)),
                    ))
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .child(body),
            );
        return root.child(setup);
    }
    root.child(choose(state, preferences, kit, window))
}

fn choose(state: &State, preferences: ViewPreferences, kit: &Kit, window: Option<[f32; 2]>) -> El {
    let [width, height] = window.unwrap_or([640.0, 480.0]);
    let controls_height = if state.startup.reentry { 304.0 } else { 286.0 };
    let [_, orbit_height] = orbit::display_size(Some([width, height - controls_height]));
    let creating = state.connection_profiles.embedded_folder.open;
    let controls = if creating {
        folder_form(state, preferences, kit)
    } else {
        folder_grid(state, preferences, kit, width)
    };
    let exit = (!creating).then(|| {
        let (label, key, disabled) = if state.startup.reentry {
            (
                "Back to Workstation",
                BACK,
                state.startup.pending_destination.is_some(),
            )
        } else {
            (
                "Continue offline",
                CONTINUE_OFFLINE,
                !state.can_choose_startup_destination(),
            )
        };
        ActionButton::new(label)
            .key(key)
            .finish(MetalFinish::Gunmetal)
            .disabled(disabled)
            .on_press_tx(State::leave_folder_chooser)
            .build(kit, preferences, None)
            .on_key(|state: &mut State, event, tx| {
                activate_on_return(state, event, tx, State::leave_folder_chooser)
            })
    });
    let (list_exit, footer_exit) = if state.startup.reentry {
        (exit, None)
    } else {
        (None, exit)
    };
    rune::col()
        .key("startup-choose")
        .transition(Transition::none())
        .w_full()
        .h_full()
        .items_center()
        .gap(14.0)
        .pt((height * 0.11).clamp(22.0, 88.0))
        .pb(18.0)
        // The previous wide layout can still supply the mark size during a resize.
        // Let the decoration yield first so the chooser keeps a scroll viewport.
        .child(
            rune::row()
                .w_full()
                .h(orbit_height)
                .min_h(0.0)
                .shrink()
                .center()
                .clip_rounded(0.0)
                .child(orbit::static_mark("startup-orbit", orbit_height)),
        )
        .child(
            rune::col()
                .key("startup-choice-controls")
                .w_full()
                .grow(1.0)
                .min_h(CHOOSER_CONTROLS_MIN_HEIGHT)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    rune::col()
                        .key(if creating {
                            "startup-folder-form"
                        } else {
                            "startup-folder-list"
                        })
                        .transition(app::surface_transition(
                            preferences.reduced_motion,
                            Transition::opacity().combined(Transition::offset(12.0, 0.0)),
                        ))
                        .w_full()
                        .items_center()
                        .gap(14.0)
                        .px(16.0)
                        .pb(22.0)
                        .child(controls)
                        .children(list_exit),
                ),
        )
        .child(rune::row().gap(8.0).children(footer_exit).children(
            (!creating && !state.startup.reentry && state.can_choose_startup_destination()).then(
                || {
                    fleetworks_ui::button::<State>(
                        "startup-applications",
                        "Applications",
                        kit,
                        |state, tx| {
                            state.leave_folder_chooser(tx);
                            state.show_applications(tx);
                        },
                    )
                },
            ),
        ))
}

#[derive(Clone, Copy)]
enum Choice<'a> {
    Embedded(&'a EmbeddedTarget),
    AddFolder,
}

fn folder_grid(state: &State, preferences: ViewPreferences, kit: &Kit, width: f32) -> El {
    const TILE_WIDTH: f32 = 172.0;
    const GAP: f32 = 10.0;
    let available = (width - 32.0).max(20.0);
    let min_tile_width = if state.startup.reentry {
        144.0
    } else {
        TILE_WIDTH
    };
    let columns = (((available + GAP) / (min_tile_width + GAP)).floor() as usize).clamp(1, 4);
    let tile_width = ((available + GAP) / columns as f32 - GAP).min(TILE_WIDTH);
    let can_select = state.can_choose_startup_destination();
    let distributed = ActionButton::new("Connect to Distributed")
        .key(DISTRIBUTED)
        .icon(&icons::CLOUD)
        .finish(MetalFinish::Gunmetal)
        .disabled(!can_select)
        .on_press_tx(State::open_distributed_setup)
        .build(kit, preferences, None)
        .on_key(|state: &mut State, event, tx| {
            activate_on_return(state, event, tx, State::open_distributed_setup)
        });
    let selected = state.selected_startup_folder();
    let targets = state.embedded_targets();
    let choices: Vec<_> = targets
        .iter()
        .map(Choice::Embedded)
        .chain([Choice::AddFolder])
        .collect();
    let mut grid = rune::col()
        .key("startup-folder-grid")
        .w_full()
        .gap(GAP)
        .child(
            rune::row().center().child(
                views::heading(
                    if state.startup.reentry {
                        "Workstation Setup"
                    } else {
                        "Open your workstation"
                    },
                    kit,
                )
                .role("heading"),
            ),
        )
        .child(
            rune::row().center().child(
                views::quiet(
                    if state.nightly_without_embedded() {
                        EMBEDDED_UNAVAILABLE
                    } else {
                        "Embedded stores workstation data in the selected folder."
                    },
                    kit,
                )
                .wrap(),
            ),
        );
    if state.nightly_without_embedded() {
        return grid.child(rune::row().w_full().center().child(distributed));
    }
    for (index, row_choices) in choices.chunks(columns).enumerate() {
        let mut row = rune::row().center().gap(GAP);
        for &choice in row_choices {
            let enabled = can_select
                && match choice {
                    Choice::Embedded(target) => {
                        state.can_choose_embedded_target(target.id.as_deref())
                    }
                    Choice::AddFolder => state.fixture || state.workspaces.container.is_some(),
                };
            let current =
                matches!(choice, Choice::Embedded(target) if target.id.as_deref() == selected);
            row = row.child(choice_tile(
                choice,
                enabled,
                current,
                tile_width,
                preferences,
                kit,
            ));
        }
        grid = grid.child(row.key(format!("startup-folder-row-{index}")));
    }
    let status = match &state.workspaces.snapshot {
        _ if state.local_backend.stopping || state.startup.folder_validation.is_some() => {
            let label = if state.local_backend.stopping {
                "Stopping the Embedded backend…"
            } else {
                "Checking access to the workstation folder…"
            };
            Some(
                views::quiet(label, kit)
                    .key(SWITCH_STATUS)
                    .role("status")
                    .focusable(true)
                    .tab_index(-1),
            )
        }
        _ if state.startup.folder_validation_error.is_some() => Some(startup_error(
            state
                .startup
                .folder_validation_error
                .as_deref()
                .unwrap_or_default(),
            kit,
        )),
        Load::Failed(error) => Some(
            rune::col().gap(7.0).child(startup_error(error, kit)).child(
                ActionButton::new("Retry folder access")
                    .key("startup-workspaces-retry")
                    .on_press(State::retry_workspace_access)
                    .build(kit, preferences, None),
            ),
        ),
        Load::Pending | Load::Loading => Some(ui_components::skeleton_text_value(
            "Opening workstation folders",
            150.0,
            StatusTone::Info,
            preferences,
        )),
        _ => match &state.connection_profiles.catalog {
            Load::Failed(error) => Some(
                rune::col().gap(7.0).child(startup_error(error, kit)).child(
                    ActionButton::new("Reload saved folders")
                        .key("startup-folders-retry")
                        .on_press(State::reload_embedded_targets)
                        .build(kit, preferences, None),
                ),
            ),
            _ if state.connection_profiles.busy => Some(ui_components::skeleton_text_value(
                "Loading saved folders",
                150.0,
                StatusTone::Info,
                preferences,
            )),
            _ => None,
        },
    };
    let can_start = can_select && state.can_choose_embedded_target(selected);
    let start = ActionButton::new(
        if state.startup.reentry && state.embedded_target_is_active(selected) {
            "Return to Embedded"
        } else {
            "Start Embedded"
        },
    )
    .key(START_EMBEDDED)
    .icon(&icons::POWER)
    .finish(MetalFinish::Fractured)
    .disabled(!can_start)
    .on_press_tx(State::start_selected_startup_folder)
    .build(kit, preferences, None)
    .on_key(|state: &mut State, event, tx| {
        activate_on_return(state, event, tx, State::start_selected_startup_folder)
    });
    grid.children(status.map(|body| {
        rune::row()
            .w_full()
            .center()
            .child(rune::col().w_full().max_w(360.0).child(body))
    }))
    .child(
        rune::row()
            .w_full()
            .center()
            .gap(GAP)
            .flex_wrap()
            .child(start)
            .child(distributed),
    )
}

fn choice_tile(
    choice: Choice<'_>,
    enabled: bool,
    selected: bool,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let (key, glyph, title, path) = match choice {
        Choice::Embedded(target) => (
            folder_key(target.id.as_deref()),
            &glyphs::FOLDER,
            target.name.as_str(),
            Some(target.path.as_str()),
        ),
        Choice::AddFolder => (ADD_FOLDER.to_owned(), &icons::PLUS, "Choose folder", None),
    };
    let label = path.map_or_else(|| title.to_owned(), |path| format!("{title}, {path}"));
    let help = match choice {
        Choice::Embedded(_) => path.unwrap_or_default(),
        Choice::AddFolder => "Choose a folder or enter its path",
    };
    let tone = StatusTone::Accent;
    let tile = rune::col()
        .key(key)
        .size(width, 108.0)
        .px(9.0)
        .center()
        .gap(5.0)
        .radius(12.0)
        .hover(theme::hex(theme::SURFACE_ELEVATED))
        .press(theme::hex(theme::SURFACE))
        .focus_ring(2.0, 2.0, theme::hex(theme::ACCENT_HIGHLIGHT))
        .role("button")
        .disabled(!enabled)
        .focusable(enabled)
        .label(label)
        .help(help)
        .child(
            rune::row()
                .size(44.0, 44.0)
                .radius(22.0)
                .center()
                .fill(tone.bg())
                .border(1.0, tone.border())
                .child(rune::icon(glyph, 21.0).color(tone.fg()))
                .a11y_hidden(),
        )
        .child(
            rune::text(title)
                .font(kit.ty.body_medium)
                .color(theme::hex(theme::TEXT_PRIMARY))
                .max_w(width - 18.0)
                .truncate()
                .a11y_hidden(),
        )
        .children(path.map(|path| {
            rune::text(path)
                .font(kit.ty.small)
                .color(theme::hex(theme::TEXT_SECONDARY))
                .max_w(width - 18.0)
                .truncate_middle()
                .a11y_hidden()
        }));
    let tile = match choice {
        Choice::Embedded(target) => {
            let tile = tile.checked(selected);
            let pointer_id = target.id.clone();
            let keyboard_id = target.id.clone();
            tile.on_press_tx(move |state: &mut State, tx| {
                state.select_startup_folder(pointer_id.as_deref(), tx);
            })
            .on_key(move |state: &mut State, event, tx| {
                activate_on_return(state, event, tx, |state, tx| {
                    state.select_startup_folder(keyboard_id.as_deref(), tx);
                })
            })
        }
        Choice::AddFolder => {
            tile.on_press_tx(State::open_embedded_folder)
                .on_key(|state: &mut State, event, tx| {
                    activate_on_return(state, event, tx, State::open_embedded_folder)
                })
        }
    };
    let tile = material::glass_control(tile, preferences);
    if selected {
        tile.border(2.0, tone.border())
    } else {
        tile
    }
}

fn folder_key(id: Option<&str>) -> String {
    id.map_or_else(|| LOCAL.to_owned(), |id| format!("startup-folder-{id}"))
}

fn folder_form(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let form = &state.connection_profiles.embedded_folder;
    let ready = matches!(state.connection_profiles.catalog, Load::Ready(_));
    let mut actions = rune::row()
        .w_full()
        .center_y()
        .gap(8.0)
        .child(
            ActionButton::new("Choose folder")
                .key("startup-folder-browse")
                .icon(&glyphs::FOLDER_OPEN)
                .finish(MetalFinish::Gunmetal)
                .disabled(form.saving)
                .on_press_tx(State::choose_embedded_folder)
                .build(kit, preferences, None),
        )
        .child(rune::spacer())
        .child(
            ActionButton::new("Cancel")
                .key("startup-folder-cancel")
                .finish(MetalFinish::Gunmetal)
                .disabled(form.saving)
                .on_press_tx(State::close_embedded_folder)
                .build(kit, preferences, None),
        );
    actions = actions.child(
        ActionButton::new("Save folder")
            .key("startup-folder-save")
            .busy(form.saving)
            .disabled(state.connection_profiles.busy || !ready || form.path.text.trim().is_empty())
            .finish(MetalFinish::Fractured)
            .on_press_tx(State::save_embedded_folder)
            .build(kit, preferences, None),
    );
    material::glass(
        rune::col()
            .w_full()
            .max_w(484.0)
            .padding(24.0)
            .gap(14.0)
            .radius(16.0)
            .child(views::heading("Add a workstation folder", kit).role("heading"))
            .child(
                TextInput::new(&form.path)
                    .label("Folder path")
                    .placeholder("/absolute/path/to/workstation")
                    .width(None)
                    .disabled(form.saving)
                    .on_edit(|state: &mut State| {
                        &mut state.connection_profiles.embedded_folder.path
                    })
                    .on_change(|state: &mut State, _| state.embedded_folder_path_changed())
                    .on_submit(State::save_embedded_folder)
                    .build(kit)
                    .key("startup-folder-path"),
            )
            .children(form.error.as_deref().map(|error| startup_error(error, kit)))
            .children(match &state.connection_profiles.catalog {
                Load::Failed(error) if !form.saving => Some(
                    rune::col().gap(7.0).child(startup_error(error, kit)).child(
                        ActionButton::new("Reload saved folders")
                            .key("startup-folders-retry")
                            .on_press(State::reload_embedded_targets)
                            .build(kit, preferences, None),
                    ),
                ),
                _ if !ready && state.connection_profiles.busy => {
                    Some(ui_components::skeleton_text_value(
                        "Loading saved folders",
                        150.0,
                        StatusTone::Info,
                        preferences,
                    ))
                }
                _ => None,
            })
            .child(actions),
        GlassSurface::Overlay,
        preferences,
    )
}

fn startup_error(detail: &str, kit: &Kit) -> El {
    rune::text(detail)
        .font(kit.ty.small)
        .color(StatusTone::Err.fg())
        .w_full()
        .min_w(0.0)
        .wrap_anywhere()
        .role("alert")
}

fn back_button(disabled: bool, preferences: ViewPreferences, kit: &Kit) -> El {
    ActionButton::new("Back")
        .key(BACK)
        .finish(MetalFinish::Gunmetal)
        .disabled(disabled)
        .on_press_tx(State::return_to_startup_choice)
        .build(kit, preferences, None)
        .on_key(|state: &mut State, event, tx| {
            activate_on_return(state, event, tx, State::return_to_startup_choice)
        })
}

fn check_divider() -> El {
    rune::el()
        .w_full()
        .h(1.0)
        .fill(theme::hex(theme::BORDER_SUBTLE).alpha(0.55))
        .a11y_hidden()
}

fn embedded_stage(state: &State, preferences: ViewPreferences, kit: &Kit) -> (&'static str, El) {
    let stage = if state.connected() {
        state
            .startup
            .wiring
            .as_ref()
            .map_or(WiringStage::Registration, |wiring| wiring.stage)
    } else {
        WiringStage::Connection
    };
    let (key, dot, checks, detail, next) = match stage {
        WiringStage::Connection => {
            let (detail, next) = connection_actions(state, preferences, kit);
            (
                "startup-stage-starting",
                CONNECTION_DOT,
                connection_checks(state, preferences, kit),
                detail,
                next,
            )
        }
        WiringStage::Registration => {
            let (detail, next) = registration_actions(state, preferences, kit);
            (
                "startup-stage-registering",
                REGISTRATION_DOT,
                registration_checks(state, preferences, kit),
                detail,
                next,
            )
        }
        WiringStage::HealthChecks => (
            "startup-stage-embedded-health",
            HEALTH_CHECKS_DOT,
            startup_checks::embedded_content(
                state,
                state.startup_health_checks_pending(),
                preferences,
                kit,
            ),
            None,
            None,
        ),
    };
    let enter = (stage == WiringStage::HealthChecks).then(|| {
        rune::row().w_full().justify_center().child(
            ActionButton::new("Enter Workstation")
                .key(ENTER_WORKSTATION)
                .finish(MetalFinish::Fractured)
                .on_press_tx(State::finish_startup)
                .build(kit, preferences, None)
                .on_key(|state: &mut State, event, tx| {
                    activate_on_return(state, event, tx, State::finish_startup)
                }),
        )
    });
    let footer = (stage != WiringStage::HealthChecks).then(|| {
        rune::row()
            .key("startup-embedded-actions")
            .w_full()
            .center_y()
            .gap(8.0)
            .child(back_button(false, preferences, kit))
            .child(rune::spacer())
            .children(next)
    });
    let body = material::glass(
        rune::col()
            .key(EMBEDDED_STAGE)
            .role("group")
            .label("Workstation setup")
            .focusable(true)
            .tab_index(-1)
            .w_full()
            .max_w(520.0)
            .padding(24.0)
            .gap(14.0)
            .radius(16.0)
            .child(checks)
            .children(enter)
            .children(footer)
            .children(detail),
        GlassSurface::Overlay,
        preferences,
    );
    let slide = rune::col()
        .items_center()
        .child(body)
        .child(step_dots(dot, kit));
    (key, views::scroll(slide, "startup-stage-scroll"))
}

fn step_dots(active: &str, kit: &Kit) -> El {
    let steps = [CONNECTION_DOT, REGISTRATION_DOT, HEALTH_CHECKS_DOT];
    let mut current = 1;
    let mut dots = rune::row().key("startup-wiring-dots").center_y().gap(7.0);
    for (index, step) in steps.into_iter().enumerate() {
        if step == active {
            current = index + 1;
        }
        dots = dots.child(
            rune::el()
                .key(step)
                .size(7.0, 7.0)
                .radius(8.0)
                .fill(if step == active {
                    kit.c.icon_accent
                } else {
                    kit.c.border_strong
                })
                .a11y_hidden(),
        );
    }
    dots.role("status")
        .label(format!("Step {current} of {}", steps.len()))
}

fn connection_checks(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let companion = match &state.local_backend.binary_status {
        _ if state.connected() => CheckStatus::Passed,
        BinaryDiscoveryStatus::Ready(_) => CheckStatus::Passed,
        BinaryDiscoveryStatus::Missing(_) => CheckStatus::Failed,
        BinaryDiscoveryStatus::Unknown
            if state.connection.status == ConnectionStatus::Connecting =>
        {
            CheckStatus::Checking
        }
        BinaryDiscoveryStatus::Unknown => CheckStatus::Pending,
    };
    let connection = match &state.connection.status {
        ConnectionStatus::Connected => CheckStatus::Passed,
        _ if companion == CheckStatus::Failed => CheckStatus::Pending,
        ConnectionStatus::Connecting => CheckStatus::Checking,
        ConnectionStatus::Failed(_) => CheckStatus::Failed,
        ConnectionStatus::Disconnected => CheckStatus::Pending,
    };
    startup_checks::list(
        "startup-wiring-connection-checks",
        "Embedded connection checks",
    )
    .gap(8.0)
    .child(startup_checks::row(
        "startup-wiring-check-companion",
        "Companion executable",
        companion,
        preferences,
        kit,
    ))
    .child(check_divider())
    .child(startup_checks::row(
        "startup-wiring-check-connection",
        "Private backend connection",
        connection,
        preferences,
        kit,
    ))
}

fn registration_checks(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let registration = match &state.registration.receipt {
        _ if state.registration.context.is_some() => CheckStatus::Passed,
        Load::Pending | Load::Loading => CheckStatus::Checking,
        Load::Failed(_) => CheckStatus::Failed,
        _ => CheckStatus::NeedsAttention,
    };
    startup_checks::list(
        "startup-wiring-registration-checks",
        "Workstation registration checks",
    )
    .gap(8.0)
    .child(startup_checks::row(
        "startup-wiring-check-connected",
        "Embedded backend connection",
        CheckStatus::Passed,
        preferences,
        kit,
    ))
    .child(check_divider())
    .child(startup_checks::row(
        "startup-wiring-check-registration",
        "Registered workstation access",
        registration,
        preferences,
        kit,
    ))
}

fn connection_actions(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
) -> (Option<El>, Option<El>) {
    if state.nightly_without_embedded() {
        return (Some(views::quiet(EMBEDDED_UNAVAILABLE, kit).wrap()), None);
    }
    let start = |title| {
        ActionButton::new(title)
            .key("connect-local")
            .disabled(state.local_backend.stopping || state.resource_save_pending())
            .finish(MetalFinish::Fractured)
            .on_press(State::connect_local)
            .build(kit, preferences, None)
    };
    match &state.connection.status {
        ConnectionStatus::Disconnected => (
            match &state.local_backend.binary_status {
                BinaryDiscoveryStatus::Missing(error) => Some(
                    rune::col()
                        .key("local-binary-status")
                        .role("alert")
                        .child(startup_error(error, kit).key("local-binary-status-detail")),
                ),
                _ => None,
            },
            Some(start("Start Embedded")),
        ),
        ConnectionStatus::Connecting | ConnectionStatus::Connected => (None, None),
        ConnectionStatus::Failed(error) => {
            (Some(startup_error(error, kit)), Some(start("Retry start")))
        }
    }
}

fn registration_actions(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
) -> (Option<El>, Option<El>) {
    match &state.registration.receipt {
        _ if state.registration.context.is_some() => (None, None),
        Load::Pending | Load::Loading => (None, None),
        receipt => (
            match receipt {
                Load::Failed(error) => Some(startup_error(error, kit)),
                _ => None,
            },
            state.can_register().then(|| {
                ActionButton::new("Retry registration")
                    .key("workstation-register")
                    .finish(MetalFinish::Fractured)
                    .on_press(State::ensure_registration)
                    .build(kit, preferences, None)
            }),
        ),
    }
}

fn activate_on_return(
    state: &mut State,
    event: &KeyEvent,
    tx: &mut Tx,
    activate: impl FnOnce(&mut State, &mut Tx),
) -> bool {
    if event.key != Key::Enter || event.mods != Mods::default() {
        return false;
    }
    if !tx.key_repeat() {
        activate(state, tx);
    }
    true
}

impl State {
    pub(crate) fn nightly_without_embedded(&self) -> bool {
        self.venture.bundled
            && matches!(
                self.local_backend.binary_status,
                BinaryDiscoveryStatus::Missing(_)
            )
            && !self.active_embedded_backend()
            && !self.local_backend.stopping
    }

    pub(crate) fn open_workstation_setup(&mut self, tx: &mut Tx) {
        let return_focus = (tx.focused() == Some("nav-setup")).then_some("nav-setup");
        self.open_workstation_setup_from(return_focus, tx);
    }

    pub(crate) fn open_workstation_setup_from(
        &mut self,
        return_focus: Option<&'static str>,
        tx: &mut Tx,
    ) {
        if self.startup.active() {
            return;
        }
        self.startup = Startup {
            active: true,
            reentry: true,
            return_focus,
            ..Startup::default()
        };
        if !self.settings_window.installed() {
            self.settings_open = false;
        }
        self.setup_gateway = false;
        self.workstation_menu = None;
        tx.instant();
        let first = if self.nightly_without_embedded() && self.can_choose_startup_destination() {
            DISTRIBUTED
        } else if self.can_choose_embedded_target(None) && self.can_choose_startup_destination() {
            LOCAL
        } else {
            BACK
        };
        tx.focus(first, tx.by_keys() || tx.focus_visible());
    }

    pub(crate) fn dismiss_workstation_setup(&mut self, tx: &mut Tx) -> bool {
        if !self.startup.reentry
            || self.setup_gateway
            || self.startup.pending_destination.is_some()
            || self.connection_profiles.embedded_folder.open
        {
            return false;
        }
        let show_status = views::shows_workstation_status(self);
        let focus = match self.startup.return_focus {
            Some("inbox-toggle") if self.inbox_available() => "inbox-toggle",
            Some("today-setup")
                if show_status && self.connection.status == ConnectionStatus::Disconnected =>
            {
                "today-setup"
            }
            Some("nav-setup") if !self.connected() => "nav-setup",
            Some(views::WORKSTATION_CONNECTION_TOGGLE) if show_status => {
                views::WORKSTATION_CONNECTION_TOGGLE
            }
            _ if show_status => views::WORKSTATION_FOLDER_TOGGLE,
            _ => self.shell_focus_anchor(),
        };
        self.startup.finish();
        tx.instant();
        self.focus_workstation_return(focus, tx);
        if matches!(
            focus,
            views::WORKSTATION_FOLDER_TOGGLE | views::WORKSTATION_CONNECTION_TOGGLE
        ) {
            self.restore_workstation_scroll(tx);
        } else {
            tx.scroll_into_view(focus);
        }
        true
    }

    fn focus_workstation_return(&mut self, key: &'static str, tx: &mut Tx) {
        let key = if matches!(
            key,
            views::WORKSTATION_CONNECTION_TOGGLE | views::WORKSTATION_FOLDER_TOGGLE
        ) {
            views::WORKSTATION_FOLDER_TOGGLE
        } else {
            key
        };
        tx.focus(key, tx.by_keys() || tx.focus_visible());
    }

    fn leave_folder_chooser(&mut self, tx: &mut Tx) {
        if self.startup.reentry {
            self.dismiss_workstation_setup(tx);
        } else if self.can_choose_startup_destination() {
            self.connection_profiles.initial_selection_applied = true;
            self.startup.finish();
            self.page = app::Page::Workstation;
            tx.instant();
            tx.focus(
                views::WORKSTATION_FOLDER_TOGGLE,
                tx.by_keys() || tx.focus_visible(),
            );
        }
    }

    fn can_choose_startup_destination(&self) -> bool {
        self.startup.active()
            && !self.setup_gateway
            && self.startup.folder_validation.is_none()
            && !self.connection_profiles.embedded_folder.open
            && self.connection.status != ConnectionStatus::Connecting
            && !self.local_backend.stopping
    }

    pub(crate) fn active_embedded_backend(&self) -> bool {
        self.is_local_backend() && (self.local_backend.active() || self.fixture && self.connected())
    }

    pub(crate) fn showing_gateway_setup_page(&self) -> bool {
        self.setup_gateway && !self.startup.distributed_dialog_open()
    }

    fn can_open_workstation_backend_dialog(&self) -> bool {
        !self.startup.active()
            && !self.has_active_confirmation()
            && !self.settings_modal_open()
            && !self.commands.open
            && !self.local_backend.stopping
            && self.connection.status != ConnectionStatus::Connecting
    }

    pub(crate) fn open_distributed_dialog(&mut self, tx: &mut Tx) {
        if self.open_pairing_settings() {
            return;
        }
        if !self.can_open_workstation_backend_dialog() {
            return;
        }
        let opener = if self.is_local_backend() {
            views::WORKSTATION_FOLDER_TOGGLE
        } else {
            views::WORKSTATION_CONNECTION_TOGGLE
        };
        self.open_workstation_setup_from(Some(opener), tx);
        self.open_distributed_setup(tx);
        self.startup.distributed_dialog = self.setup_gateway;
    }

    pub(crate) fn dismiss_distributed_dialog(&mut self, tx: &mut Tx) {
        if !self.startup.distributed_dialog_open() {
            return;
        }
        // An explicit backend switch can already be draining Embedded. Closing only drops the
        // future connection attempt, while the companion finishes the requested shutdown.
        self.startup.pending_destination = None;
        if self.setup_gateway {
            self.return_to_startup_choice(tx);
        } else {
            self.dismiss_workstation_setup(tx);
        }
    }

    pub(crate) fn request_stop_embedded_confirmation(&mut self, tx: &mut Tx) {
        if !self.can_open_workstation_backend_dialog() || !self.active_embedded_backend() {
            return;
        }
        self.stop_embedded_confirmation = Some(self.connection.epoch);
        tx.focus(
            views::STOP_EMBEDDED_CANCEL,
            tx.by_keys() || tx.focus_visible(),
        );
    }

    pub(crate) fn dismiss_stop_embedded_confirmation(&mut self, tx: &mut Tx) {
        if self.stop_embedded_confirmation.take().is_some() {
            tx.focus(views::CONNECT_EMBEDDED, tx.by_keys() || tx.focus_visible());
        }
    }

    pub(crate) fn confirm_stop_embedded(&mut self, tx: &mut Tx) {
        let Some(epoch) = self.stop_embedded_confirmation.take() else {
            return;
        };
        if self.connection.epoch == epoch
            && self.active_embedded_backend()
            && !self.local_backend.stopping
            && self.connection.status != ConnectionStatus::Connecting
        {
            self.stop_local_backend();
        }
        self.focus_workstation_return(views::WORKSTATION_CONNECTION_TOGGLE, tx);
    }

    pub(crate) fn open_distributed_setup(&mut self, tx: &mut Tx) {
        self.open_workstation_setup(tx);
        if !self.can_choose_startup_destination() {
            return;
        }
        self.startup.folder_validation_error = None;
        self.startup.target_id = self.selected_startup_folder().map(str::to_owned);
        self.startup.target_selected = true;
        if self.connected() || self.active_embedded_backend() {
            let origin = if self.is_local_backend() {
                self.pairing
                    .saved_startup_origin()
                    .unwrap_or(fleetworks_contracts::DEFAULT_API_ORIGIN)
            } else {
                self.connection.origin.text.as_str()
            };
            self.startup.distributed_origin = TextEdit::new(origin);
            self.startup.distributed_origin_editing = true;
            self.startup.start_default_embedded = false;
            self.setup_gateway = true;
        } else {
            self.choose_startup_destination(BackendKind::Remote);
        }
        tx.instant();
        tx.focus(GATEWAY_ORIGIN_INPUT, tx.by_keys() || tx.focus_visible());
    }

    pub(crate) fn change_startup_distributed_origin(&mut self, tx: &mut Tx) {
        if !self.startup.distributed_origin_editing {
            return;
        }
        let draft = &self.startup.distributed_origin.text;
        let Some(origin) = Client::canonical_origin(draft)
            .ok()
            .filter(|origin| origin.len() <= 2048)
        else {
            self.startup.distributed_origin_error =
                Some(PairingFailure::InvalidOrigin.message().into());
            tx.focus(GATEWAY_ORIGIN_INPUT, tx.by_keys() || tx.focus_visible());
            return;
        };
        self.startup.reset_setup();
        self.setup_gateway = false;
        if !self.is_local_backend()
            && self.connected()
            && Client::canonical_origin(&self.connection.origin.text).as_ref() == Ok(&origin)
        {
            self.page = app::Page::Workstation;
            self.dismiss_workstation_setup(tx);
            return;
        }
        self.begin_startup_destination(Destination::Distributed(origin), tx);
    }

    fn selected_startup_folder(&self) -> Option<&str> {
        if self.startup.target_selected {
            return self.startup.target_id.as_deref();
        }
        let remembered = match &self.connection_profiles.catalog {
            Load::Ready(catalog) => catalog.selected_profile_id.as_deref(),
            _ => None,
        };
        self.connection_profiles
            .selected_id
            .as_deref()
            .or(remembered)
            .filter(|id| self.is_local_backend() && self.can_choose_embedded_target(Some(id)))
    }

    fn select_startup_folder(&mut self, id: Option<&str>, tx: &mut Tx) {
        if !self.can_choose_startup_destination() || !self.can_choose_embedded_target(id) {
            return;
        }
        if self.startup.reentry && self.embedded_target_is_active(id) {
            self.open_startup_target(id, tx);
            return;
        }
        self.startup.target_id = id.map(str::to_owned);
        self.startup.target_selected = true;
        self.startup.folder_validation_error = None;
        tx.scroll_into_view(START_EMBEDDED);
        tx.focus(START_EMBEDDED, tx.by_keys() || tx.focus_visible());
    }

    fn start_selected_startup_folder(&mut self, tx: &mut Tx) {
        let id = self.selected_startup_folder().map(str::to_owned);
        self.open_startup_target(id.as_deref(), tx);
    }

    fn open_startup_target(&mut self, id: Option<&str>, tx: &mut Tx) {
        if !self.can_choose_startup_destination() || !self.can_choose_embedded_target(id) {
            return;
        }
        if self.startup.reentry && self.embedded_target_is_active(id) {
            self.connection_profiles.embedded_target_selected = true;
            self.page = app::Page::Workstation;
            self.dismiss_workstation_setup(tx);
            return;
        }
        self.startup.folder_validation_error = None;
        if !self.fixture && (self.connected() || self.active_embedded_backend()) {
            let attempt = Arc::new(());
            if let Some(request) = self.validate_embedded_target(id, Arc::clone(&attempt)) {
                self.startup.folder_validation = Some(FolderValidation {
                    attempt,
                    _request: request,
                });
                tx.focus(SWITCH_STATUS, tx.by_keys() || tx.focus_visible());
            } else {
                self.startup.folder_validation_error =
                    Some("Could not check the workstation folder. Try again.".into());
            }
            return;
        }
        self.begin_startup_destination(Destination::Embedded(id.map(str::to_owned)), tx);
    }

    pub(crate) fn complete_startup_folder_validation(
        &mut self,
        id: Option<String>,
        attempt: &Arc<()>,
        result: Result<(), String>,
        tx: &mut Tx,
    ) {
        if !self
            .startup
            .folder_validation
            .as_ref()
            .is_some_and(|validation| Arc::ptr_eq(&validation.attempt, attempt))
        {
            return;
        }
        self.startup.folder_validation = None;
        let result = result.and_then(|()| {
            self.can_choose_embedded_target(id.as_deref())
                .then_some(())
                .ok_or_else(|| "That workstation folder is no longer available.".into())
        });
        if let Err(error) = result {
            self.startup.folder_validation_error = Some(error);
            tx.focus(
                folder_key(id.as_deref()),
                tx.by_keys() || tx.focus_visible(),
            );
            return;
        }
        self.begin_startup_destination(Destination::Embedded(id), tx);
    }

    fn begin_startup_destination(&mut self, destination: Destination, tx: &mut Tx) {
        if self.connected() || self.local_backend.session.is_some() {
            self.disconnect();
        }
        if self.local_backend.stopping {
            self.startup.pending_destination = Some(destination);
            tx.instant();
            tx.focus(SWITCH_STATUS, tx.by_keys() || tx.focus_visible());
            return;
        }
        self.start_startup_destination(destination, tx);
    }

    fn start_startup_destination(&mut self, destination: Destination, tx: &mut Tx) {
        match destination {
            Destination::Embedded(id) => self.start_embedded_target(id.as_deref(), tx),
            Destination::Distributed(origin) => {
                self.set_backend_kind(BackendKind::Remote);
                self.connection.origin = TextEdit::new(&origin);
                self.profile_editor_changed(true);
                self.setup_gateway = true;
                self.connect();
                tx.instant();
                if !self.startup.distributed_dialog_open() {
                    tx.focus(BACK, tx.by_keys() || tx.focus_visible());
                }
            }
        }
    }

    fn start_embedded_target(&mut self, id: Option<&str>, tx: &mut Tx) {
        if !self.select_embedded_target(id) {
            self.startup.folder_validation_error =
                Some("That workstation folder is no longer available.".into());
            return;
        }
        self.startup.target_id = id.map(str::to_owned);
        self.startup.target_selected = true;
        self.choose_startup_destination(BackendKind::Local);
        self.startup.wiring = Some(Wiring::default());
        self.connect_local();
        tx.instant();
        tx.focus(EMBEDDED_STAGE, tx.by_keys() || tx.focus_visible());
        tx.wake_after(Duration::ZERO);
    }

    pub(crate) fn poll_startup_default(&mut self, tx: &mut Tx) -> bool {
        if self.local_backend.stopping {
            return false;
        }
        if let Some(destination) = self.startup.pending_destination.take() {
            self.start_startup_destination(destination, tx);
            return true;
        }
        if !self.startup.start_default_embedded
            || self.workspaces.container.is_none()
            || !self.can_choose_startup_destination()
        {
            return false;
        }
        self.startup.start_default_embedded = false;
        self.open_startup_target(None, tx);
        true
    }

    pub(crate) fn poll_startup_wiring(&mut self, now: f64, tx: &mut Tx) -> bool {
        if !self.setup_gateway
            || !self.is_local_backend()
            || self.startup.distributed_origin_editing
        {
            return false;
        }
        let connected = self.connected();
        let registered = self.registration.context.is_some();
        let registration_failed = matches!(self.registration.receipt, Load::Failed(_));
        let Some(wiring) = self.startup.wiring.as_mut() else {
            return false;
        };
        if !connected {
            let changed = wiring.stage != WiringStage::Connection;
            *wiring = Wiring::default();
            return changed;
        }
        if !registered && wiring.stage != WiringStage::Connection {
            let changed = wiring.stage != WiringStage::Registration;
            wiring.stage = WiringStage::Registration;
            wiring.hold_until = None;
            if changed {
                tx.focus(EMBEDDED_STAGE, tx.focus_visible());
            }
            return changed;
        }
        match wiring.stage {
            WiringStage::Connection => {
                if !registration_failed && wiring.hold(now, tx) {
                    return false;
                }
                wiring.stage = WiringStage::Registration;
                wiring.hold_until = None;
                if registered {
                    // Registration can finish while the connection checks are still visible.
                    // Schedule its own hold even when Reduced Motion produces no transition frames.
                    wiring.hold(now, tx);
                }
                tx.focus(EMBEDDED_STAGE, tx.focus_visible());
            }
            WiringStage::Registration => {
                if wiring.hold(now, tx) {
                    return false;
                }
                wiring.stage = WiringStage::HealthChecks;
                wiring.hold_until = None;
                tx.focus(ENTER_WORKSTATION, tx.focus_visible());
                if !self.readiness_pending()
                    && self.readiness_error.is_none()
                    && matches!(self.readiness, Load::Idle | Load::Ready(_))
                    && !self.startup_health_observed_at(now)
                {
                    self.refresh_readiness();
                }
            }
            WiringStage::HealthChecks => return false,
        }
        true
    }

    fn startup_health_checks_pending(&self) -> bool {
        self.readiness_pending()
            || matches!(self.readiness, Load::Idle | Load::Pending | Load::Loading)
    }

    pub(crate) fn showing_embedded_health_checks(&self) -> bool {
        self.startup.active()
            && self.setup_gateway
            && self.is_local_backend()
            && self.registration.context.is_some()
            && self
                .startup
                .wiring
                .as_ref()
                .is_some_and(|wiring| wiring.stage == WiringStage::HealthChecks)
    }

    fn startup_health_observed_at(&self, now: f64) -> bool {
        self.readiness_received_at.is_some()
            && startup_checks::scoped_readiness(self).is_some_and(|readiness| {
                readiness.checks.is_empty()
                    || readiness.checks.iter().any(|check| {
                        self.readiness_check_applies(check)
                            && self.readiness_check_fresh_at(check, now)
                    })
            })
    }

    /// Render the settled Embedded folder chooser with synthetic effects.
    pub fn fixture_show_backend_choice(&mut self) {
        if self.fixture {
            self.startup = Startup::cold_launch();
        }
    }

    /// Select an initial backend in an effects-disabled scripted scene.
    pub fn fixture_show_startup_setup(&mut self, kind: BackendKind) {
        if self.fixture {
            self.fixture_show_backend_choice();
            self.choose_startup_destination(kind);
        }
    }

    /// Begin a connected Embedded fixture on the registration slide.
    pub fn fixture_show_embedded_registration(&mut self) {
        if self.fixture {
            self.startup.wiring = Some(Wiring {
                stage: WiringStage::Registration,
                hold_until: None,
            });
        }
    }

    /// Begin a connected Embedded setup fixture on the initial health slide.
    pub fn fixture_show_embedded_health_checks(&mut self) {
        if self.fixture {
            self.startup.wiring = Some(Wiring {
                stage: WiringStage::HealthChecks,
                hold_until: None,
            });
        }
    }

    /// Open setup after a user or fixture chooses a target.
    pub(crate) fn choose_startup_destination(&mut self, kind: BackendKind) {
        if !self.startup.active() || self.setup_gateway {
            return;
        }
        // An outstanding profile read can populate the catalog but must respect the explicit choice.
        self.connection_profiles.initial_selection_applied = true;
        self.startup.start_default_embedded = false;
        self.set_backend_kind(kind);
        self.setup_gateway = true;
        self.prefill_startup_distributed_url();
    }

    fn can_return_to_startup_choice(&self) -> bool {
        self.startup.active()
            && self.setup_gateway
            && (self.startup.reentry || self.is_local_backend() || !self.connected())
    }

    pub(crate) fn return_to_startup_choice(&mut self, tx: &mut Tx) {
        if !self.can_return_to_startup_choice() {
            return;
        }
        let draft = self.startup.distributed_origin_editing;
        let distributed = draft || !self.is_local_backend();
        // Leaving a pending attempt uses the same cancellation and stale-response fence as setup.
        if !draft
            && (self.is_local_backend()
                || self.connection.status == ConnectionStatus::Connecting
                || self.pairing.busy()
                || self.pairing.paused)
        {
            self.disconnect();
        }
        self.setup_gateway = false;
        self.startup.reset_setup();
        if distributed
            && self.startup.distributed_dialog_open()
            && self.dismiss_workstation_setup(tx)
        {
            return;
        }
        tx.instant();
        let key = if self.local_backend.stopping {
            SWITCH_STATUS.to_owned()
        } else if distributed || self.nightly_without_embedded() {
            DISTRIBUTED.to_owned()
        } else {
            START_EMBEDDED.to_owned()
        };
        tx.focus(key, tx.by_keys() || tx.focus_visible());
    }

    pub(crate) fn finish_gateway_setup(&mut self, tx: &mut Tx) {
        if self.startup.active() {
            self.finish_startup(tx);
            return;
        }
        self.setup_gateway = false;
        if self.settings_open && !self.settings_window.installed() {
            self.settings_open = false;
            tx.focus("open-workstation-settings", tx.by_keys());
        }
    }

    pub(crate) fn finish_startup(&mut self, tx: &mut Tx) {
        if !self.startup.active()
            || !self.connected()
            || self.registration.context.is_none()
            || self.startup.distributed_origin_editing
        {
            return;
        }
        if self.is_local_backend()
            && !self
                .startup
                .wiring
                .as_ref()
                .is_some_and(|wiring| wiring.stage == WiringStage::HealthChecks)
        {
            return;
        }
        let focus = if self.startup.reentry {
            self.startup
                .return_focus
                .filter(|key| {
                    matches!(
                        *key,
                        views::WORKSTATION_FOLDER_TOGGLE | views::WORKSTATION_CONNECTION_TOGGLE
                    )
                })
                .unwrap_or(views::WORKSTATION_FOLDER_TOGGLE)
        } else {
            "workspace-areas"
        };
        if self.is_local_backend() {
            self.remember_embedded_folder();
        }
        self.startup.finish();
        self.setup_gateway = false;
        self.page = app::Page::Workstation;
        tx.instant();
        self.focus_workstation_return(focus, tx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accessibility::FixtureAccessibility;
    use crate::app::Intent;
    use fleetworks_contracts::connect::RegistrationReceipt;
    use fleetworks_contracts::context::RegisteredContext;
    use fleetworks_contracts::readiness::ReadinessCheck;
    use fleetworks_contracts::readiness::ReadinessCheckId;
    use fleetworks_contracts::readiness::ReadinessState;
    use fleetworks_contracts::readiness::WorkstationReadiness;

    fn runtime(size: (f32, f32), reduced_motion: bool) -> rune::Runtime<State> {
        let mut state = State::fixture();
        state.startup = Startup::cold_launch();
        state.accessibility.fixture_override = Some(FixtureAccessibility {
            reduced_motion,
            ..FixtureAccessibility::default()
        });
        rune::Runtime::new(
            state,
            crate::app::view,
            size,
            rune::Env {
                system_dark: true,
                scale: 2.0,
            },
        )
    }

    fn key(runtime: &mut rune::Runtime<State>, key: rune::Key) {
        let event = rune::KeyEvent {
            key,
            mods: rune::Mods::default(),
        };
        runtime.key(event.clone());
        runtime.key_up(event);
    }

    fn click(runtime: &mut rune::Runtime<State>, key: &str) {
        let (x, y) = runtime
            .find(key)
            .unwrap_or_else(|| panic!("expected presented control {key}"));
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
    }

    fn assert_focused(runtime: &rune::Runtime<State>, key: &str) {
        assert!(
            runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(key) && element.focused && !element.exiting
            }),
            "expected focus on {key}"
        );
    }

    fn assert_opaque(runtime: &rune::Runtime<State>, key: &str) {
        let (_, opacity) = runtime
            .presented(key)
            .unwrap_or_else(|| panic!("expected presented {key}"));
        assert_eq!(opacity, 1.0, "{key} must be fully visible");
    }

    #[test]
    fn bundled_nightly_without_embedded_offers_offline_and_distributed() {
        let mut runtime = runtime((640.0, 480.0), true);
        runtime.state.venture.bundled = true;
        runtime.state.local_backend.binary_status =
            BinaryDiscoveryStatus::Missing("/private/path/argos-api-host".into());
        runtime.frame(0.0);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains(EMBEDDED_UNAVAILABLE));
        assert!(!tree.contains("/private/path"));
        assert!(runtime.find(START_EMBEDDED).is_none());
        assert!(runtime.find(LOCAL).is_none());
        assert!(runtime.find(DISTRIBUTED).is_some());
        runtime.state.connect_local();
        assert!(!runtime.state.intents.contains(&Intent::Connect));
        click(&mut runtime, CONTINUE_OFFLINE);
        runtime.frame(0.1);
        if runtime.find(views::WORKSTATION_FOLDER_TOGGLE).is_none() {
            click(&mut runtime, "workspace-areas");
            runtime.frame(0.12);
        }
        click(&mut runtime, views::WORKSTATION_FOLDER_TOGGLE);
        runtime.frame(0.15);
        assert!(runtime.find(views::CONNECT_EMBEDDED).is_none());
        assert_focused(&runtime, views::CONNECT_DISTRIBUTED);
        assert!(!runtime.state.intents.contains(&Intent::Connect));
    }

    #[test]
    fn embedded_fixture_preserves_synthetic_companion_discovery() {
        use crate::local_backend::BinaryDiscoveryStatus;

        let mut runtime = runtime((640.0, 480.0), false);
        runtime.state.venture.bundled = true;
        let synthetic = BinaryDiscoveryStatus::Ready("/fixture/bundle/argos-api-host".into());
        runtime.state.local_backend.binary_status = synthetic.clone();
        runtime.frame(0.0);
        click(&mut runtime, START_EMBEDDED);
        runtime.frame(0.2);
        assert_eq!(runtime.state.local_backend.binary_status, synthetic);

        runtime.state.connect_local();
        assert_eq!(runtime.state.local_backend.binary_status, synthetic);
    }

    #[test]
    fn folder_tiles_and_static_mark_are_visible_immediately_on_open_and_return() {
        for (size, reduced) in [
            ((640.0, 480.0), false),
            ((640.0, 480.0), true),
            ((1180.0, 780.0), false),
            ((1180.0, 780.0), true),
        ] {
            let mut runtime = runtime(size, reduced);
            runtime.frame(0.0);
            let ([orbit_x, orbit_y, orbit_w, orbit_h], _) = runtime
                .presented("startup-orbit")
                .expect("first-frame orbit");
            let ([_, controls_y, _, _], _) = runtime
                .presented("startup-choice-controls")
                .expect("first-frame controls");
            assert!(orbit_x >= 0.0 && orbit_y >= 0.0 && orbit_x + orbit_w <= size.0);
            assert!(
                orbit_y + orbit_h <= controls_y,
                "controls backing must leave the full orbit visible"
            );
            for (choice, name) in [
                (LOCAL, "Default folder"),
                (ADD_FOLDER, "Choose folder"),
                (START_EMBEDDED, "Start Embedded"),
                (DISTRIBUTED, "Connect to Distributed"),
                (CONTINUE_OFFLINE, "Continue offline"),
            ] {
                let ([x, y, w, h], alpha) = runtime.presented(choice).expect("first-frame tile");
                assert_eq!(
                    alpha, 1.0,
                    "folder choices must be ready on the first frame"
                );
                assert!(x >= 0.0 && y >= 0.0 && x + w <= size.0 && y + h <= size.1);
                assert!(runtime.elements().iter().any(|element| {
                    element.key.as_deref() == Some(choice)
                        && element
                            .label
                            .as_deref()
                            .is_some_and(|v| v.starts_with(name))
                }));
            }
            assert!(!runtime.state.intents.contains(&Intent::Connect));

            tick(&mut runtime, 0.7);
            assert_opaque(&runtime, LOCAL);
            assert_opaque(&runtime, ADD_FOLDER);
            key(&mut runtime, rune::Key::Tab);
            runtime.frame(0.03);
            key(&mut runtime, rune::Key::Enter);
            runtime.frame(0.30);
            assert_focused(&runtime, START_EMBEDDED);
            assert!(!runtime.state.intents.contains(&Intent::Connect));
            key(&mut runtime, rune::Key::Enter);
            tick(&mut runtime, 3.02);
            tick(&mut runtime, 3.25);
            assert_eq!(runtime.state.backend_kind, BackendKind::Local);
            assert_eq!(
                runtime.state.connection.status,
                ConnectionStatus::Connecting
            );
            assert!(runtime.find("startup-stage-starting").is_some());
            assert!(runtime.find("connect-local").is_none());
            assert!(runtime.state.intents.contains(&Intent::Connect));

            click(&mut runtime, "startup-back");
            runtime.frame(0.60);
            assert_opaque(&runtime, LOCAL);
            assert_opaque(&runtime, ADD_FOLDER);
            assert_opaque(&runtime, "startup-orbit");
            assert!(runtime.find("startup-orbit").is_some());
            assert!(runtime.find(ADD_FOLDER).is_some());

            assert_focused(&runtime, START_EMBEDDED);
            click(&mut runtime, ADD_FOLDER);
            runtime.frame(0.90);
            assert!(runtime.find("startup-folder-browse").is_some());
            assert!(runtime.find("startup-folder-path/value/input").is_some());
            assert!(runtime.find("workspace-areas").is_none());
            assert!(!runtime.state.connected());
            assert!(runtime.state.client.is_none());
            assert_eq!(
                runtime
                    .state
                    .intents
                    .iter()
                    .filter(|intent| matches!(intent, Intent::Connect))
                    .count(),
                1
            );
        }
    }

    #[test]
    fn chooser_keeps_its_scroll_viewport_when_resized_to_minimum() {
        let mut runtime = runtime((1440.0, 860.0), true);
        tick(&mut runtime, 0.4);
        runtime.set_viewport((640.0, 480.0), 1.0);
        runtime.frame(0.5);
        let ([_, _, _, height], _) = runtime
            .presented("startup-choice-controls")
            .expect("chooser scroll viewport");
        assert!(height >= CHOOSER_CONTROLS_MIN_HEIGHT - 0.5);
        runtime.frame(0.6);
        let start = runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(START_EMBEDDED))
            .expect("Start Embedded");
        assert_eq!(start.visible, start.rect);
        assert!(!runtime.state.intents.contains(&Intent::Connect));
    }

    #[test]
    fn workstation_setup_exit_and_active_folder_keep_the_embedded_connection() {
        let mut state = crate::tests::registered_fixture();
        state.backend_kind = BackendKind::Local;
        state.connection.origin =
            TextEdit::new(fleetworks_workstation::native::DEFAULT_LOCAL_ORIGIN);
        let epoch = state.connection.epoch;
        let mut runtime = rune::Runtime::new(
            state,
            crate::app::view,
            (640.0, 480.0),
            rune::Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.on_key = crate::app::spec().on_key;
        runtime.set_system_reduced_motion(true);
        runtime.frame(0.0);
        runtime.frame(0.02);
        let opener = views::WORKSTATION_FOLDER_TOGGLE;
        for (time, exit_key) in [
            (0.1, Some(Key::Escape)),
            (1.1, Some(Key::Enter)),
            (2.1, None),
        ] {
            if runtime.find(opener).is_none() {
                click(&mut runtime, "workspace-areas");
                runtime.frame(time - 0.04);
            }
            click(&mut runtime, opener);
            runtime.frame(time);
            click(&mut runtime, "workstation-folder-choose");
            runtime.frame(time + 0.1);
            assert!(runtime.find("workstation-stop-local-backend").is_none());
            assert!(runtime.find(ADD_FOLDER).is_some());
            assert!(!runtime
                .accessibility_json()
                .to_string()
                .contains("Stop Embedded"));
            assert!(runtime.elements().iter().any(|element| {
                element.key.as_deref() == Some(LOCAL) && element.focused && !element.exiting
            }));
            let ([x, y, width, height], _) = runtime.presented("startup-folder-grid").unwrap();
            let back = runtime
                .elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some(BACK))
                .expect("Back to Workstation");
            assert!(back
                .path
                .split('/')
                .any(|part| part == "startup-folder-list"));
            assert_eq!(back.visible, back.rect);
            assert!(back.rect[1] >= y + height);
            assert!((back.rect[0] + back.rect[2] / 2.0 - (x + width / 2.0)).abs() < 1.0);
            if let Some(exit_key) = exit_key {
                key(&mut runtime, exit_key);
            } else {
                click(&mut runtime, BACK);
            }
            runtime.frame(time + 0.2);
            assert!(!runtime.state.startup.active());
            assert!(runtime.state.connected());
            assert_eq!(runtime.state.connection.epoch, epoch);
            assert!(runtime.state.registration.context.is_some());
            let restored = if runtime.find(opener).is_some() {
                opener
            } else {
                "workspace-areas"
            };
            assert_focused(&runtime, restored);
        }
        assert!(!runtime.state.intents.contains(&Intent::Connect));
        assert!(!runtime.state.intents.contains(&Intent::StopLocalBackend));
    }

    #[test]
    fn editing_distributed_origin_keeps_active_backends_until_valid_submission() {
        use crate::pairing::PairingStage;
        use fleetworks_workstation::native::DEFAULT_LOCAL_ORIGIN;

        for (kind, active_origin) in [
            (BackendKind::Local, DEFAULT_LOCAL_ORIGIN),
            (BackendKind::Remote, "https://existing.example.test/"),
        ] {
            let opener = views::WORKSTATION_FOLDER_TOGGLE;
            let mut state = crate::tests::registered_fixture();
            state.backend_kind = kind;
            state.connection.origin = TextEdit::new(active_origin);
            state.pairing.fixture_enabled = true;
            let epoch = state.connection.epoch;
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
            runtime.set_system_reduced_motion(true);
            runtime.frame(0.0);
            click(&mut runtime, opener);
            runtime.frame(0.05);
            click(&mut runtime, views::CONNECT_DISTRIBUTED);
            runtime.frame(0.2);
            assert!(runtime.find("distributed-connection-dialog").is_some());
            assert!(runtime.find("workstation-status").is_some());
            assert!(runtime.find(GATEWAY_ORIGIN_INPUT).is_some());
            assert!(runtime.find("gateway-setup-done").is_none());
            let continue_button = runtime
                .elements()
                .into_iter()
                .find(|element| element.key.as_deref() == Some("gateway-change-origin"))
                .expect("Continue to pairing");
            assert!(continue_button.rect[3] > 0.0);
            assert_eq!(continue_button.visible, continue_button.rect);
            let registration = runtime.state.registration.context.clone();
            runtime.update(|state, _| {
                state
                    .startup
                    .distributed_origin
                    .replace_text("http://gateway.example.test");
            });
            runtime.frame(0.3);
            click(&mut runtime, "gateway-change-origin");
            runtime.frame(0.4);
            assert!(runtime.state.startup.distributed_origin_error.is_some());
            assert!(runtime.state.connected());
            assert_eq!(runtime.state.connection.epoch, epoch);
            assert_eq!(runtime.state.connection.origin.text, active_origin);

            key(&mut runtime, Key::Escape);
            runtime.frame(0.5);
            assert!(!runtime.state.startup.active());
            assert!(runtime.find("distributed-connection-dialog").is_none());
            assert!(runtime.find("workstation-status-actions").is_none());
            assert_focused(&runtime, opener);
            assert!(runtime.state.connected());
            assert_eq!(runtime.state.connection.epoch, epoch);

            click(&mut runtime, opener);
            runtime.frame(0.6);
            click(&mut runtime, views::CONNECT_DISTRIBUTED);
            runtime.frame(0.65);
            runtime.update(|state, _| {
                state
                    .startup
                    .distributed_origin
                    .replace_text("https://replacement.example.test");
            });
            runtime.frame(0.7);
            click(&mut runtime, "gateway-change-origin");
            runtime.frame(0.8);
            assert!(runtime.state.setup_gateway);
            assert!(runtime.find("distributed-connection-dialog").is_some());
            assert!(runtime.find("workstation-status").is_some());
            assert!(!runtime.state.startup.distributed_origin_editing);
            assert_ne!(runtime.state.connection.epoch, epoch);
            assert!(runtime.state.registration.context.is_none());
            assert_eq!(runtime.state.backend_kind, BackendKind::Remote);
            assert_eq!(
                runtime.state.connection.origin.text,
                "https://replacement.example.test/"
            );
            assert!(matches!(
                runtime.state.pairing.stage,
                PairingStage::Working(_)
            ));
            assert!(runtime.state.intents.contains(&Intent::PairingConnect));

            runtime.update(|state, _| {
                state.connection.status = ConnectionStatus::Connected;
                state.pairing.stage = PairingStage::Connected;
                state.registration.context = registration;
            });
            runtime.frame(0.9);
            click(&mut runtime, "gateway-setup-done");
            runtime.frame(1.0);
            assert!(!runtime.state.startup.active());
            assert!(runtime.find("distributed-connection-dialog").is_none());
            assert_focused(&runtime, opener);
            assert!(runtime.state.connected());
            assert_eq!(runtime.state.backend_kind, BackendKind::Remote);
        }
    }

    #[test]
    fn startup_and_reentry_keep_start_embedded_explicit_while_offline() {
        const CHOOSE_FOLDER: &str = "workstation-folder-choose";
        const AREAS: &str = "workspace-areas";
        const SWITCHER: &str = views::WORKSTATION_FOLDER_TOGGLE;
        const ACTIONS: &str = "workstation-status-actions";
        let mut runtime = runtime((640.0, 480.0), true);
        runtime.frame(0.0);
        assert!(runtime.find(DISTRIBUTED).is_some());
        click(&mut runtime, CONTINUE_OFFLINE);
        runtime.frame(0.1);
        assert!(!runtime.state.startup.active());
        assert!(runtime.find("screen-workstation").is_some());
        assert!(runtime.state.local_backend.state_dir.is_none());
        assert!(!runtime.state.intents.contains(&Intent::Connect));
        assert!(runtime.find("inbox-toggle").is_some());
        assert!(!runtime.state.inbox_available());
        assert!(runtime.find(ACTIONS).is_none());
        if runtime.find(SWITCHER).is_none() {
            click(&mut runtime, AREAS);
            runtime.frame(0.12);
        }
        click(&mut runtime, SWITCHER);
        runtime.frame(0.15);
        assert_focused(&runtime, CHOOSE_FOLDER);
        assert!(runtime.find(ACTIONS).is_some());
        assert!(runtime.find(views::CONNECT_EMBEDDED).is_some());
        assert!(runtime.find(views::CONNECT_DISTRIBUTED).is_some());
        assert!(!runtime.state.intents.contains(&Intent::Connect));

        click(&mut runtime, CHOOSE_FOLDER);
        runtime.frame(0.2);
        assert!(!runtime.state.connection_profiles.embedded_target_selected);
        click(&mut runtime, START_EMBEDDED);
        runtime.frame(0.25);
        assert!(runtime.state.connection_profiles.embedded_target_selected);
        assert!(runtime.state.intents.contains(&Intent::Connect));
        click(&mut runtime, BACK);
        runtime.frame(0.3);
        click(&mut runtime, BACK);
        runtime.frame(0.35);
        assert!(runtime.find("screen-workstation").is_some());
        assert!(runtime.find("inbox-toggle").is_some());
        assert!(!runtime.state.inbox_available());
        let epoch = runtime.state.connection.epoch;
        assert!(runtime.find(ACTIONS).is_none());
        if runtime.find(SWITCHER).is_none() {
            click(&mut runtime, AREAS);
            runtime.frame(0.4);
        }
        click(&mut runtime, SWITCHER);
        runtime.frame(0.45);
        assert!(runtime.find(views::CONNECT_EMBEDDED).is_some());
        click(&mut runtime, views::CONNECT_EMBEDDED);
        runtime.frame(0.5);
        assert!(runtime.state.startup.active());
        assert!(runtime.find("startup-folder-grid").is_some());
        assert!(!runtime.state.connected());
        assert_eq!(runtime.state.connection.epoch, epoch);
        click(&mut runtime, BACK);
        runtime.frame(0.55);
        assert!(!runtime.state.startup.active());
        assert!(runtime.find("screen-workstation").is_some());
        assert!(runtime.find(ACTIONS).is_none());
        let restored = if runtime.find(SWITCHER).is_some() {
            SWITCHER
        } else {
            AREAS
        };
        assert_focused(&runtime, restored);
    }

    #[test]
    fn distributed_dialog_stays_open_while_embedded_shuts_down() {
        use fleetworks_workstation::native::DEFAULT_LOCAL_ORIGIN;

        for cancel in [false, true] {
            let mut state = crate::tests::registered_fixture();
            state.backend_kind = BackendKind::Local;
            state.connection.origin = TextEdit::new(DEFAULT_LOCAL_ORIGIN);
            state.pairing.fixture_enabled = true;
            let mut runtime = rune::Runtime::new(
                state,
                crate::app::view,
                (640.0, 480.0),
                rune::Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.set_system_reduced_motion(true);
            runtime.frame(0.0);
            runtime.frame(0.02);

            click(&mut runtime, views::WORKSTATION_FOLDER_TOGGLE);
            runtime.frame(0.06);
            click(&mut runtime, views::CONNECT_DISTRIBUTED);
            runtime.frame(0.2);
            assert!(runtime.state.connected());
            assert!(runtime.find("distributed-connection-dialog").is_some());
            runtime.update(|state, _| {
                state.local_backend.stopping = true;
                state
                    .startup
                    .distributed_origin
                    .replace_text("https://gateway.example.test");
            });
            runtime.frame(0.3);
            click(&mut runtime, "gateway-change-origin");
            runtime.frame(0.4);
            assert!(runtime.state.startup.distributed_switch_pending());
            assert!(runtime.find("distributed-connection-dialog").is_some());
            assert!(runtime.find(SWITCH_STATUS).is_some());
            assert!(!runtime.state.intents.contains(&Intent::PairingConnect));

            if cancel {
                key(&mut runtime, Key::Escape);
                runtime.frame(0.5);
                assert!(!runtime.state.startup.active());
                assert!(!runtime.state.startup.distributed_switch_pending());
            }
            runtime.update(|state, _| state.local_backend.stopping = false);
            tick(&mut runtime, 0.6);
            assert_eq!(
                runtime.find("distributed-connection-dialog").is_some(),
                !cancel
            );
            assert_eq!(
                runtime.state.intents.contains(&Intent::PairingConnect),
                !cancel
            );
            if !cancel {
                key(&mut runtime, Key::Escape);
                runtime.frame(0.7);
                assert!(!runtime.state.startup.active());
                assert!(!runtime.state.pairing.busy());
                assert!(!runtime.state.connected());
            }
        }
    }

    #[test]
    fn selecting_a_new_embedded_folder_waits_for_shutdown_before_starting() {
        let mut runtime = runtime((640.0, 480.0), true);
        runtime.update(|state, tx| {
            state.backend_kind = BackendKind::Local;
            state.local_backend.state_dir = Some("/fixture/old-folder".into());
            state.local_backend.stopping = true;
            state.begin_startup_destination(Destination::Embedded(None), tx);
        });
        tick(&mut runtime, 0.1);
        assert!(runtime.find(SWITCH_STATUS).is_some());
        assert!(!runtime.state.setup_gateway);
        assert!(runtime.state.local_backend.state_dir.is_some());
        assert!(!runtime.state.intents.contains(&Intent::Connect));

        runtime.update(|state, _| state.local_backend.stopping = false);
        tick(&mut runtime, 0.2);
        assert!(runtime.state.setup_gateway);
        assert!(runtime.state.local_backend.state_dir.is_none());
        assert_eq!(
            runtime.state.connection.status,
            ConnectionStatus::Connecting
        );
        assert!(runtime.state.intents.contains(&Intent::Connect));
    }

    fn tick(runtime: &mut rune::Runtime<State>, clock: f64) {
        runtime.update(|state, tx| {
            state.clock = clock;
            if state.setup_gateway {
                state.poll_startup_wiring(clock, tx);
            } else {
                state.poll_startup_default(tx);
            }
        });
        runtime.frame(0.02);
    }

    #[test]
    fn cold_launch_selects_the_saved_embedded_folder_before_connecting() {
        use fleetworks_workstation::native::NativeContainer;

        let directory = tempfile::tempdir().expect("isolated fixture home");
        let home = directory.path().canonicalize().expect("real fixture home");
        let container = NativeContainer::open_settings(&home).expect("protected fixture folders");
        let catalog = container
            .add_local_backend_folder(0, home.join("Review folder"))
            .expect("save the test folder");
        let id = catalog.profiles[0].id.clone();
        let selected = container
            .select_connection_profile(catalog.revision, &id)
            .expect("remember the test folder");

        let mut runtime = runtime((640.0, 480.0), true);
        runtime.update(|state, _| {
            state.set_backend_kind(BackendKind::Local);
            state.connection_profiles.initial_selection_applied = true;
            state.complete_profile_catalog(0, Ok(selected));
        });
        runtime.frame(0.02);
        assert!(runtime.state.connection_profiles.selected_id.is_none());
        assert_eq!(runtime.state.selected_startup_folder(), Some(id.as_str()));
        assert!(!runtime.state.intents.contains(&Intent::Connect));
    }

    #[test]
    fn requested_default_start_waits_for_protected_folders_and_connects_once() {
        use std::sync::Arc;

        use fleetworks_workstation::native::NativeContainer;
        use fleetworks_workstation::native::DEFAULT_LOCAL_ORIGIN;

        let mut runtime = runtime((640.0, 480.0), true);
        runtime.state.startup.request_default_embedded();
        runtime.state.connection_profiles.selected_id = Some("last-saved-folder".into());
        runtime.state.local_backend.state_dir = Some("/fixture/saved-folder".into());
        tick(&mut runtime, 1.0);
        assert!(!runtime.state.intents.contains(&Intent::Connect));

        let directory = tempfile::tempdir().expect("isolated fixture home");
        let home = directory.path().canonicalize().expect("real fixture home");
        let container = NativeContainer::open_settings(&home).expect("protected fixture folders");
        runtime.state.workspaces.container = Some(Arc::new(container));
        tick(&mut runtime, 1.1);
        assert_eq!(
            runtime.state.connection.status,
            ConnectionStatus::Connecting
        );
        assert_eq!(runtime.state.connection.origin.text, DEFAULT_LOCAL_ORIGIN);
        assert!(runtime.state.connection_profiles.selected_id.is_none());
        assert!(runtime.state.local_backend.state_dir.is_none());
        assert!(runtime.state.setup_gateway);
        assert!(runtime.state.startup.wiring.is_some());
        assert!(runtime.find(ENTER_WORKSTATION).is_none());

        runtime.update(State::return_to_startup_choice);
        tick(&mut runtime, 1.2);
        assert!(!runtime.state.setup_gateway);
        assert_eq!(
            runtime
                .state
                .intents
                .iter()
                .filter(|intent| matches!(intent, Intent::Connect))
                .count(),
            1
        );
    }

    #[test]
    fn early_folder_selection_finishes_the_checklists_and_waits_for_enter() {
        for (size, reduced) in [
            ((640.0, 480.0), false),
            ((640.0, 480.0), true),
            ((1280.0, 800.0), false),
            ((1280.0, 800.0), true),
        ] {
            let mut runtime = runtime(size, reduced);
            tick(&mut runtime, 1.0);
            click(&mut runtime, START_EMBEDDED);
            runtime.frame(0.02);
            assert_eq!(
                runtime.state.connection.status,
                ConnectionStatus::Connecting
            );
            assert!(runtime.state.intents.contains(&Intent::Connect));
            assert!(runtime.find("startup-stage-starting").is_some());
            assert_opaque(&runtime, SETUP_MARK);
            assert!(runtime.find("startup-orbit-flight").is_none());
            let stable_setup_mark = runtime.presented(SETUP_MARK);

            runtime.update(|state, _| {
                state.page = app::Page::Brain;
                state.connection.status = ConnectionStatus::Connected;
                let receipt = RegistrationReceipt::new(
                    "synthetic-deployment".into(),
                    "synthetic-node".into(),
                    "synthetic-registration".into(),
                    Some("192.0.2.42".parse().unwrap()),
                    1,
                );
                state.registration.context = Some(
                    RegisteredContext::new(
                        receipt.clone(),
                        1,
                        1,
                        "synthetic-fresh-config-v1".into(),
                        "synthetic-access-1".into(),
                    )
                    .unwrap(),
                );
                observe_health_checks(state, receipt, ReadinessState::Ready);
            });
            let checklist_at = 1.05;
            tick(&mut runtime, checklist_at);
            assert_eq!(runtime.presented(SETUP_MARK), stable_setup_mark);
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains("Private backend connection: Passed"));
            tick(&mut runtime, checklist_at + 0.99);
            assert!(runtime.find("startup-wiring-connection-checks").is_some());
            assert!(runtime.find("startup-wiring-registration-checks").is_none());

            let registering_at = checklist_at + 1.01;
            tick(&mut runtime, registering_at);
            let tree = runtime.accessibility_json().to_string();
            assert!(tree.contains("Registered workstation access: Passed"));
            assert!(tree.contains("Step 2 of 3"));
            tick(&mut runtime, registering_at + 0.99);
            assert!(runtime.find("startup-wiring-registration-checks").is_some());
            assert!(runtime.find("screen-workstation").is_none());

            let health_at = registering_at + 1.01;
            tick(&mut runtime, health_at);
            let tree = runtime.accessibility_json().to_string();
            assert!(!tree.contains("Embedded health checks"));
            assert!(!tree.contains("Workstation folder · Default folder"));
            assert!(tree.contains("Gateway: Passed"));
            assert!(tree.contains("Actor catalog: Passed"));
            assert!(tree.contains("Step 3 of 3"));
            assert!(runtime.find("startup-embedded-actions").is_none());
            assert!(runtime.find("startup-back").is_none());
            let (checks, _) = runtime
                .presented("startup-wiring-health-checklist")
                .expect("health checklist");
            let (enter, _) = runtime
                .presented(ENTER_WORKSTATION)
                .expect("Enter Workstation");
            assert!(enter[1] >= checks[1] + checks[3], "{size:?}");
            let center_x = |rect: [f32; 4]| rect[0] + rect[2] * 0.5;
            assert!((center_x(enter) - center_x(checks)).abs() < 0.5, "{size:?}");
            assert!(runtime.find("screen-workstation").is_none());
            let workstation_at = health_at + 25.0;
            tick(&mut runtime, workstation_at);
            assert!(runtime.find("startup-wiring-health-checklist").is_some());
            assert!(runtime.find("screen-workstation").is_none());
            if reduced {
                click(&mut runtime, ENTER_WORKSTATION);
            } else {
                key(&mut runtime, rune::Key::Enter);
            }
            runtime.frame(0.02);
            assert!(!runtime.state.startup.active());
            assert_eq!(runtime.state.page, app::Page::Workstation);
            assert!(runtime.find("screen-workstation").is_some());
            assert!(runtime.find("inbox-qa-toggle").is_none());
            assert!(runtime.find("startup-orbit-flight").is_none());
            assert_opaque(&runtime, "suite-product-rail");
            tick(&mut runtime, workstation_at + 0.24);
            assert!(runtime.find("startup-orbit-flight").is_none());
            assert!(runtime.find("brand-mark").is_none());
            let (rail, opacity) = runtime
                .presented("suite-product-rail")
                .expect("product rail");
            assert_eq!(opacity, 1.0);
            assert!(rail[0] >= 0.0 && rail[1] >= 0.0);
        }
    }

    fn reach_embedded_health_checks(
        runtime: &mut rune::Runtime<State>,
        readiness: Load<WorkstationReadiness>,
    ) {
        tick(runtime, 1.0);
        click(runtime, START_EMBEDDED);
        runtime.frame(0.02);
        let registered = crate::tests::registered_fixture();
        runtime.update(|state, _| {
            state.connection.status = registered.connection.status;
            state.connection.capabilities = registered.connection.capabilities;
            state.registration.context = registered.registration.context;
            state.readiness = readiness;
        });
        tick(runtime, 2.0);
        tick(runtime, 3.01);
        tick(runtime, 4.02);
        assert!(runtime.find("startup-wiring-health-checklist").is_some());
        assert!(runtime.find("screen-workstation").is_none());
        assert!(runtime.find(ENTER_WORKSTATION).is_some());
    }

    #[test]
    fn a_new_workstation_can_enter_with_catalog_and_search_setup_pending() {
        let mut runtime = runtime((640.0, 480.0), true);
        reach_embedded_health_checks(&mut runtime, Load::Idle);
        let tree = runtime.accessibility_json().to_string();
        assert!(runtime.state.intents.contains(&Intent::Readiness));
        assert!(tree.contains("Gateway: Checking"));
        assert!(tree.contains("Actor catalog: Checking"));
        assert!(tree.contains("Actor search: Checking"));
        assert!(runtime.find("startup-wiring-health-check-jobs").is_none());

        runtime.update(|state, _| {
            let context = state
                .registration
                .context
                .as_ref()
                .expect("registered fixture");
            let receipt = RegistrationReceipt::new(
                context.deployment_id.clone(),
                context.workstation_id.clone(),
                context.registration_id.clone(),
                context.workstation_ip,
                context.registration_revision,
            );
            observe_health_checks(state, receipt, ReadinessState::NotReady);
        });
        tick(&mut runtime, 4.1);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Actor catalog: Needs setup"));
        assert!(tree.contains("Actor search: Needs setup"));
        assert!(runtime.find("screen-workstation").is_none());
        click(&mut runtime, ENTER_WORKSTATION);
        runtime.frame(0.02);
        assert!(runtime.find("screen-workstation").is_some());
        assert!(!runtime.state.intents.iter().any(|intent| matches!(
            intent,
            Intent::Maintenance { .. }
                | Intent::UploadDataset { .. }
                | Intent::DownloadGithubDataset { .. }
        )));
    }

    #[test]
    fn pending_and_failed_health_checks_leave_enter_workstation_available() {
        for (readiness, label) in [
            (
                Load::Failed("Checks unreachable".into()),
                "Gateway: Unavailable",
            ),
            (Load::Loading, "Gateway: Checking"),
        ] {
            let mut runtime = runtime((640.0, 480.0), true);
            reach_embedded_health_checks(&mut runtime, readiness);

            assert!(runtime.accessibility_json().to_string().contains(label));
            click(&mut runtime, ENTER_WORKSTATION);
            runtime.frame(0.02);
            assert!(runtime.find("screen-workstation").is_some());
        }
    }

    #[test]
    fn embedded_health_checks_refresh_while_waiting_to_enter() {
        let mut runtime = runtime((640.0, 480.0), true);
        reach_embedded_health_checks(&mut runtime, Load::Failed("Checks unreachable".into()));
        runtime.state.scoped_logs.window_focused = true;
        tick(&mut runtime, 4.03);
        assert!(runtime.find(ENTER_WORKSTATION).is_some());
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Gateway: Unavailable"));
        assert!(runtime.state.maintenance_checks_due(4.03));

        runtime.update(|state, _| {
            state.refresh_readiness();
            let context = state
                .registration
                .context
                .as_ref()
                .expect("registered fixture");
            let receipt = RegistrationReceipt::new(
                context.deployment_id.clone(),
                context.workstation_id.clone(),
                context.registration_id.clone(),
                context.workstation_ip,
                context.registration_revision,
            );
            observe_health_checks(state, receipt, ReadinessState::NotReady);
            let Load::Ready(readiness) = &mut state.readiness else {
                panic!("expected registered health");
            };
            for check in &mut readiness.checks {
                check.fresh_for_ms = 3_000;
            }
        });
        tick(&mut runtime, 4.04);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains("Gateway: Passed"));
        assert!(tree.contains("Actor catalog: Needs setup"));
        assert!(runtime.find(ENTER_WORKSTATION).is_some());
        assert!(!runtime.state.maintenance_checks_due(6.5));
        assert!(runtime.state.maintenance_checks_due(7.1));
        tick(&mut runtime, 7.1);
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Gateway: Last ready"));
    }

    #[test]
    fn embedded_wiring_stays_on_pending_and_failed_checks_until_the_user_can_retry() {
        let mut runtime = runtime((640.0, 480.0), true);
        tick(&mut runtime, 1.0);
        click(&mut runtime, START_EMBEDDED);
        runtime.frame(0.02);
        runtime.update(|state, _| {
            state.local_backend.binary_status =
                BinaryDiscoveryStatus::Ready("/fixture/bundle/argos-api-host".into());
            state.connection.status =
                ConnectionStatus::Failed("The private backend timed out.".into());
        });
        tick(&mut runtime, 3.0);
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Private backend connection: Failed"));
        click(&mut runtime, "connect-local");
        runtime.frame(0.02);
        runtime.update(|state, _| {
            state.connection.status = ConnectionStatus::Connected;
            state.registration.receipt = Load::Loading;
        });
        tick(&mut runtime, 4.0);
        tick(&mut runtime, 5.01);
        tick(&mut runtime, 6.1);
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Registered workstation access: Checking"));
        assert!(runtime.find("screen-workstation").is_none());

        runtime.update(|state, _| {
            let mut capabilities = fleetworks_contracts::capabilities::Capabilities::default();
            capabilities
                .permissions
                .push(fleetworks_contracts::context::Permission::RegisterWorkstation);
            state.connection.capabilities = Some(capabilities);
            state.registration.receipt = Load::Failed("The workstation could not register.".into());
        });
        tick(&mut runtime, 6.2);
        assert!(runtime
            .accessibility_json()
            .to_string()
            .contains("Registered workstation access: Failed"));
        click(&mut runtime, "workstation-register");
        runtime.frame(0.02);
        assert!(runtime.state.intents.contains(&Intent::Register));

        let registration = crate::tests::registered_fixture().registration.context;
        runtime.update(|state, _| state.registration.context = registration);
        tick(&mut runtime, 6.3);
        click(&mut runtime, "startup-back");
        runtime.frame(0.02);
        tick(&mut runtime, 6.4);
        assert!(runtime.find(LOCAL).is_some());
        click(&mut runtime, START_EMBEDDED);
        runtime.frame(0.02);
        tick(&mut runtime, 7.4);
        assert!(runtime.find("startup-wiring-connection-checks").is_some());
        assert!(runtime.find("screen-workstation").is_none());
    }

    #[test]
    fn registration_failure_shows_its_recovery_during_the_connection_hold() {
        let mut runtime = runtime((640.0, 480.0), true);
        tick(&mut runtime, 1.0);
        click(&mut runtime, START_EMBEDDED);
        runtime.frame(0.02);
        runtime.update(|state, _| {
            let mut capabilities = fleetworks_contracts::capabilities::Capabilities::default();
            capabilities
                .permissions
                .push(fleetworks_contracts::context::Permission::RegisterWorkstation);
            state.connection.capabilities = Some(capabilities);
            state.connection.status = ConnectionStatus::Connected;
            state.registration.receipt = Load::Loading;
        });
        tick(&mut runtime, 2.0);
        assert!(runtime.find("startup-wiring-connection-checks").is_some());

        runtime.update(|state, _| {
            state.registration.receipt = Load::Failed("The workstation could not register.".into());
        });
        tick(&mut runtime, 2.1);
        assert!(runtime.find("workstation-register").is_some());
        assert!(runtime.find(ENTER_WORKSTATION).is_none());
    }

    fn observe_health_checks(
        state: &mut State,
        receipt: RegistrationReceipt,
        actor_state: ReadinessState,
    ) {
        let observed = "2026-11-19T00:00:00Z";
        let checks = [
            (
                ReadinessCheckId::Gateway,
                ReadinessState::Ready,
                "gateway_reachable",
            ),
            (
                ReadinessCheckId::Jobs,
                ReadinessState::NotApplicable,
                "embedded_backend",
            ),
            (
                ReadinessCheckId::ActorCatalog,
                actor_state,
                "database_seed_incomplete",
            ),
            (
                ReadinessCheckId::ActorSearch,
                actor_state,
                "index_not_built",
            ),
        ]
        .into_iter()
        .map(|(id, observation, reason)| {
            let mut check = ReadinessCheck::new(
                id,
                observation,
                reason.into(),
                String::new(),
                observed.into(),
            );
            check.fresh_for_ms = 60_000;
            check
        })
        .collect();
        let mut readiness =
            WorkstationReadiness::new(receipt.deployment_id.clone(), observed.into(), checks);
        readiness.registration = Some(receipt);
        state.readiness = Load::Ready(readiness);
        state.readiness_received_at = Some(state.clock);
    }

    #[test]
    fn backend_choice_capture_has_the_fixture_marker() {
        let mut state = State::fixture();
        state.fixture_show_backend_choice();
        let mut runtime = rune::Runtime::new(
            state,
            crate::app::view,
            (640.0, 480.0),
            rune::Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        assert!(runtime.find("startup-choose").is_some());
        assert!(runtime.find("fixture-marker").is_some());
    }
}
