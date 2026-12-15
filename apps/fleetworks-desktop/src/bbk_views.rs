//! Workstation Status Apps row, BBK setup and the live board.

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
use fleetworks_contracts::bbk::GameMode;
use fleetworks_contracts::bbk::Outcome;
use fleetworks_contracts::bbk::Posture;
use fleetworks_contracts::bbk::RememberedContact;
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
use rune_kit::Switch;

use crate::accessibility::ViewPreferences;
use crate::app::Load;
use crate::app::State;
use crate::bbk;
use crate::bbk::BoardMode;
use crate::bbk::PendingSpend;
use crate::bbk::Screen;
use crate::bbk::Viewer;
use crate::bbk_narration;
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
const MIN_CELL: f32 = 15.0;
const MAX_CELL: f32 = 40.0;

pub(crate) fn team_color(team: Team) -> rune::Color {
    match team {
        Team::P1 => theme::hex(theme::ACCENT),
        Team::P2 => theme::hex(theme::MOLTEN_ACCENT),
    }
}

pub(crate) fn team_name(team: Team) -> &'static str {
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
    /// A visible route preview chosen from this player's perspective.
    pub(crate) plan: Option<&'a [Command]>,
    pub(crate) alternative: bool,
    pub(crate) reduced_motion: bool,
    /// Recent archived positions of the replay's selected unit.
    pub(crate) previous_positions: &'a [Cell],
    pub(crate) selected_position: Option<Cell>,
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

fn fields_at(view: &SessionView, cell: Cell) -> [u8; 2] {
    let mut count = [0; 2];
    for unit in &view.units {
        if unit.alive
            && view.environment.as_ref().is_none_or(|environment| {
                (view.public_view || environment.visible_cells.contains(&cell))
                    && !environment.is_structure(cell)
                    && environment.clear_line(unit.cell, cell)
            })
            && unit
                .field
                .as_ref()
                .is_some_and(|field| field.active && unit.cell.distance(cell) <= field.radius)
        {
            count[unit.team.index()] += 1;
        }
    }
    count
}

fn target_ok(view: &SessionView, mode: Option<BoardMode>, cell: Cell) -> bool {
    let (Some(BoardMode::Target(kind)), Some(unit)) = (mode, view.active()) else {
        return false;
    };
    bbk::spend_for(view, unit, kind, Some(cell), bbk::rules_of(view)).is_some()
}

fn cell_size(width: f32, height: f32, board_size: u8) -> f32 {
    let board = f32::from(board_size);
    (width.min(height.max(MIN_CELL * board)) / board)
        .clamp(MIN_CELL, MAX_CELL)
        .floor()
}

fn cell_at(x: f32, y: f32, size: f32, board_size: u8) -> Option<Cell> {
    let extent = size * f32::from(board_size);
    if !(0.0..extent).contains(&x) || !(0.0..extent).contains(&y) {
        return None;
    }
    Some(Cell::new((x / size) as u8, (y / size) as u8))
}

fn team_radius(team: Team, size: f32) -> f32 {
    match team {
        Team::P1 => size * 0.5,
        Team::P2 => size * 0.18,
    }
}

pub(crate) fn class_icon(kind: UnitKind) -> &'static rune::Icon {
    match kind {
        UnitKind::Knight => &icons::KNIGHT_AVATAR,
        UnitKind::Bomber => &icons::BOMBER_AVATAR,
        UnitKind::Banner => &icons::BANNER_AVATAR,
    }
}

pub(crate) fn class_avatar(kind: UnitKind, team: Team, size: f32, emphasized: bool) -> El {
    let color = team_color(team);
    rune::row()
        .size(size, size)
        .radius(team_radius(team, size))
        .center()
        .fill(color.alpha(if emphasized { 0.2 } else { 0.08 }))
        .border(if emphasized { 1.8 } else { 1.0 }, color)
        .child(rune::icon(class_icon(kind), size * 0.63).color(color))
        .a11y_hidden()
}

fn unit_token(unit: &UnitView, view: &SessionView, size: f32, kit: &Kit) -> El {
    let active = view.active_unit.as_deref() == Some(unit.id.as_str());
    let status = if !unit.alive {
        Some((&icons::SKULL, kit.c.text_muted))
    } else if unit.fright != Fright::None {
        Some((&icons::ALERT, StatusTone::Warn.fg()))
    } else if unit.shield != 0 {
        Some((&icons::SHIELD_CHECK, StatusTone::Info.fg()))
    } else if unit.health < bbk::rules_of(view).start_health {
        Some((&icons::HEART, StatusTone::Err.fg()))
    } else {
        None
    };
    let avatar = size - if size >= 24.0 { 6.0 } else { 2.0 };
    let mut token = rune::row()
        .key(format!("{}-avatar", unit.id))
        .size(size, size)
        .center()
        .child(
            class_avatar(unit.kind, unit.team, avatar, active).opacity(if unit.alive {
                1.0
            } else {
                0.42
            }),
        );
    if active && unit.alive {
        token = token
            .radius(team_radius(unit.team, size))
            .border(1.5, kit.c.text_base);
    }
    if let Some(field) = unit.field.as_ref().filter(|_| unit.alive) {
        let badge = rune::row()
            .absolute(size - 12.0, size - 13.0)
            .min_w(12.0)
            .h(13.0)
            .center()
            .radius(6.0)
            .fill(kit.c.surface_base)
            .child(
                rune::text(field.ghosts.len().to_string())
                    .font(kit.ty.small_medium)
                    .color(team_color(unit.team)),
            );
        token = token.child(badge);
    }
    if let Some((icon, color)) = status {
        token = token.child(
            rune::row()
                .absolute(size - 10.0, 0.0)
                .size(10.0, 10.0)
                .radius(5.0)
                .center()
                .fill(kit.c.surface_base)
                .child(rune::icon(icon, 8.0).color(color)),
        );
    }
    token.a11y_hidden()
}

