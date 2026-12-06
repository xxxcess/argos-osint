//! Apps tab, Workstation Status Apps row, BBK setup and the live board.

use fleetworks_contracts::bbk::ActionKind;
use fleetworks_contracts::bbk::AppEntry;
use fleetworks_contracts::bbk::AutopilotDecision;
use fleetworks_contracts::bbk::Cell;
use fleetworks_contracts::bbk::Command;
use fleetworks_contracts::bbk::Controller;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::DecisionStage;
use fleetworks_contracts::bbk::EventKind;
use fleetworks_contracts::bbk::EventRecord;
use fleetworks_contracts::bbk::Fright;
use fleetworks_contracts::bbk::Outcome;
use fleetworks_contracts::bbk::Posture;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::SessionView;
use fleetworks_contracts::bbk::StageKind;
use fleetworks_contracts::bbk::StageOption;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::Trace;
use fleetworks_contracts::bbk::UnitKind;
use fleetworks_contracts::bbk::UnitView;
use rune::Cx;
use rune::Drag;
use rune::El;
use rune::Key;
use rune::Phase;
use rune_kit::Kit;
use rune_kit::SegmentedControl;

use crate::accessibility::ViewPreferences;
use crate::app::Load;
use crate::app::State;
use crate::bbk;
use crate::bbk::BoardMode;
use crate::bbk::Screen;
use crate::icons;
use crate::material;
use crate::material::MetalFinish;
use crate::theme;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

/// Board element key; owns pointer drag and keyboard input.
pub(crate) const BOARD: &str = "bbk-board";
const MIN_CELL: f32 = 22.0;
const MAX_CELL: f32 = 40.0;

fn team_color(team: Team) -> rune::Color {
    match team {
        Team::P1 => theme::hex(theme::ACCENT),
        Team::P2 => theme::hex(theme::MOLTEN_ACCENT),
    }
}

fn team_name(team: Team) -> &'static str {
    match team {
        Team::P1 => "Player 1",
        Team::P2 => "Player 2",
    }
}

/// What the board highlights on top of the projected view.
#[derive(Clone, Copy, Default)]
pub(crate) struct Overlay<'a> {
    pub(crate) trace: Option<&'a Trace>,
    pub(crate) cursor: Option<Cell>,
    pub(crate) mode: Option<BoardMode>,
    /// Interactive boards accept pointer drag and keys; replay boards are read-only.
    pub(crate) interactive: bool,
    /// Events received this turn: blasts and ghost hits flash on the board.
    pub(crate) recent: &'a [EventRecord],
}

/// Cells caught by this turn's explosions, and units hit by ghosts this turn.
fn turn_effects(view: &SessionView, recent: &[EventRecord]) -> (Vec<Cell>, Vec<String>) {
    let mut blasts = Vec::new();
    let mut haunted = Vec::new();
    for record in recent.iter().filter(|record| record.turn == view.turn) {
        match &record.kind {
            EventKind::Explosion { cell, .. } => blasts.push(*cell),
            EventKind::GhostAttack { target, .. } => haunted.push(target.clone()),
            _ => {}
        }
    }
    (blasts, haunted)
}

fn in_field(view: &SessionView, cell: Cell) -> Option<Team> {
    view.units.iter().find_map(|unit| {
        let field = unit
            .field
            .as_ref()
            .filter(|field| field.active && unit.alive)?;
        (unit.cell.distance(cell) <= field.radius).then_some(unit.team)
    })
}

fn target_ok(view: &SessionView, mode: Option<BoardMode>, cell: Cell) -> bool {
    let (Some(BoardMode::Target(kind)), Some(unit)) = (mode, view.active()) else {
        return false;
    };
    bbk::spend_for(view, unit, kind, Some(cell), bbk::rules_of(view)).is_some()
}

fn cell_size(width: f32, height: f32) -> f32 {
    let board = f32::from(Ruleset::current().board_size);
    (width.min(height.max(MIN_CELL * board)) / board).clamp(MIN_CELL, MAX_CELL)
}

fn cell_at(x: f32, y: f32, size: f32) -> Cell {
    let last = f32::from(Ruleset::current().board_size - 1);
    let clamp = |value: f32| (value / size).floor().clamp(0.0, last);
    // Values are clamped to the board, so they fit in u8.
    Cell::new(clamp(x) as u8, clamp(y) as u8)
}

fn unit_token(unit: &UnitView, size: f32, kit: &Kit) -> El {
    let color = team_color(unit.team);
    let letter = unit.kind.letter().to_string();
    let mut token = rune::col()
        .size(size - 6.0, size - 6.0)
        .radius(999.0)
        .center()
        .fill(color.alpha(if unit.alive { 0.22 } else { 0.06 }))
        .border(
            if unit.controller == Controller::Autopilot {
                2.0
            } else {
                1.0
            },
            color,
        )
        .child(
            rune::text(letter)
                .font(kit.ty.small_medium)
                .color(if unit.alive { color } else { kit.c.text_muted })
                .a11y_hidden(),
        );
    if unit.alive && size >= 30.0 {
        token = token.child(
            rune::text(format!("{}", unit.health))
                .font(kit.ty.small)
                .color(kit.c.text_base)
                .a11y_hidden(),
        );
    }
    token
}

fn cell_label(view: &SessionView, cell: Cell) -> String {
    let mut parts = vec![format!("Cell {}, {}", cell.x, cell.y)];
    if let Some(unit) = view.occupant(cell) {
        parts.push(format!(
            "{} {} {}, {} health, {} shield",
            team_name(unit.team),
            unit.kind.title(),
            unit.id,
            unit.health,
            unit.shield
        ));
    }
    for bomb in view.bombs.iter().filter(|bomb| bomb.cell == cell) {
        parts.push(format!(
            "{} bomb, explodes at end of turn {}",
            team_name(bomb.team),
            bomb.fuse_ends_turn
        ));
    }
    if let Some(team) = in_field(view, cell) {
        parts.push(format!("inside {} field", team_name(team)));
    }
    parts.join(", ")
}