fn cell_label(view: &SessionView, cell: Cell) -> String {
    let mut parts = vec![format!("Cell {}, {}", cell.x, cell.y)];
    if let Some(environment) = &view.environment {
        if environment.is_structure(cell) {
            parts.push("Structure".into());
        }
        if environment.control_zone.contains(&cell) {
            parts.push("Control zone".into());
        }
        if !view.public_view {
            parts.push(
                if environment.visible_cells.contains(&cell) {
                    "In sight"
                } else if environment.known_cells.contains(&cell) {
                    "Previously observed"
                } else {
                    "Unobserved"
                }
                .to_owned(),
            );
            if let Some(contact) = remembered_at(view, cell) {
                parts.push(format!(
                    "{} {} {} last seen on turn {}",
                    team_name(contact.team),
                    contact.kind.title(),
                    contact.unit,
                    contact.turn
                ));
            }
        }
    }
    if let Some(unit) = view.occupant(cell) {
        parts.push(format!(
            "{} {} {}, {} health, {} shield",
            team_name(unit.team),
            unit.kind.title(),
            unit.id,
            unit.health,
            unit.shield
        ));
        if let Some(field) = &unit.field {
            parts.push(format!("{} ghosts", field.ghosts.len()));
        }
        if let Some(fright) = fright_label(unit.fright) {
            parts.push(fright.to_owned());
        }
    }
    for bomb in view.bombs.iter().filter(|bomb| bomb.cell == cell) {
        parts.push(format!(
            "{} bomb, explodes at end of turn {}",
            team_name(bomb.team),
            bomb.fuse_ends_turn
        ));
    }
    for (team, fields) in [Team::P1, Team::P2].into_iter().zip(fields_at(view, cell)) {
        if fields > 0 {
            parts.push(format!("inside {fields} active {} fields", team_name(team)));
        }
    }
    parts.join(", ")
}

fn remembered_at(view: &SessionView, cell: Cell) -> Option<&RememberedContact> {
    if view.public_view {
        return None;
    }
    let environment = view.environment.as_ref()?;
    if environment.visible_cells.contains(&cell) {
        return None;
    }
    environment
        .last_seen
        .iter()
        .filter(|contact| contact.cell == cell)
        .max_by_key(|contact| contact.turn)
}

/// Shared board renderer for live play and the timeline.
pub(crate) fn board(
    key: &str,
    view: &SessionView,
    overlay: Overlay<'_>,
    size: f32,
    kit: &Kit,
) -> El {
    let rules = bbk::rules_of(view);
    let environment = view.environment.as_ref();
    let splash = rules.bomb_splash_radius.max(rules.throw_splash_radius);
    let (blasts, haunted) = turn_effects(view, overlay.recent);
    let projected_cells: Vec<Cell> = overlay
        .plan
        .into_iter()
        .flatten()
        .filter_map(|command| match command {
            Command::Move { to } => Some(*to),
            Command::PlantBomb { cell } | Command::ThrowBomb { cell } => Some(*cell),
            Command::Attack { target } => view.unit(target).map(|unit| unit.cell),
            _ => None,
        })
        .collect();
    let extent = size * f32::from(rules.board_size);
    let mut grid = rune::col().size(extent, extent).gap(0.0);
    for y in 0..rules.board_size {
        let mut row = rune::row().gap(0.0);
        for x in 0..rules.board_size {
            let cell = Cell::new(x, y);
            let selected_position = overlay.selected_position == Some(cell);
            let previous_position =
                !selected_position && overlay.previous_positions.contains(&cell);
            let traced = overlay
                .trace
                .is_some_and(|trace| trace.cells.contains(&cell));
            let path_end = overlay
                .trace
                .is_some_and(|trace| trace.end() == cell && !trace.cells.is_empty());
            let [p1_fields, p2_fields] = fields_at(view, cell);
            let inside = p1_fields + p2_fields;
            let target = target_ok(view, overlay.mode, cell);
            let blast = blasts
                .iter()
                .filter(|center| {
                    environment.is_none_or(|environment| {
                        environment.visible_cells.contains(&cell)
                            && !environment.is_structure(cell)
                            && environment.clear_line(**center, cell)
                    })
                })
                .map(|center| center.distance(cell))
                .filter(|distance| *distance <= splash)
                .min();
            let ghost_hit = view
                .occupant(cell)
                .is_some_and(|unit| haunted.contains(&unit.id));
            let in_sight = environment.is_some_and(|env| env.visible_cells.contains(&cell));
            let structure = environment.is_some_and(|env| env.is_structure(cell));
            let control = environment.is_some_and(|env| env.control_zone.contains(&cell));
            let variant = (x + y) % 2 == 0;
            let base = if structure {
                theme::hex(theme::BORDER_SUBTLE)
            } else if in_sight {
                StatusTone::Cyan
                    .fg()
                    .alpha(if variant { 0.16 } else { 0.13 })
            } else if !view.public_view
                && environment.is_some_and(|env| !env.known_cells.contains(&cell))
            {
                kit.c.layer_01.alpha(if variant { 0.44 } else { 0.33 })
            } else if variant {
                theme::hex(theme::SURFACE)
            } else {
                theme::hex(theme::SURFACE_RAISED)
            };
            let planned = projected_cells.contains(&cell);
            let fill = if traced {
                theme::hex(theme::ACCENT).alpha(if path_end { 0.42 } else { 0.24 })
            } else if planned && !overlay.alternative {
                StatusTone::Violet.fg().alpha(0.28)
            } else if target {
                theme::hex(theme::STATUS_OK).alpha(0.22)
            } else if let Some(distance) = blast {
                theme::hex(theme::STATUS_WARN).alpha(if distance == 0 { 0.70 } else { 0.42 })
            } else if ghost_hit {
                theme::hex(theme::STATUS_ERR).alpha(0.45)
            } else if inside > 0 {
                let p1 = p1_fields > 0 && (p2_fields == 0 || (x + y) % 2 == 0);
                team_color(if p1 { Team::P1 } else { Team::P2 }).alpha(if inside > 1 {
                    0.23
                } else {
                    0.10
                })
            } else {
                base
            };
            let mut tile = rune::col()
                .key(format!("{key}-cell-{x}-{y}"))
                .size(size, size)
                .center()
                .fill(fill)
                .border(
                    if selected_position || overlay.cursor == Some(cell) {
                        2.0
                    } else if control {
                        1.0
                    } else {
                        0.5
                    },
                    if selected_position {
                        kit.c.border_focus
                    } else if overlay.cursor == Some(cell) {
                        theme::hex(theme::ACCENT_HIGHLIGHT)
                    } else if control {
                        StatusTone::Accent.fg().alpha(0.78)
                    } else {
                        theme::hex(theme::BORDER_SUBTLE).alpha(0.6)
                    },
                )
                .a11y_hidden();
            if previous_position {
                tile = tile.child(
                    rune::row()
                        .key(format!("{key}-position-{x}-{y}"))
                        .size(5.0, 5.0)
                        .radius(2.5)
                        .absolute(2.0, 2.0)
                        .fill(StatusTone::Cyan.fg())
                        .a11y_hidden(),
                );
            }
            if structure {
                tile = tile.child(
                    rune::row()
                        .key(format!("{key}-structure-{x}-{y}"))
                        .size(size * 0.55, size * 0.40)
                        .radius(2.0)
                        .fill(kit.c.surface_base)
                        .border(
                            1.0,
                            kit.c.text_muted.alpha(if in_sight { 0.8 } else { 0.54 }),
                        ),
                );
            }
            if planned && overlay.alternative {
                tile = tile
                    .border(1.4, StatusTone::Violet.fg())
                    .border_dash(3.0, 2.0);
            }
            if projected_cells.last() == Some(&cell) {
                tile = tile.child(
                    rune::icon(&icons::ROUTE, 9.0)
                        .absolute(1.0, 1.0)
                        .color(StatusTone::Violet.fg())
                        .a11y_hidden(),
                );
            }
            if let Some(unit) = view.occupant(cell) {
                let mut avatar = unit_token(unit, view, size, kit);
                if !overlay.reduced_motion {
                    avatar = avatar
                        .matched(format!("{key}-piece-{}", unit.id))
                        .motion(rune::Spring::new(0.15, 0.0));
                }
                tile = tile.child(avatar);
                let acquisition = overlay.recent.iter().rev().find(|event| {
                    event.turn >= view.turn.saturating_sub(1)
                        && matches!(&event.kind, EventKind::GhostAcquired { banner, .. } if banner == &unit.id)
                });
                if let Some(event) = acquisition {
                    tile = tile.child(
                        rune::icon(&icons::GHOST_PLUS, 12.0)
                            .key(format!("{key}-acquisition-{}", event.seq))
                            .absolute(0.0, 0.0)
                            .color(StatusTone::Ok.fg())
                            .transition(if overlay.reduced_motion {
                                rune::Transition::none()
                            } else {
                                rune::Transition::scale(0.9)
                            }),
                    );
                }
            } else if let Some(bomb) = view.bombs.iter().find(|bomb| bomb.cell == cell) {
                tile = tile.child(
                    rune::icon(&icons::BOMB, (size * 0.48).max(8.0))
                        .color(team_color(bomb.team).alpha(if bomb.public { 1.0 } else { 0.68 }))
                        .a11y_hidden(),
                );
            } else if let Some(unit) = view
                .units
                .iter()
                .find(|unit| !unit.alive && unit.cell == cell)
            {
                tile = tile.child(unit_token(unit, view, size, kit));
            } else if let Some(contact) = remembered_at(view, cell) {
                let diameter = (size - 6.0).max(12.0);
                let color = team_color(contact.team).alpha(0.68);
                tile = tile.child(
                    rune::row()
                        .key(format!("{key}-remembered-{x}-{y}"))
                        .size(diameter, diameter)
                        .radius(team_radius(contact.team, diameter))
                        .center()
                        .border(1.0, color)
                        .border_dash(2.0, 2.0)
                        .child(rune::icon(class_icon(contact.kind), diameter * 0.57).color(color))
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
        .map(|unit| cell_label(view, unit.cell))
        .collect::<Vec<_>>()
        .join("; ");
    let mut el = rune::col()
        .key(key.to_owned())
        .role("group")
        .label("BBK board")
        .description(format!(
            "{} by {} field. {summary}. {}",
            rules.board_size,
            rules.board_size,
            overlay
                .cursor
                .map(|cell| cell_label(view, cell))
                .unwrap_or_default()
        ))
        .size(extent, extent)
        .child(grid);
    if overlay.interactive {
        el = el
            .focusable(true)
            .focus_ring(2.0, 2.0, kit.c.border_focus)
            .on_drag(move |state: &mut State, drag: &mut Drag, tx| {
                if state.bbk.pending.is_some() {
                    return;
                }
                let Some(cell) = cell_at(drag.x, drag.y, size, rules.board_size) else {
                    if matches!(drag.phase, Phase::Up) {
                        state.bbk_board_escape();
                    }
                    return;
                };
                match drag.phase {
                    Phase::Down => state.bbk_board_down(cell),
                    Phase::Move => state.bbk_board_drag(cell),
                    Phase::Up if drag.cancelled() => {
                        state.bbk_board_escape();
                    }
                    Phase::Up => {
                        let dragged = drag.dx.abs() + drag.dy.abs() > 4.0;
                        state.bbk_board_up(cell, dragged);
                        reveal_confirmation(state, tx);
                    }
                }
            })
            .on_key(|state: &mut State, event, tx| {
                if state.bbk.pending.is_some() || event.mods != rune::Mods::default() {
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
                reveal_confirmation(state, tx);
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
        .fill(kit.c.surface_base)
        .border(1.0, StatusTone::Accent.border())
        .child(
            rune::icon(&icons::BBK, 20.0)
                .color(theme::hex(theme::MOLTEN_ACCENT))
                .a11y_hidden(),
        )
}

fn launch_button(
    button: ActionButton,
    preferences: ViewPreferences,
    kit: &Kit,
    activate: impl Fn(&mut State, &mut rune::Tx) + Clone + 'static,
) -> El {
    button
        .on_press_tx(activate.clone())
        .build(kit, preferences, None)
        .on_key(move |state: &mut State, event, tx| {
            if event.mods != rune::Mods::default()
                || !(event.key == Key::Enter
                    || matches!(&event.key, Key::Text(text) if text == " "))
            {
                return false;
            }
            if !tx.key_repeat() {
                activate(state, tx);
            }
            true
        })
}

fn app_tile(app: &AppEntry, preferences: ViewPreferences, kit: &Kit) -> El {
    let mut actions = rune::row().gap(8.0).center_y().child(launch_button(
        ActionButton::new("New game")
            .key("workstation-app-open")
            .icon(&icons::PLUS)
            .finish(MetalFinish::Fractured),
        preferences,
        kit,
        |state, tx| state.open_bbk(None, tx),
    ));
    if let Some(session) = app.resume_session.clone() {
        actions = actions.child(launch_button(
            ActionButton::new("Resume game")
                .key("workstation-app-resume")
                .icon(&icons::CHEVRON_RIGHT)
                .finish(MetalFinish::Gunmetal),
            preferences,
            kit,
            move |state, tx| state.open_bbk(Some(session.clone()), tx),
        ));
    }
    material::glass_panel(
        rune::row()
            .key(format!("workstation-app-{}", app.id))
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

pub(crate) fn bbk_page(state: &State, cx: &mut Cx<State>, kit: &Kit) -> El {
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    let body = match state.bbk.screen {
        Screen::Catalog => return crate::bbk_timeline::view(state, cx, kit),
        Screen::Setup => setup(state, cx, preferences, kit),
        Screen::Game => game(state, cx, preferences, kit),
    };
    crate::views::scroll(body, "bbk-scroll")
}

fn back_button(kit: &Kit, preferences: ViewPreferences) -> El {
    let button = ActionButton::new("Back to BBK").icon(&icons::CHEVRON_LEFT);
    launch_button(
        button.key("bbk-back"),
        preferences,
        kit,
        State::bbk_back_to_apps,
    )
}

pub(crate) fn classic_actions(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let apps = bbk::listed_apps(&state.bbk.apps);
    if let Some(app) = apps
        .iter()
        .find(|app| app.id == fleetworks_contracts::bbk::BBK_APP_ID)
    {
        return app_tile(app, preferences, kit);
    }
    rune::col()
        .gap(8.0)
        .child(quiet(not_ready_text(state), kit).key("workstation-apps-empty"))
        .children(matches!(state.bbk.apps, Load::Failed(_)).then(|| {
            launch_button(
                ActionButton::new("Retry")
                    .key("apps-retry")
                    .icon(&icons::REFRESH),
                preferences,
                kit,
                |state, _| state.refresh_apps(),
            )
        }))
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
    let busy = state.bbk.busy;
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
                    .disabled(busy || index == 0)
                    .on_press(move |state: &mut State| state.bbk_move_unit(team, index, true))
                    .build(kit, preferences, None),
            )
            .child(
                ActionButton::icon_only("Move down", &icons::CHEVRON_RIGHT)
                    .key(format!("{key}-down"))
                    .disabled(busy || index + 1 >= len)
                    .on_press(move |state: &mut State| state.bbk_move_unit(team, index, false))
                    .build(kit, preferences, None),
            )
            .child(
                ActionButton::icon_only("Remove", &icons::TRASH)
                    .key(format!("{key}-remove"))
                    .disabled(busy || len <= 1)
                    .on_press(move |state: &mut State| state.bbk_remove_unit(team, index))
                    .build(kit, preferences, None),
            );
        let autopilot = autopilot_available && entry.autopilot;
        let identity = rune::row()
            .grow(1.0)
            .min_w(146.0)
            .gap(8.0)
            .center_y()
            .child(
                rune::text(format!("{}.", index + 1))
                    .font(kit.ty.small_medium)
                    .color(kit.c.text_muted),
            )
            .child(class_avatar(entry.kind, team, 28.0, false).key(format!("{key}-avatar")))
            .child(
                rune::text(entry.kind.title())
                    .font(kit.ty.body_medium)
                    .color(kit.c.text_base),
            )
            .child(match entry.kind {
                UnitKind::Knight => bbk_narration::metric(
                    &icons::SHIELD_CHECK,
                    Ruleset::current().knight_start_shield,
                    "Starting shield",
                    StatusTone::Info,
                    kit,
                ),
                UnitKind::Bomber => bbk_narration::metric(
                    &icons::BOMB,
                    Ruleset::current().bomber_throw_range,
                    "Bomb throw range",
                    StatusTone::Warn,
                    kit,
                ),
                UnitKind::Banner => bbk_narration::metric(
                    &icons::GHOST,
                    Ruleset::current().ghosts_per_banner,
                    "Starting ghosts",
                    StatusTone::Violet,
                    kit,
                ),
            });
        let controller = rune::row()
            .gap(6.0)
            .center_y()
            .child(
                quiet(if autopilot { "Auto pilot" } else { "Manual" }, kit)
                    .w(58.0)
                    .a11y_hidden(),
            )
            .child(
                Switch::new(autopilot)
                    .label(format!(
                        "Auto pilot for {} unit {} ({})",
                        team_name(team),
                        index + 1,
                        entry.kind.title()
                    ))
                    .hide_label()
                    .standard()
                    .disabled(busy || !autopilot_available)
                    .on_toggle(move |state: &mut State| state.bbk_toggle_autopilot(team, index))
                    .build(kit)
                    .key(format!("{key}-autopilot"))
                    .min_w(44.0)
                    .min_h(32.0)
                    .center(),
            );
        rows = rows.child(
            rune::row()
                .key(key.clone())
                .role("listitem")
                .w_full()
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(identity)
                .child(controller)
                .child(controls),
        );
    }
    let mut add = rune::row().gap(6.0).flex_wrap();
    for kind in UnitKind::ALL {
        add = add.child(
            ActionButton::new(format!("Add {}", kind.title()))
                .key(format!("bbk-{}-add-{}", team.label(), kind.letter()))
                .icon(class_icon(kind))
                .finish(MetalFinish::ObsidianPill)
                .disabled(busy || roster.len() >= max)
                .on_press(move |state: &mut State| state.bbk_add_unit(team, kind))
                .build(kit, preferences, None),
        );
    }
    material::glass_panel(
        rune::col()
            .key(format!("bbk-roster-{}", team.label()))
            .w_full()
            .min_w(0.0)
            .gap(10.0)
            .padding(12.0)
            .radius(12.0)
            .child(
                rune::row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        rune::text(team_name(team))
                            .role("heading")
                            .font(kit.ty.body_medium)
                            .color(team_color(team)),
                    )
                    .child(rune::spacer())
                    .child(quiet(format!("{} of {max} units", roster.len()), kit)),
            )
            .child(rows)
            .child(add),
        preferences,
    )
}

fn setup(state: &State, cx: &Cx<State>, preferences: ViewPreferences, kit: &Kit) -> El {
    let autopilot = state.bbk_setup_autopilot();
    let config = state.bbk_classic_config();
    let match_settings = config.map(|config| {
        let units = state.bbk.setup.rosters.iter().flatten();
        let total = units.clone().count();
        let automated = units
            .filter(|entry| entry.autopilot && autopilot.available)
            .count();
        let automated_label = format!("{automated} of {total} units");
        material::glass_panel(
            rune::row()
                .w_full()
                .min_w(0.0)
                .padding(12.0)
                .radius(12.0)
                .gap(12.0)
                .center_y()
                .flex_wrap()
                .child(
                    rune::row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            rune::icon(&icons::STOPWATCH, 19.0)
                                .color(kit.c.text_muted)
                                .a11y_hidden(),
                        )
                        .child(
                            rune::col()
                                .gap(2.0)
                                .child(quiet("Opening time", kit))
                                .child(
                                    line(clock_label(config.initial_hour), kit)
                                        .key("bbk-opening-hour"),
                                ),
                        ),
                )
                .child(rune::col().grow(1.0).min_w(210.0).max_w(320.0).child(
                    ui_components::inline_toggle_row(
                        "bbk-all-autopilot",
                        state.bbk.setup.all_autopilot() && autopilot.available,
                        "Auto pilot for all units",
                        Some(&automated_label),
                        state.bbk.busy || !autopilot.available,
                        kit,
                        State::bbk_toggle_all_autopilot,
                    ),
                )),
            preferences,
        )
    });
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
                .flex_wrap()
                .child(back_button(kit, preferences))
                .child(heading("New Classic BBK game", kit).role("heading"))
                .child(launch_button(
                    ActionButton::new("Start game")
                        .key("bbk-start")
                        .icon(&icons::CHEVRON_RIGHT)
                        .finish(MetalFinish::FracturedConfirm)
                        .busy(state.bbk.busy)
                        .disabled(!autopilot.available),
                    preferences,
                    kit,
                    |state, _| state.bbk_start(),
                )),
        )
        .child(quiet("Choose 1 to 3 units per player and set their turn order. The starting player is drawn at random.", kit))
        .children(autopilot.available.then(|| {
            quiet(state.bbk_setup_policy(), kit)
                .key("bbk-setup-policy")
                .role("status")
        }))
        .children((autopilot.available && config.is_none()).then(|| {
            quiet("Update the Embedded companion for terrain and unit sight.", kit)
                .key("bbk-v4-unavailable")
                .role("status")
        }));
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
                .child(quiet(reason, kit).grow(1.0).min_w(0.0)),
        );
    }
    body = body.children(match_settings).child(rosters);
    if let Some(error) = &state.bbk.error {
        body = body.child(line(error.clone(), kit).key("bbk-error").role("alert"));
    }
    body
}

pub(crate) fn clock_label(hour: u8) -> String {
    let phase = match hour {
        0 => " · Midnight",
        12 => " · Noon",
        _ => "",
    };
    format!("{hour:02}:00{phase}")
}

pub(crate) fn environment_bar(view: &SessionView, kit: &Kit) -> Option<El> {
    let public_board = || {
        ui_components::status_pill(
            "Public board",
            Some(&icons::OBSERVE),
            StatusTone::Neutral,
            kit,
        )
        .key("bbk-public-board")
    };
    if view.public_view && view.environment.is_none() {
        return Some(public_board());
    }
    let environment = view.environment.as_ref()?;
    let mut row = rune::row()
        .key("bbk-environment")
        .role("group")
        .label("Board conditions")
        .center_y()
        .flex_wrap()
        .gap(5.0)
        .child(ui_components::status_pill(
            environment.mode.label(),
            Some(&icons::BBK),
            StatusTone::Accent,
            kit,
        ))
        .child(
            ui_components::status_pill(
                clock_label(environment.hour),
                Some(&icons::STOPWATCH),
                StatusTone::Neutral,
                kit,
            )
            .key("bbk-clock"),
        );
    if view.public_view {
        row = row.child(public_board());
    } else if let Some(observer) = &environment.observer {
        row = row.child(
            ui_components::status_pill(
                format!("{observer} · {}-cell sight", environment.sight_radius),
                Some(&icons::OBSERVE),
                StatusTone::Cyan,
                kit,
            )
            .key("bbk-observer"),
        );
    } else {
        row = row.child(ui_components::status_pill(
            "No current observation",
            Some(&icons::OBSERVE),
            StatusTone::Neutral,
            kit,
        ));
    }
    if environment.mode == GameMode::Control {
        for (team, tone) in [(Team::P1, StatusTone::Cyan), (Team::P2, StatusTone::Accent)] {
            let score = environment.scores[team.index()];
            let label = format!("{} · {score} points", team.label());
            row = row.child(
                ui_components::status_pill(label, None, tone, kit)
                    .key(format!("bbk-score-{}", team.label())),
            );
        }
    }
    Some(row)
}

pub(crate) fn environment_legend(view: &SessionView, kit: &Kit) -> Option<El> {
    view.environment.as_ref()?;
    let mut legend = rune::row().key("bbk-board-legend").gap(10.0).flex_wrap();
    let states = [
        ("In sight", StatusTone::Cyan.fg().alpha(0.35)),
        ("Seen earlier", theme::hex(theme::SURFACE_RAISED)),
        ("Unobserved", kit.c.layer_01.alpha(0.44)),
        ("Structure", theme::hex(theme::BORDER_SUBTLE)),
    ];
    for (label, color) in states
        .into_iter()
        .filter(|(label, _)| !view.public_view || *label == "Structure")
    {
        legend = legend.child(
            rune::row()
                .center_y()
                .gap(4.0)
                .child(
                    rune::row()
                        .size(9.0, 9.0)
                        .radius(2.0)
                        .fill(color)
                        .border(0.7, kit.c.text_muted.alpha(0.50))
                        .a11y_hidden(),
                )
                .child(quiet(label, kit)),
        );
    }
    Some(legend)
}

pub(crate) fn fright_label(fright: Fright) -> Option<&'static str> {
    match fright {
        Fright::None => None,
        Fright::Pending => Some("Frightened next turn"),
        Fright::Active => Some("Frightened: 1 AP lost"),
        Fright::ActiveAndPending => Some("Frightened now and next turn"),
    }
}

fn action_buttons(
    state: &State,
    view: &SessionView,
    unit: &UnitView,
    compact: bool,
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
    let button = |label: &str, glyph: &'static rune::Icon| {
        if compact {
            ActionButton::icon_only(label, glyph)
        } else {
            ActionButton::new(label).icon(glyph)
        }
    };
    let is_targeting = matches!(state.bbk.mode, BoardMode::Target(_));
    let can_cancel = is_targeting || state.bbk.trace.is_some();
    let mut actions = rune::row()
        .key("bbk-actions")
        .gap(6.0)
        .flex_wrap()
        .center_y()
        .child(
            button("Move", &icons::ROUTE)
                .key("bbk-manual-move")
                .finish(if is_targeting {
                    MetalFinish::Gunmetal
                } else {
                    MetalFinish::GoldCta
                })
                .on_press_tx(|state: &mut State, tx| {
                    state.bbk_board_escape();
                    tx.focus(BOARD, tx.focus_visible());
                })
                .build(kit, preferences, None)
                .help("Move · click or drag the board, or use arrow keys and Enter"),
        );
    for kind in kinds {
        let cost = rules.action_cost(kind).unwrap_or(0);
        let label = format!("{} · {cost} AP", kind.title());
        let selected = state.bbk.mode == BoardMode::Target(kind);
        let capped = kind == ActionKind::Attack && bbk::attacks_left(view, unit) == 0;
        let glyph = match kind {
            ActionKind::Attack => &icons::SWORD,
            ActionKind::PlantBomb | ActionKind::ThrowBomb => &icons::BOMB,
            ActionKind::FieldOn => &icons::FIELD_ACTIVE,
            ActionKind::FieldOff => &icons::FIELD,
            _ => &icons::ROUTE,
        };
        actions = actions.child(
            button(&label, glyph)
                .key(format!("bbk-action-{kind:?}").to_lowercase())
                .finish(if selected {
                    MetalFinish::GoldCta
                } else {
                    MetalFinish::Gunmetal
                })
                .disabled(unit.ap < cost || capped)
                .on_press_tx(move |state: &mut State, tx| {
                    state.bbk_choose_action(kind);
                    reveal_confirmation(state, tx);
                })
                .build(kit, preferences, None)
                .help(label),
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
            .wrap()
        }))
        .children(can_cancel.then(|| {
            button("Cancel", &icons::CHEVRON_LEFT)
                .key("bbk-cancel-input")
                .on_press_tx(|state: &mut State, tx| {
                    state.bbk_board_escape();
                    tx.focus(BOARD, tx.focus_visible());
                })
                .build(kit, preferences, None)
                .help("Cancel current input")
        }))
        .child(
            button("End turn", &icons::CHECK)
                .key("bbk-end-turn")
                .finish(if compact {
                    MetalFinish::GoldCta
                } else {
                    MetalFinish::Fractured
                })
                .on_press(|state: &mut State| state.bbk_end_turn())
                .build(kit, preferences, None)
                .help("End turn"),
        )
}