/// Shared board renderer for live play and the timeline.
pub(crate) fn board(
    key: &str,
    view: &SessionView,
    overlay: Overlay<'_>,
    size: f32,
    kit: &Kit,
) -> El {
    let rules = Ruleset::current();
    let splash = bbk::rules_of(view)
        .bomb_splash_radius
        .max(bbk::rules_of(view).throw_splash_radius);
    let (blasts, haunted) = turn_effects(view, overlay.recent);
    let mut grid = rune::col().gap(0.0);
    for y in 0..rules.board_size {
        let mut row = rune::row().gap(0.0);
        for x in 0..rules.board_size {
            let cell = Cell::new(x, y);
            let traced = overlay
                .trace
                .is_some_and(|trace| trace.cells.contains(&cell));
            let path_end = overlay
                .trace
                .is_some_and(|trace| trace.end() == cell && !trace.cells.is_empty());
            let field = in_field(view, cell);
            let target = target_ok(view, overlay.mode, cell);
            let blast = blasts
                .iter()
                .map(|center| center.distance(cell))
                .filter(|distance| *distance <= splash)
                .min();
            let ghost_hit = view
                .occupant(cell)
                .is_some_and(|unit| haunted.contains(&unit.id));
            let base = if (x + y) % 2 == 0 {
                theme::hex(theme::SURFACE)
            } else {
                theme::hex(theme::SURFACE_RAISED)
            };
            let fill = if traced {
                theme::hex(theme::ACCENT).alpha(if path_end { 0.42 } else { 0.24 })
            } else if target {
                theme::hex(theme::STATUS_OK).alpha(0.22)
            } else if let Some(distance) = blast {
                theme::hex(theme::STATUS_WARN).alpha(if distance == 0 { 0.70 } else { 0.42 })
            } else if ghost_hit {
                theme::hex(theme::STATUS_ERR).alpha(0.45)
            } else if let Some(team) = field {
                team_color(team).alpha(0.10)
            } else {
                base
            };
            let mut tile = rune::col()
                .key(format!("{key}-cell-{x}-{y}"))
                .size(size, size)
                .center()
                .fill(fill)
                .border(
                    if overlay.cursor == Some(cell) {
                        2.0
                    } else {
                        0.5
                    },
                    if overlay.cursor == Some(cell) {
                        theme::hex(theme::ACCENT_HIGHLIGHT)
                    } else {
                        theme::hex(theme::BORDER_SUBTLE).alpha(0.6)
                    },
                )
                .a11y_hidden();
            if let Some(unit) = view.occupant(cell) {
                tile = tile.child(unit_token(unit, size, kit));
            } else if let Some(bomb) = view.bombs.iter().find(|bomb| bomb.cell == cell) {
                tile = tile.child(
                    rune::text(if bomb.public { "◉" } else { "●" })
                        .font(kit.ty.small_medium)
                        .color(team_color(bomb.team))
                        .a11y_hidden(),
                );
            }
            row = row.child(tile);
        }
        grid = grid.child(row);
    }
    let summary = view
        .units
        .iter()
        .filter(|unit| unit.alive)
        .map(|unit| format!("{} at {}, {}", unit.id, unit.cell.x, unit.cell.y))
        .collect::<Vec<_>>()
        .join("; ");
    let mut el = rune::col()
        .key(key.to_owned())
        .role("group")
        .label("BBK board")
        .description(format!(
            "14 by 14 field. {summary}. {}",
            overlay
                .cursor
                .map(|cell| cell_label(view, cell))
                .unwrap_or_default()
        ))
        .radius(6.0)
        .border(1.0, theme::hex(theme::BORDER_SUBTLE))
        .child(grid);
    if overlay.interactive {
        el = el
            .focusable(true)
            .focus_ring(2.0, 2.0, kit.c.border_focus)
            .on_drag(move |state: &mut State, drag: &mut Drag, _tx| {
                let cell = cell_at(drag.x, drag.y, size);
                match drag.phase {
                    Phase::Down => state.bbk_board_down(cell),
                    Phase::Move => state.bbk_board_drag(cell),
                    Phase::Up if drag.cancelled() => {
                        state.bbk_board_escape();
                    }
                    Phase::Up => {
                        let dragged = drag.dx.abs() + drag.dy.abs() > 4.0;
                        state.bbk_board_up(cell, dragged);
                    }
                }
            })
            .on_key(|state: &mut State, event, _tx| {
                if event.mods != rune::Mods::default() {
                    return false;
                }
                match &event.key {
                    Key::Up => state.bbk_board_arrow(0, -1),
                    Key::Down => state.bbk_board_arrow(0, 1),
                    Key::Left => state.bbk_board_arrow(-1, 0),
                    Key::Right => state.bbk_board_arrow(1, 0),
                    Key::Enter => state.bbk_board_enter(),
                    Key::Text(text) if text == " " => state.bbk_board_enter(),
                    _ => return false,
                }
                true
            });
    }
    el
}

fn app_avatar(kit: &Kit) -> El {
    rune::row()
        .size(46.0, 46.0)
        .radius(23.0)
        .center()
        .fill(kit.c.layer_01)
        .border(1.0, StatusTone::Accent.border())
        .child(
            rune::icon(&icons::BBK, 20.0)
                .color(theme::hex(theme::MOLTEN_ACCENT))
                .a11y_hidden(),
        )
}