pub(crate) fn outcome_text(outcome: Outcome) -> String {
    match outcome {
        Outcome::Winner { team } => format!("{} wins", team_name(team)),
        Outcome::Draw => "Draw: the last units fell together".to_owned(),
    }
}

/// One plan step, e.g. `MOVE [6, 7]` or `ATTACK P2-K1`.
pub(crate) fn step_text(command: &Command) -> String {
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

fn turn_order(view: &SessionView, kit: &Kit) -> El {
    let mut strip = rune::row()
        .key("bbk-next")
        .role("group")
        .label("Turn order")
        .gap(4.0)
        .center_y();
    for (index, id) in view
        .active_unit
        .iter()
        .chain(&view.upcoming)
        .take(6)
        .enumerate()
    {
        if let Some(unit) = view.unit(id) {
            let label = format!(
                "{} {} · {}",
                team_name(unit.team),
                unit.kind.title(),
                unit.id
            );
            strip = strip.child(
                rune::row()
                    .role("group")
                    .label(label.clone())
                    .help(if index == 0 {
                        format!("Active · {label}")
                    } else {
                        label
                    })
                    .child(class_avatar(unit.kind, unit.team, 23.0, index == 0)),
            );
        }
    }
    if view.active().is_some() {
        strip = strip.child(quiet(format!("Turn {}", view.turn), kit).pl(3.0));
    }
    strip
}

fn reveal_confirmation(state: &State, tx: &mut rune::Tx) {
    if state.bbk.pending.is_some() {
        tx.scroll_into_view("bbk-confirm");
        tx.focus("bbk-cancel", tx.focus_visible());
    }
}

fn confirm_controls(
    pending: &PendingSpend,
    compact: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let summary = if compact {
        pending.kind.title().to_owned()
    } else {
        pending.summary.clone()
    };
    let ap = if compact {
        format!("{} AP · {} left", pending.ap_cost, pending.ap_left)
    } else {
        format!("Costs {} AP · {} AP left", pending.ap_cost, pending.ap_left)
    };
    rune::col()
        .key("bbk-confirm-body")
        .role("group")
        .label(format!("Confirm {}", pending.kind.title().to_lowercase()))
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .child(
            rune::row()
                .w_full()
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(
                    rune::text(summary)
                        .font(kit.ty.body_medium)
                        .color(kit.c.text_base)
                        .min_w(0.0)
                        .wrap()
                        .help(pending.summary.clone()),
                )
                .child(
                    rune::text(ap)
                        .key("bbk-confirm-cost")
                        .role("status")
                        .label(format!(
                            "Costs {} action points, {} action points left",
                            pending.ap_cost, pending.ap_left
                        ))
                        .font(kit.ty.small_medium)
                        .color(theme::hex(theme::MOLTEN_ACCENT))
                        .wrap(),
                ),
        )
        .child(
            rune::row()
                .gap(6.0)
                .center_y()
                .flex_wrap()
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
                        .icon(&icons::CHECK)
                        .finish(if compact {
                            MetalFinish::GoldCta
                        } else {
                            MetalFinish::FracturedConfirm
                        })
                        .on_press_tx(|state: &mut State, tx| {
                            state.bbk_confirm_spend();
                            tx.focus(BOARD, tx.focus_visible());
                        })
                        .build(kit, preferences, None),
                ),
        )
}

fn manual_controls(
    state: &State,
    view: &SessionView,
    compact: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    let unit = state.bbk.manual_unit()?;
    let controls = if let Some(pending) = &state.bbk.pending {
        confirm_controls(pending, compact, preferences, kit)
    } else {
        let mut status = rune::row()
            .gap(5.0)
            .center_y()
            .flex_wrap()
            .child(bbk_narration::metric(
                &icons::BOLT,
                format!("{} AP", unit.ap),
                "Remaining action points",
                StatusTone::Accent,
                kit,
            ));
        if unit.free_steps > 0 {
            status = status.child(bbk_narration::metric(
                &icons::ROUTE,
                unit.free_steps,
                "Free steps",
                StatusTone::Info,
                kit,
            ));
        }
        if let Some(trace) = state.bbk.trace.as_ref() {
            status = status.child(
                rune::text(bbk::trace_label(trace, state.bbk.trace_stop))
                    .key("bbk-trace-label")
                    .role("status")
                    .font(kit.ty.small_medium)
                    .color(StatusTone::Accent.fg())
                    .wrap(),
            );
        } else if let BoardMode::Target(kind) = state.bbk.mode {
            status = status
                .child(quiet(format!("Select a cell · {}", kind.title()), kit).role("status"));
        }
        rune::col()
            .w_full()
            .min_w(0.0)
            .gap(5.0)
            .child(status)
            .child(action_buttons(state, view, unit, compact, preferences, kit))
    };
    let panel = if compact {
        rune::row().center_y()
    } else {
        rune::col()
    };
    Some(material::glass_panel(
        panel
            .key("bbk-manual-controls")
            .role("group")
            .label("Unit Controls")
            .w_full()
            .min_w(0.0)
            .padding(8.0)
            .radius(8.0)
            .gap(6.0)
            .child(
                rune::text("Unit Controls")
                    .key("bbk-unit-controls-title")
                    .role("heading")
                    .font(kit.ty.body_medium)
                    .color(kit.c.text_base),
            )
            .child(if compact {
                controls.grow(1.0).min_w(0.0)
            } else {
                controls
            }),
        preferences,
    ))
}