fn app_tile(app: &AppEntry, key_prefix: &str, preferences: ViewPreferences, kit: &Kit) -> El {
    let resume = app.resume_session.clone();
    let mut actions = rune::row().gap(8.0).child(
        ActionButton::new("New game")
            .key(format!("{key_prefix}-open"))
            .icon(&icons::PLUS)
            .finish(MetalFinish::Fractured)
            .on_press_tx(|state: &mut State, tx| state.open_bbk(None, tx))
            .build(kit, preferences, None),
    );
    if let Some(session) = resume {
        actions = actions.child(
            ActionButton::new("Resume game")
                .key(format!("{key_prefix}-resume"))
                .icon(&icons::CHEVRON_RIGHT)
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(move |state: &mut State, tx| state.open_bbk(Some(session.clone()), tx))
                .build(kit, preferences, None),
        );
    }
    material::glass_panel(
        rune::row()
            .key(format!("{key_prefix}-{}", app.id))
            .role("listitem")
            .label(format!("{}: {}", app.title, app.subtitle))
            .w_full()
            .min_w(0.0)
            .padding(12.0)
            .gap(12.0)
            .radius(12.0)
            .center_y()
            .child(app_avatar(kit))
            .child(
                rune::col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(heading(app.title.clone(), kit))
                    .child(quiet(app.subtitle.clone(), kit)),
            )
            .child(actions),
        preferences,
    )
}

fn not_ready_text(state: &State) -> String {
    match &state.bbk.apps {
        Load::Ready(status) => status
            .apps
            .iter()
            .find_map(|app| app.detail.clone())
            .map_or_else(
                || "No apps are ready yet.".to_owned(),
                |detail| format!("No apps are ready yet. {detail}."),
            ),
        Load::Failed(error) => format!("Apps are unavailable: {error}"),
        _ => "Checking apps…".to_owned(),
    }
}

/// Workstation Status row below Active work and Activity. Lists healthy apps only.
pub(crate) fn apps_row(state: &State, preferences: ViewPreferences, kit: &Kit) -> Option<El> {
    if !state.apps_supported() {
        return None;
    }
    let apps = bbk::listed_apps(&state.bbk.apps);
    let mut body = rune::col()
        .key("workstation-apps")
        .role("region")
        .label("Apps")
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .padding(12.0)
        .radius(12.0)
        .child(ui_components::section_header(
            &icons::APPS,
            "Apps",
            None,
            None,
            None,
            kit,
        ));
    if apps.is_empty() {
        body = body.child(quiet(not_ready_text(state), kit).key("workstation-apps-empty"));
    }
    let mut list = rune::col().role("list").w_full().gap(8.0);
    for app in &apps {
        list = list.child(app_tile(app, "workstation-app", preferences, kit));
    }
    Some(material::glass_panel(body.child(list), preferences))
}

/// The Apps destination.
pub(crate) fn apps_page(state: &State, cx: &mut Cx<State>, kit: &Kit, layers: &mut Vec<El>) -> El {
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    let body = match state.bbk.screen {
        Screen::List => apps_list(state, preferences, kit),
        Screen::Setup => setup(state, cx, preferences, kit),
        Screen::Game => game(state, cx, preferences, kit, layers),
    };
    crate::views::scroll(body, "apps-scroll")
}

fn apps_list(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let mut body = rune::col()
        .key("apps-list")
        .w_full()
        .gap(12.0)
        .child(heading("Apps", kit).role("heading"));
    if !state.apps_supported() {
        return body.child(quiet(
            "Apps run on the Embedded backend for a registered workstation.",
            kit,
        ));
    }
    let apps = bbk::listed_apps(&state.bbk.apps);
    if apps.is_empty() {
        body = body.child(quiet(not_ready_text(state), kit).key("apps-empty"));
        if matches!(state.bbk.apps, Load::Failed(_)) {
            body = body.child(
                ActionButton::new("Retry")
                    .key("apps-retry")
                    .icon(&icons::REFRESH)
                    .on_press(|state: &mut State| state.refresh_apps())
                    .build(kit, preferences, None),
            );
        }
    }
    let mut list = rune::col().role("list").w_full().gap(8.0);
    for app in &apps {
        list = list.child(app_tile(app, "apps-app", preferences, kit));
    }
    body.child(list)
}

fn back_button(kit: &Kit, preferences: ViewPreferences) -> El {
    ActionButton::new("Back to Apps")
        .key("bbk-back")
        .icon(&icons::CHEVRON_LEFT)
        .finish(MetalFinish::Gunmetal)
        .on_press_tx(|state: &mut State, tx| {
            state.bbk_back_to_list();
            tx.focus("apps-app-open", tx.focus_visible());
        })
        .build(kit, preferences, None)
}

fn roster_panel(
    state: &State,
    team: Team,
    autopilot_available: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let roster = &state.bbk.setup.rosters[team.index()];
    let max = usize::from(Ruleset::current().max_units);
    let mut rows = rune::col()
        .role("list")
        .label(format!("{} roster", team_name(team)))
        .w_full()
        .gap(6.0);
    for (index, entry) in roster.iter().enumerate() {
        let len = roster.len();
        let key = format!("bbk-{}-row-{index}", team.label());
        let controls = rune::row()
            .gap(4.0)
            .child(
                ActionButton::icon_only("Move up", &icons::CHEVRON_LEFT)
                    .key(format!("{key}-up"))
                    .disabled(index == 0)
                    .on_press(move |state: &mut State| state.bbk_move_unit(team, index, true))
                    .build(kit, preferences, None),
            )
            .child(
                ActionButton::icon_only("Move down", &icons::CHEVRON_RIGHT)
                    .key(format!("{key}-down"))
                    .disabled(index + 1 >= len)
                    .on_press(move |state: &mut State| state.bbk_move_unit(team, index, false))
                    .build(kit, preferences, None),
            )
            .child(
                ActionButton::icon_only("Remove", &icons::TRASH)
                    .key(format!("{key}-remove"))
                    .disabled(len <= 1)
                    .on_press(move |state: &mut State| state.bbk_remove_unit(team, index))
                    .build(kit, preferences, None),
            );
        rows = rows.child(
            rune::col()
                .key(key.clone())
                .role("listitem")
                .w_full()
                .gap(4.0)
                .child(
                    rune::row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            rune::text(format!("{}.", index + 1))
                                .font(kit.ty.small_medium)
                                .color(kit.c.text_muted),
                        )
                        .child(
                            rune::text(entry.kind.title())
                                .grow(1.0)
                                .font(kit.ty.body_medium)
                                .color(team_color(team)),
                        )
                        .child(controls),
                )
                .child(ui_components::inline_toggle_row(
                    format!("{key}-autopilot"),
                    entry.autopilot && autopilot_available,
                    "Auto pilot",
                    Some(if entry.autopilot && autopilot_available {
                        "On"
                    } else {
                        "Off"
                    }),
                    !autopilot_available,
                    kit,
                    move |state: &mut State| state.bbk_toggle_autopilot(team, index),
                )),
        );
    }
    let mut add = rune::row().gap(6.0);
    for kind in UnitKind::ALL {
        add = add.child(
            ActionButton::new(format!("Add {}", kind.title()))
                .key(format!("bbk-{}-add-{}", team.label(), kind.letter()))
                .icon(&icons::PLUS)
                .finish(MetalFinish::ObsidianPill)
                .disabled(roster.len() >= max)
                .on_press(move |state: &mut State| state.bbk_add_unit(team, kind))
                .build(kit, preferences, None),
        );
    }
    material::glass_panel(
        rune::col()
            .key(format!("bbk-roster-{}", team.label()))
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .padding(12.0)
            .radius(12.0)
            .child(
                rune::text(format!(
                    "{} · {} of {max} units",
                    team_name(team),
                    roster.len()
                ))
                .font(kit.ty.body_medium)
                .color(team_color(team)),
            )
            .child(rows)
            .child(add),
        preferences,
    )
}

fn setup(state: &State, cx: &Cx<State>, preferences: ViewPreferences, kit: &Kit) -> El {
    let autopilot = state.bbk_setup_autopilot();
    let wide = cx
        .layout_size("page-content")
        .is_some_and(|size| size[0] >= 760.0);
    let p1 = roster_panel(state, Team::P1, autopilot.available, preferences, kit);
    let p2 = roster_panel(state, Team::P2, autopilot.available, preferences, kit);
    let rosters = if wide {
        rune::row()
            .w_full()
            .gap(12.0)
            .items_start()
            .child(p1.grow(1.0).min_w(0.0))
            .child(p2.grow(1.0).min_w(0.0))
    } else {
        rune::col().w_full().gap(12.0).child(p1).child(p2)
    };
    let mut body = rune::col()
        .key("bbk-setup")
        .w_full()
        .gap(12.0)
        .child(
            rune::row()
                .gap(12.0)
                .center_y()
                .child(back_button(kit, preferences))
                .child(heading("New BBK game", kit).role("heading")),
        )
        .child(quiet(
            format!(
                "Each player locks a turn order of 1 to 3 units. When you start, one player is \
                 drawn 50/50 to go first; their first unit moves first, with {} AP on that one \
                 turn. Players then alternate. From unit turn {}, sudden death shrinks Banner \
                 fields each round, and {} rounds without damage end the game on total health.",
                Ruleset::current().first_turn_ap,
                Ruleset::current().sudden_death_turn,
                Ruleset::current().sudden_death_quiet_rounds,
            ),
            kit,
        ));
    if let Some(reason) = autopilot.reason.clone() {
        body = body.child(
            rune::row()
                .key("bbk-autopilot-unavailable")
                .role("status")
                .w_full()
                .gap(8.0)
                .center_y()
                .child(ui_components::status_pill(
                    "Auto pilot off",
                    Some(&icons::ALERT),
                    StatusTone::Warn,
                    kit,
                ))
                .child(quiet(reason, kit).grow(1.0).min_w(0.0))
                .child(
                    ActionButton::new("Open Settings")
                        .key("bbk-open-settings")
                        .icon(&icons::SETTINGS)
                        .on_press(State::open_workstation_settings)
                        .build(kit, preferences, None),
                ),
        );
    }
    body = body.child(rosters);
    if let Some(error) = &state.bbk.error {
        body = body.child(line(error.clone(), kit).key("bbk-error").role("alert"));
    }
    body.child(
        ActionButton::new("Lock rosters & start")
            .key("bbk-start")
            .icon(&icons::CHEVRON_RIGHT)
            .finish(MetalFinish::FracturedConfirm)
            .busy(state.bbk.busy)
            .on_press(|state: &mut State| state.bbk_start())
            .build(kit, preferences, None),
    )
}

fn fright_label(fright: Fright) -> Option<&'static str> {
    match fright {
        Fright::None => None,
        Fright::Pending => Some("Frightened next turn"),
        Fright::Active => Some("Frightened: 1 AP lost"),
        Fright::ActiveAndPending => Some("Frightened now and next turn"),
    }
}