fn game(state: &State, cx: &Cx<State>, preferences: ViewPreferences, kit: &Kit) -> El {
    let [width, height] = cx.layout_size("page-content").unwrap_or([1000.0, 700.0]);
    let compact = width < 760.0;
    let header = rune::row()
        .key("bbk-game-header")
        .w_full()
        .gap(12.0)
        .center_y()
        .flex_wrap()
        .child(back_button(kit, preferences));
    let Some(view) = state.bbk.view.as_ref() else {
        let mut body = rune::col().key("bbk-game").gap(12.0).child(header);
        body = body.child(if let Some(error) = &state.bbk.error {
            line(error.clone(), kit).role("alert")
        } else {
            quiet("Loading game…", kit)
        });
        return body;
    };
    let classic = bbk::is_classic(view);
    let two_columns = !compact;
    let board_room = width - 40.0 - if two_columns { 304.0 } else { 0.0 };
    let controls = manual_controls(state, view, compact, preferences, kit);
    let board_chrome = if controls.is_some() { 238.0 } else { 128.0 };
    let board_size = bbk::rules_of(view).board_size;
    let size = cell_size(board_room, height - board_chrome, board_size);
    let board_width = size * f32::from(board_size);
    let viewer = state.bbk.viewer();
    let labels = Viewer::labels(view.public_view || state.bbk_public_view_supported());
    let header = header
        .child(heading(view.name.clone(), kit).role("heading"))
        .children((!compact).then(rune::spacer))
        .child(
            SegmentedControl::new(labels, Some(viewer.index()))
                .label("Viewing perspective")
                .fit()
                .on_pick(|state: &mut State, index, _| {
                    state.bbk_set_viewer(Viewer::from_index(index))
                })
                .build(kit),
        )
        .children((!classic).then(|| {
            quiet("Saved simulation · read-only", kit)
                .key("bbk-archived-game")
                .role("status")
        }))
        .children(
            (classic && view.status != SessionStatus::Finished).then(|| {
                let paused = view.status == SessionStatus::Paused;
                ActionButton::new(if paused { "Resume" } else { "Pause" })
                    .key("bbk-pause")
                    .on_press(move |state: &mut State| state.bbk_pause(!paused))
                    .build(kit, preferences, None)
            }),
        );
    let display_view = state.bbk.progress_frame.as_ref().unwrap_or(view);
    let live_narration = state
        .bbk
        .narration
        .current(view.turn)
        .filter(|record| record.turn == view.turn && state.bbk.narration.selected.is_none());
    let mut board_events = state.bbk.recent.clone();
    if let Some(record) = live_narration {
        board_events.extend(record.events.iter().cloned());
    }
    let route = live_narration
        .filter(|record| record.stage == Some(bbk_narration::Stage::Route))
        .and_then(|record| record.decision.as_ref());
    let preview = route.and_then(|decision| {
        state
            .bbk
            .details
            .live_preview(view, decision.revision)
            .or_else(|| {
                let choice = state
                    .bbk
                    .details
                    .focused_route
                    .as_deref()?
                    .strip_prefix("bbk-route-")?;
                let plan = decision.plans.iter().find(|plan| plan.choice == choice)?;
                Some((
                    plan.commands.as_slice(),
                    decision.choice.as_deref() != Some(choice),
                ))
            })
            .or_else(|| {
                decision
                    .chosen()
                    .map(|plan| (plan.commands.as_slice(), false))
            })
    });
    let board_el = board(
        BOARD,
        display_view,
        Overlay {
            trace: state.bbk.trace.as_ref(),
            cursor: state.bbk.cursor.filter(|_| !view.public_view),
            mode: Some(state.bbk.mode),
            interactive: state.bbk.manual_unit().is_some(),
            recent: &board_events,
            plan: preview.map(|(plan, _)| plan),
            alternative: preview.is_some_and(|(_, alternate)| alternate),
            reduced_motion: preferences.reduced_motion,
            ..Overlay::default()
        },
        size,
        kit,
    );
    let column = if compact {
        rune::col().w_full().items_center()
    } else {
        rune::col().w(board_width)
    };
    let mut board_column = column
        .key("bbk-board-column")
        .min_w(0.0)
        .gap(5.0)
        .child(board_el)
        .children(controls)
        .children(environment_legend(display_view, kit));
    if let Some(notice) = &state.bbk.notice {
        board_column =
            board_column.child(quiet(notice.clone(), kit).key("bbk-notice").role("status"));
    }
    if let Some(error) = &state.bbk.error {
        let session = view.session.clone();
        board_column = board_column
            .child(line(error.clone(), kit).key("bbk-error").role("alert"))
            .child(
                ActionButton::new("Reload game")
                    .key("bbk-retry")
                    .icon(&icons::REFRESH)
                    .on_press(move |state: &mut State| state.bbk_load_session(session.clone()))
                    .build(kit, preferences, None),
            );
    }
    let narration = bbk_narration::panel(
        state,
        display_view,
        two_columns.then(|| (height - 260.0).max(105.0)),
        preferences,
        kit,
    );
    let active_player = if view.public_view {
        view.active()
            .filter(|unit| {
                classic
                    && view.status == SessionStatus::Active
                    && unit.controller == Controller::Manual
            })
            .map(|unit| unit.team)
    } else {
        view.environment
            .as_ref()
            .filter(|environment| environment.observer.is_none())
            .and(view.active_unit.as_ref())
            .and_then(|unit| {
                [Team::P1, Team::P2].into_iter().find(|team| {
                    *team != view.perspective && view.order[team.index()].contains(unit)
                })
            })
    };
    let observer_switch = active_player.map(|team| {
        ActionButton::new(format!("View {} unit", team.label()))
            .key("bbk-active-view")
            .icon(&icons::OBSERVE)
            .on_press(move |state: &mut State| state.bbk_set_perspective(team))
            .build(kit, preferences, None)
    });
    let side = rune::col()
        .key("bbk-side-column")
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .children(environment_bar(display_view, kit))
        .child(turn_order(view, kit))
        .children(observer_switch)
        .child(narration);
    let main = if two_columns {
        rune::row()
            .w_full()
            .gap(12.0)
            .items_start()
            .child(board_column)
            .child(side.grow(1.0).min_w(0.0))
    } else {
        rune::col()
            .w_full()
            .gap(10.0)
            .child(board_column)
            .child(side)
    };
    rune::col()
        .key("bbk-game")
        .w_full()
        .gap(12.0)
        .child(header)
        .child(main)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_hit_bounds_are_half_open_after_resizing() {
        for dimension in [14, 20] {
            for area in [300.0, 441.5, 880.0] {
                let size = cell_size(area, area, dimension);
                let extent = size * f32::from(dimension);
                assert_eq!(cell_at(0.0, 0.0, size, dimension), Some(Cell::new(0, 0)));
                assert_eq!(cell_at(size, size, size, dimension), Some(Cell::new(1, 1)));
                assert_eq!(
                    cell_at(extent - 0.1, extent - 0.1, size, dimension),
                    Some(Cell::new(dimension - 1, dimension - 1))
                );
                for outside in [-0.1, extent, f32::NAN] {
                    assert_eq!(cell_at(outside, size, size, dimension), None);
                    assert_eq!(cell_at(size, outside, size, dimension), None);
                }
            }
        }
    }
}