fn unit_line(view: &SessionView, unit: &UnitView, kit: &Kit) -> El {
    let mut parts = vec![format!(
        "{} {} · {} HP{}",
        unit.id,
        unit.kind.title(),
        unit.health,
        if unit.shield > 0 {
            format!(" · {} shield", unit.shield)
        } else {
            String::new()
        }
    )];
    if !unit.alive {
        parts.push("Defeated".to_owned());
    }
    if unit.controller == Controller::Autopilot {
        parts.push(if view.autopilot.available {
            "Auto pilot".to_owned()
        } else {
            "Auto pilot off: manual".to_owned()
        });
    }
    if let Some(field) = unit.field.as_ref() {
        let ghosts = field
            .ghosts
            .iter()
            .map(|ghost| {
                format!(
                    "ghost {} {}",
                    ghost.slot + 1,
                    if ghost.ready { "Ready" } else { "Spent" }
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        parts.push(format!(
            "field {} ({ghosts})",
            if field.active { "on" } else { "off" }
        ));
    }
    if let Some(fright) = fright_label(unit.fright) {
        parts.push(fright.to_owned());
    }
    rune::text(parts.join(" · "))
        .key(format!("bbk-unit-{}", unit.id))
        .font(kit.ty.small)
        .color(if unit.alive {
            team_color(unit.team)
        } else {
            kit.c.text_muted
        })
        .wrap()
}

fn action_buttons(
    state: &State,
    view: &SessionView,
    unit: &UnitView,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let rules = bbk::rules_of(view);
    let kinds: Vec<ActionKind> = match unit.kind {
        UnitKind::Knight => vec![ActionKind::Attack],
        UnitKind::Bomber => vec![ActionKind::PlantBomb, ActionKind::ThrowBomb],
        UnitKind::Banner => {
            let on = unit.field.as_ref().is_some_and(|field| field.active);
            vec![if on {
                ActionKind::FieldOff
            } else {
                ActionKind::FieldOn
            }]
        }
    };
    let mut actions = rune::row().key("bbk-actions").gap(6.0).flex_wrap();
    for kind in kinds {
        let cost = rules.action_cost(kind).unwrap_or(0);
        let selected = state.bbk.mode == BoardMode::Target(kind);
        let capped = kind == ActionKind::Attack && bbk::attacks_left(view, unit) == 0;
        actions = actions.child(
            ActionButton::new(format!("{} · {cost} AP", kind.title()))
                .key(format!("bbk-action-{kind:?}").to_lowercase())
                .finish(if selected {
                    MetalFinish::GoldCta
                } else {
                    MetalFinish::Gunmetal
                })
                .disabled(unit.ap < cost || capped)
                .on_press(move |state: &mut State| state.bbk_choose_action(kind))
                .build(kit, preferences, None),
        );
    }
    let capped = unit.kind == UnitKind::Knight && bbk::attacks_left(view, unit) == 0;
    actions
        .children(capped.then(|| {
            quiet(
                fleetworks_contracts::bbk::RejectionCode::AttackLimit.message(),
                kit,
            )
            .key("bbk-attack-limit")
        }))
        .child(
            ActionButton::new("End turn")
                .key("bbk-end-turn")
                .finish(MetalFinish::Fractured)
                .on_press(|state: &mut State| state.bbk_end_turn())
                .build(kit, preferences, None),
        )
}

fn outcome_text(outcome: Outcome) -> String {
    match outcome {
        Outcome::Winner { team } => format!("{} wins", team_name(team)),
        Outcome::Draw => "Draw: the last units fell together".to_owned(),
    }
}

/// One plan step, e.g. `MOVE [6, 7]` or `ATTACK P2-K1`.
fn step_text(command: &Command) -> String {
    match command {
        Command::Move { to } => format!("MOVE {to}"),
        Command::Attack { target } => format!("ATTACK {target}"),
        Command::PlantBomb { cell } => format!("PLANT {cell}"),
        Command::ThrowBomb { cell } => format!("THROW {cell}"),
        Command::FieldOn => "FIELD ON".to_owned(),
        Command::FieldOff => "FIELD OFF".to_owned(),
        Command::EndTurn => "END TURN".to_owned(),
    }
}

/// Where a stage's pick came from: the model, or the fallback and why.
fn stage_source_text(stage: &DecisionStage) -> String {
    let mut text = match (stage.source, stage.reason) {
        (DecisionSource::Autopilot, _) => "model".to_owned(),
        (_, Some(reason)) => format!("fallback ({})", reason.text()),
        _ => "fallback".to_owned(),
    };
    if let Some(ms) = stage.latency_ms {
        text.push_str(&format!(" · {ms} ms"));
    }
    text
}

/// One-line summary for a collapsed Auto pilot row.
pub(crate) fn decision_summary(decision: &AutopilotDecision) -> String {
    if decision.hidden {
        return format!("{} · hidden (opponent's Auto pilot)", decision.unit);
    }
    let source = if decision.source == DecisionSource::Autopilot {
        "model"
    } else {
        "fallback"
    };
    format!(
        "{} · {} · {} · {source}",
        decision.unit,
        decision.posture.map_or("no posture", Posture::label),
        decision.choice.as_deref().unwrap_or("no route"),
    )
}

fn section_title(text: &str, kit: &Kit) -> El {
    rune::text(text.to_owned())
        .font(kit.ty.small_medium)
        .color(kit.c.text_base)
}

/// Milli-units as a short decimal, e.g. `1830` → `1.83`.
fn milli(value: i32) -> String {
    format!("{:.2}", f64::from(value) / 1000.0)
}

fn option_line(option: &StageOption, chosen: bool, kit: &Kit) -> El {
    let mut parts = vec![option.label.clone()];
    if let Some(share) = option.probability_permille {
        parts.push(format!("{:.1}%", f64::from(share) / 10.0));
    }
    if let Some(logit) = option.logit_milli {
        parts.push(format!("logit {}", milli(logit)));
    }
    if let Some(score) = option.planner_score {
        parts.push(format!("planner {score}"));
    }
    if !option.summary.is_empty() {
        parts.push(option.summary.clone());
    }
    let mut text = parts.join(" · ");
    if chosen {
        text.push_str(" (chosen)");
    }
    rune::text(text)
        .font(if chosen {
            kit.ty.small_medium
        } else {
            kit.ty.small
        })
        .color(if chosen {
            StatusTone::Accent.fg()
        } else {
            kit.c.text_muted
        })
        .wrap()
}

/// One model call's Received, Thought and Wrote. `reason` is the turn's written reason,
/// shown under Thought on the last stage.
fn stage_detail(
    stage: &DecisionStage,
    key: &str,
    reason: Option<&AutopilotDecision>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let (name, title) = match stage.stage {
        StageKind::Posture => ("posture", "Stage 1 · Posture"),
        StageKind::Route => ("route", "Stage 2 · Route"),
    };
    let key = format!("{key}-{name}");
    // Received: the prompt exactly as sent.
    let mut received = rune::col()
        .key(format!("{key}-received"))
        .role("group")
        .label(format!("{title}: received"))
        .w_full()
        .gap(4.0)
        .child(section_title("Received", kit));
    match stage.prompt.clone() {
        Some(prompt) => {
            received = received
                .child(
                    rune::text(prompt.clone())
                        .key(format!("{key}-prompt"))
                        .label("Prompt as sent")
                        .font(kit.ty.mono)
                        .color(kit.c.text_muted)
                        .wrap()
                        .selectable(true),
                )
                .child(
                    ActionButton::new("Copy prompt")
                        .key(format!("{key}-copy"))
                        .on_press_tx(move |_state: &mut State, tx| tx.copy(prompt.clone()))
                        .build(kit, preferences, None),
                );
        }
        None => {
            received = received.child(
                quiet(
                    format!(
                        "No prompt sent ({}).",
                        stage
                            .reason
                            .map_or("no model request", |reason| reason.text())
                    ),
                    kit,
                )
                .key(format!("{key}-prompt")),
            );
        }
    }
    // Thought: the reason (last stage), then every option ranked by the model's logit,
    // the planner's score beside it, then tokens and latency.
    let mut thought = rune::col()
        .key(format!("{key}-thought"))
        .role("group")
        .label(format!("{title}: thought"))
        .w_full()
        .gap(4.0)
        .child(section_title("Thought", kit));
    if let Some(decision) = reason {
        let text = match (&decision.reason_text, decision.reason_missing) {
            (Some(text), _) => format!("Reason (model text): {text}"),
            (None, Some(missing)) => format!("No reason: {}", missing.text()),
            (None, None) => "No reason recorded.".to_owned(),
        };
        thought = thought.child(
            rune::text(text)
                .key(format!("{key}-reason"))
                .font(kit.ty.small)
                .color(kit.c.text_base)
                .wrap()
                .selectable(true),
        );
        if decision.reason_text.is_none() {
            thought = thought.child(
                quiet("Scores only (no written reasoning).", kit).key(format!("{key}-scores-only")),
            );
        }
    }
    let mut ranked: Vec<&StageOption> = stage.options.iter().collect();
    ranked.sort_by_key(|option| std::cmp::Reverse(option.logit_milli.unwrap_or(i32::MIN)));
    let mut scores = rune::col()
        .key(format!("{key}-scores"))
        .role("list")
        .label("Options")
        .gap(2.0);
    for option in ranked {
        scores = scores.child(option_line(option, option.label == stage.choice, kit));
    }
    thought = thought.child(scores);
    if let Some(note) = &stage.note {
        thought = thought.child(quiet(format!("Note: {note}."), kit).key(format!("{key}-note")));
    }
    if let (Some(used), Some(limit)) = (stage.prompt_tokens, stage.token_limit) {
        let extra = reason
            .and_then(|decision| decision.reason_max_tokens)
            .map_or_else(String::new, |max| format!(" (+{max} for the reason)"));
        thought = thought.child(
            quiet(format!("Tokens: {used}/{limit}{extra}"), kit).key(format!("{key}-tokens")),
        );
    }
    let mut timing = Vec::new();
    if let Some(ms) = stage.latency_ms {
        timing.push(format!("choice {ms} ms"));
    }
    if let Some(ms) = reason.and_then(|decision| decision.reason_ms) {
        timing.push(format!("reason {ms} ms"));
    }
    if !timing.is_empty() {
        thought = thought.child(
            quiet(format!("Latency: {}", timing.join(" · ")), kit).key(format!("{key}-latency")),
        );
    }
    // Wrote: the raw answer, then the pick and where it came from.
    let raw = match (&stage.raw_label, &stage.wrote) {
        (Some(label), Some(wrote)) => format!("Answer {label} -> {wrote}"),
        (Some(label), None) => format!("Answer {label} (not one of the options)"),
        (None, _) => "No model answer.".to_owned(),
    };
    let wrote = rune::col()
        .key(format!("{key}-wrote"))
        .role("group")
        .label(format!("{title}: wrote"))
        .w_full()
        .gap(4.0)
        .child(section_title("Wrote", kit))
        .child(
            rune::text(raw)
                .key(format!("{key}-raw"))
                .font(kit.ty.mono)
                .color(kit.c.text_base)
                .wrap()
                .selectable(true),
        )
        .child(
            rune::text(format!("{} · {}", stage.choice, stage_source_text(stage)))
                .key(format!("{key}-source"))
                .role("status")
                .font(kit.ty.small_medium)
                .color(kit.c.text_base)
                .wrap(),
        );
    rune::col()
        .key(key)
        .role("group")
        .label(title)
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .child(section_title(title, kit).font(kit.ty.body_medium))
        .child(received)
        .child(thought)
        .child(wrote)
}

/// Both stages of one Auto pilot decision, then the steps that ran. `key` prefixes
/// every element key.
pub(crate) fn autopilot_detail(
    decision: &AutopilotDecision,
    key: &str,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    if decision.hidden {
        return quiet("Hidden (opponent's Auto pilot)", kit).key(format!("{key}-hidden"));
    }
    let mut detail = rune::col()
        .key(format!("{key}-detail"))
        .w_full()
        .min_w(0.0)
        .gap(10.0);
    let last = decision.stages.len().saturating_sub(1);
    for (index, stage) in decision.stages.iter().enumerate() {
        let reason = (index == last).then_some(decision);
        detail = detail.child(stage_detail(stage, key, reason, preferences, kit));
    }
    if decision.stages.is_empty() {
        detail = detail.child(quiet("No stages recorded.", kit));
    }
    let mut steps = rune::col()
        .key(format!("{key}-steps"))
        .role("list")
        .label("Steps that ran")
        .gap(2.0);
    let commands = decision
        .chosen()
        .map_or_else(|| vec![Command::EndTurn], |plan| plan.commands.clone());
    for (index, command) in commands.iter().enumerate() {
        let ran = index < usize::from(decision.ran);
        steps = steps.child(
            rune::text(format!(
                "{}. {} · {}",
                index + 1,
                step_text(command),
                if ran { "ran" } else { "cut short" }
            ))
            .font(kit.ty.small)
            .color(if ran {
                kit.c.text_base
            } else {
                StatusTone::Warn.fg()
            })
            .wrap(),
        );
    }
    detail = detail
        .child(section_title("Steps that ran", kit))
        .child(steps);
    if decision.cut_short {
        detail = detail.child(
            quiet("The route stopped early: an interruption or a replan.", kit)
                .key(format!("{key}-cut")),
        );
    }
    detail
}

/// Expandable row header shared by the side panel card and the timeline log.
pub(crate) fn autopilot_toggle(key: String, summary: String, expanded: bool, kit: &Kit) -> El {
    rune::row()
        .key(key)
        .role("button")
        .label(format!("Auto pilot input and output: {summary}"))
        .expanded(expanded)
        .focusable(true)
        .focus_ring(2.0, 0.0, kit.c.border_focus)
        .radius(6.0)
        .hover(kit.c.layer_02)
        .w_full()
        .min_w(0.0)
        .min_h(28.0)
        .px(6.0)
        .py(3.0)
        .gap(6.0)
        .center_y()
        .child(
            rune::icon(
                if expanded {
                    &icons::CHEVRON_DOWN
                } else {
                    &icons::CHEVRON_RIGHT
                },
                12.0,
            )
            .color(kit.c.text_muted)
            .a11y_hidden(),
        )
        .child(
            rune::text(format!("Auto pilot · {summary}"))
                .font(kit.ty.small_medium)
                .color(StatusTone::Accent.fg())
                .grow(1.0)
                .min_w(0.0)
                .wrap()
                .a11y_hidden(),
        )
}

/// The side panel's Auto pilot card: the viewer's side's newest decision, expandable,
/// plus a hidden line for the other side's.
fn autopilot_card(state: &State, preferences: ViewPreferences, kit: &Kit) -> Option<El> {
    let own = state.bbk.autopilot_card();
    let other = state.bbk.autopilot_opponent();
    if own.is_none() && other.is_none() {
        return None;
    }
    let mut card = rune::col()
        .key("bbk-autopilot-card")
        .role("group")
        .label("Auto pilot")
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .padding(8.0)
        .radius(8.0)
        .fill(kit.c.layer_01);
    if let Some(decision) = own {
        let open = state.bbk.autopilot_open;
        card = card.child(
            autopilot_toggle(
                "bbk-autopilot-toggle".to_owned(),
                format!("turn {} · {}", decision.turn, decision_summary(decision)),
                open,
                kit,
            )
            .on_press(|state: &mut State| state.bbk.autopilot_open = !state.bbk.autopilot_open),
        );
        if open {
            card = card.child(autopilot_detail(
                decision,
                "bbk-autopilot",
                preferences,
                kit,
            ));
        }
    }
    if let Some(decision) = other {
        card = card.child(
            quiet(
                format!(
                    "Turn {} · {}: hidden (opponent's Auto pilot)",
                    decision.turn, decision.unit
                ),
                kit,
            )
            .key("bbk-autopilot-opponent"),
        );
    }
    Some(card)
}

fn side_panel(state: &State, view: &SessionView, preferences: ViewPreferences, kit: &Kit) -> El {
    let mut panel = rune::col().key("bbk-side").w_full().min_w(0.0).gap(8.0);
    if let Some(outcome) = view.outcome {
        panel = panel.child(
            ui_components::status_pill(outcome_text(outcome), None, StatusTone::Ok, kit)
                .key("bbk-outcome"),
        );
    }
    match view.status {
        SessionStatus::Paused => {
            panel =
                panel.child(quiet("Paused. Resume keeps the current AP.", kit).key("bbk-paused"))
        }
        SessionStatus::Finished | SessionStatus::Active => {}
    }
    if let Some(active) = view.active() {
        panel = panel.child(
            rune::text(format!(
                "Turn {} · {} {} · {} AP{}",
                view.turn,
                team_name(active.team),
                active.kind.title(),
                active.ap,
                if active.free_steps > 0 {
                    " + free step"
                } else {
                    ""
                }
            ))
            .key("bbk-active")
            .role("status")
            .font(kit.ty.body_medium)
            .color(team_color(active.team)),
        );
        if view.autopilot_turn() {
            panel = panel.child(ui_components::async_status_strip(
                "bbk-deciding",
                "Auto pilot is deciding",
                "This unit plays from its own view of the board.",
                true,
                StatusTone::Accent,
                preferences,
                kit,
            ));
        } else if let Some(unit) = state.bbk.manual_unit() {
            panel = panel.child(action_buttons(state, view, unit, preferences, kit));
            if let Some(trace) = state.bbk.trace.as_ref() {
                panel = panel.child(
                    rune::text(bbk::trace_label(trace, state.bbk.trace_stop))
                        .key("bbk-trace-label")
                        .role("status")
                        .font(kit.ty.small_medium)
                        .color(theme::hex(theme::ACCENT)),
                );
            } else if let BoardMode::Target(kind) = state.bbk.mode {
                panel = panel.child(quiet(
                    format!(
                        "Choose a highlighted cell to {}.",
                        kind.title().to_lowercase()
                    ),
                    kit,
                ));
            } else {
                panel = panel.child(quiet(
                    "Drag from the unit to trace a path, or click a cell. Arrow keys trace too.",
                    kit,
                ));
            }
        } else if state.bbk.busy {
            panel = panel.child(quiet("Resolving…", kit).key("bbk-resolving"));
        }
    }
    if let Some(notice) = &state.bbk.notice {
        panel = panel.child(line(notice.clone(), kit).key("bbk-notice").role("status"));
    }
    if let Some(error) = &state.bbk.error {
        panel = panel.child(line(error.clone(), kit).key("bbk-error").role("alert"));
    }
    if !view.upcoming.is_empty() {
        panel =
            panel.child(quiet(format!("Next: {}", view.upcoming.join(", ")), kit).key("bbk-next"));
    }
    if let Some(card) = autopilot_card(state, preferences, kit) {
        panel = panel.child(card);
    }
    let mut units = rune::col().role("list").label("Units").gap(4.0);
    for unit in &view.units {
        units = units.child(unit_line(view, unit, kit));
    }
    panel = panel.child(units);
    if !state.bbk.recent.is_empty() {
        let mut log = rune::col()
            .key("bbk-recent")
            .role("log")
            .label("Recent events")
            .gap(2.0);
        for event in state.bbk.recent.iter().rev().take(8) {
            log = log.child(quiet(crate::bbk_timeline::event_text(&event.kind), kit));
        }
        panel = panel.child(log);
    }
    panel
}

fn game(
    state: &State,
    cx: &Cx<State>,
    preferences: ViewPreferences,
    kit: &Kit,
    layers: &mut Vec<El>,
) -> El {
    let Some(view) = state.bbk.view.as_ref() else {
        let mut body = rune::col()
            .key("bbk-game")
            .gap(12.0)
            .child(back_button(kit, preferences));
        body = body.child(if let Some(error) = &state.bbk.error {
            line(error.clone(), kit).role("alert")
        } else {
            quiet("Loading game…", kit)
        });
        return body;
    };
    let [width, height] = cx.layout_size("page-content").unwrap_or([1000.0, 700.0]);
    let wide = width >= 860.0;
    let board_room = if wide { width - 360.0 } else { width - 40.0 };
    let size = cell_size(board_room, height - 160.0);
    let perspective_index = match state.bbk.perspective() {
        Team::P1 => 0,
        Team::P2 => 1,
    };
    let header = rune::row()
        .w_full()
        .gap(12.0)
        .center_y()
        .flex_wrap()
        .child(back_button(kit, preferences))
        .child(heading(view.name.clone(), kit).role("heading"))
        .child(rune::spacer())
        .child(
            SegmentedControl::new(&["P1 view", "P2 view"], Some(perspective_index))
                .label("Viewing perspective")
                .fit()
                .on_pick(|state: &mut State, index, _| {
                    state.bbk_set_perspective(if index == 1 { Team::P2 } else { Team::P1 })
                })
                .build(kit),
        )
        .children((view.status != SessionStatus::Finished).then(|| {
            let paused = view.status == SessionStatus::Paused;
            ActionButton::new(if paused { "Resume" } else { "Pause" })
                .key("bbk-pause")
                .disabled(state.bbk.busy)
                .on_press(move |state: &mut State| state.bbk_pause(!paused))
                .build(kit, preferences, None)
        }));
    let board_el = board(
        BOARD,
        view,
        Overlay {
            trace: state.bbk.trace.as_ref(),
            cursor: state.bbk.cursor,
            mode: Some(state.bbk.mode),
            interactive: state.bbk.manual_unit().is_some(),
            recent: &state.bbk.recent,
        },
        size,
        kit,
    );
    let side = side_panel(state, view, preferences, kit);
    let main = if wide {
        rune::row()
            .w_full()
            .gap(16.0)
            .items_start()
            .child(board_el)
            .child(side.w(320.0))
    } else {
        rune::col().w_full().gap(12.0).child(board_el).child(side)
    };
    if let Some(pending) = state.bbk.pending.as_ref() {
        let body = rune::col()
            .key("bbk-confirm-body")
            .w_full()
            .padding(16.0)
            .gap(10.0)
            .child(line(pending.summary.clone(), kit))
            .child(
                rune::text(format!(
                    "Costs {} AP · {} AP left",
                    pending.ap_cost, pending.ap_left
                ))
                .key("bbk-confirm-cost")
                .role("status")
                .font(kit.ty.body_medium)
                .color(theme::hex(theme::MOLTEN_ACCENT)),
            )
            .child(
                rune::row()
                    .gap(8.0)
                    .child(rune::spacer())
                    .child(
                        ActionButton::new("Cancel")
                            .key("bbk-cancel")
                            .on_press_tx(|state: &mut State, tx| {
                                state.bbk_cancel_spend();
                                tx.focus(BOARD, tx.focus_visible());
                            })
                            .build(kit, preferences, None),
                    )
                    .child(
                        ActionButton::new("Confirm")
                            .key("bbk-confirm")
                            .finish(MetalFinish::FracturedConfirm)
                            .on_press_tx(|state: &mut State, tx| {
                                state.bbk_confirm_spend();
                                tx.focus(BOARD, tx.focus_visible());
                            })
                            .build(kit, preferences, None),
                    ),
            );
        layers.extend(ui_components::glass_dialog(
            "bbk-spend",
            &format!("Confirm {}", pending.kind.title().to_lowercase()),
            380.0,
            body,
            true,
            |state: &mut State, tx: &mut rune::Tx| {
                state.bbk_cancel_spend();
                tx.focus(BOARD, tx.focus_visible());
            },
            preferences,
            kit,
        ));
    }
    rune::col()
        .key("bbk-game")
        .w_full()
        .gap(12.0)
        .child(header)
        .child(main)
}
