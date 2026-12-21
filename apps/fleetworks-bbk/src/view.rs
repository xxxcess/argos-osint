//! Rune renders only the selected projection and its permitted receipts.
use anyhow::Result;
use fleetworks_bbk_contracts::{
    ActionKind, Cell, Command, Controller, EventKind, EventRecord, Outcome, RosterEntry, Ruleset,
    SessionView, Team, UnitKind, UnitView,
};
use fleetworks_ui::shell::{self, Destination};
use fleetworks_ui::{button, icons, theme};
use rune::{col, row, text, Cx, El, Key, Tx};

use crate::context;
use crate::game::Input;
use crate::store::{Position, PAGE};
use crate::{Screen, State};

fn title(label: impl Into<String>) -> El {
    text(label)
        .role("heading")
        .font(rune::TextStyle {
            size: 23.0,
            line_height: 30.0,
            ..theme::kit().ty.body_medium
        })
        .color(theme::hex(theme::TEXT_PRIMARY))
        .wrap()
}

fn note(label: impl Into<String>) -> El {
    text(label)
        .font(theme::kit().ty.body)
        .color(theme::hex(theme::TEXT_SECONDARY))
        .wrap_anywhere()
}

fn card() -> El {
    col()
        .padding(18.)
        .gap(12.)
        .radius(16.)
        .fill(theme::hex(theme::SURFACE))
        .border_gradient(
            1.,
            theme::hex(theme::METAL_EDGE_TOP),
            theme::hex(theme::BORDER_SUBTLE),
        )
}

fn controls() -> El {
    row().gap(7.).flex_wrap().center_y()
}

fn action(key: &str, label: &str, f: impl Fn(&mut State, &mut Tx) -> Result<()> + 'static) -> El {
    button(key, label, &theme::kit(), move |state: &mut State, tx| {
        state.run(|s| f(s, tx))
    })
}

fn icon(kind: UnitKind, team: Team, size: f32) -> El {
    let symbol = match kind {
        UnitKind::Knight => &icons::KNIGHT_AVATAR,
        UnitKind::Bomber => &icons::BOMBER_AVATAR,
        UnitKind::Banner => &icons::BANNER_AVATAR,
    };
    rune::icon(symbol, size).color(theme::hex(if team == Team::P1 {
        theme::ACCENT
    } else {
        theme::MOLTEN_ACCENT
    }))
}

pub fn render(state: &State, cx: &mut Cx<State>) -> El {
    cx.reduced_motion(state.reduced_motion || cx.system_reduced_motion());
    let [width, height] = cx.layout_size("bbk").unwrap_or([1280., 800.]);
    let kit = theme::kit();
    let rail_width = shell::rail_width(width);
    let expanded = state.context.filter(|_| width >= context::DOCK_MIN_WINDOW);
    let dock_width = if expanded.is_some() {
        context::OPEN_WIDTH
    } else {
        context::RAIL_WIDTH
    };
    let display_width = width - rail_width - dock_width;
    let compact = display_width < 920.;
    let gutter = if compact { 12. } else { 18. };
    let body_width = display_width - 2. * gutter;
    let mut body = col()
        .key("bbk-scroll")
        .grow(1.)
        .min_h(0.)
        .min_w(0.)
        .gap(16.)
        .padding(gutter)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        });
    if let Some(error) = state
        .suite_error
        .as_deref()
        .filter(|_| state.context.is_none())
    {
        body = body.child(card().child(context::launch_error(error)));
    }
    if let Some(error) = &state.error {
        body = body.child(
            card()
                .child(note(error).color(theme::hex(theme::STATUS_ERR)))
                .child(action(
                    "retry",
                    if state.db.is_none() {
                        "Retry"
                    } else {
                        "Dismiss"
                    },
                    |s, _| {
                        if s.db.is_none() {
                            s.open()?;
                        }
                        Ok(())
                    },
                )),
        );
    }
    if state.db.is_some() {
        body = body.child(match state.screen {
            Screen::Home => crate::landing::view(state, body_width, height),
            Screen::Setup => setup(state, compact),
            Screen::History => history(state),
            _ => match play(state, compact, body_width, height) {
                Ok(board) => board,
                Err(err) => note(format!("Recording unavailable · {err}")),
            },
        });
    }
    row()
        .key("bbk")
        .w_full()
        .h_full()
        .gradient(theme::hex("#151A1D"), theme::hex("#090E14"))
        .child(shell::product_rail::<State>(
            Destination::Bbk,
            rail_width,
            &kit,
            State::open_suite_destination,
        ))
        .child(
            col()
                .grow(1.)
                .min_w(0.)
                .min_h(0.)
                .child(crate::landing::header(compact))
                .child(rune::el().w_full().h(1.).fill(theme::divider()))
                .child(
                    row()
                        .grow(1.)
                        .min_h(0.)
                        .child(
                            col()
                                .key("bbk-arena")
                                .grow(1.)
                                .min_w(0.)
                                .min_h(0.)
                                .child(body)
                                .child(crate::landing::game_dock(state)),
                        )
                        .child(match expanded {
                            Some(open) => context::panel(open.mode, state.suite_error.as_deref())
                                .role("complementary")
                                .label("Workstation context"),
                            None => context::rail(),
                        }),
                ),
        )
        .children(
            state
                .context
                .filter(|_| expanded.is_none())
                .map(|open| context::modal(open, state.suite_error.as_deref())),
        )
}

fn setup(state: &State, compact: bool) -> El {
    let mut sides = if compact { col() } else { row() }.gap(14.);
    for (team, roster) in Team::BOTH.into_iter().zip(&state.setup.teams) {
        let index = team.index();
        let mut side = card()
            .grow(1.)
            .child(title(format!("Player {}", index + 1)));
        for (slot, entry) in roster.iter().enumerate() {
            let choice = controls()
                .child(icon(entry.kind, team, 28.))
                .child(note(format!("{}.", slot + 1)))
                .child(action(
                    &format!("unit-{index}-{slot}"),
                    entry.kind.title(),
                    move |s, _| {
                        let entry = &mut s.setup.teams[index][slot];
                        entry.kind = match entry.kind {
                            UnitKind::Knight => UnitKind::Bomber,
                            UnitKind::Bomber => UnitKind::Banner,
                            UnitKind::Banner => UnitKind::Knight,
                        };
                        Ok(())
                    },
                ))
                .child(action(
                    &format!("auto-{index}-{slot}"),
                    if entry.autopilot {
                        "Local planner"
                    } else {
                        "Human"
                    },
                    move |s, _| {
                        let entry = &mut s.setup.teams[index][slot];
                        entry.autopilot = !entry.autopilot;
                        Ok(())
                    },
                ));
            side = side.child(choice);
        }
        let mut options = controls();
        if roster.len() > 1 {
            options = options.child(action(
                &format!("remove-{index}"),
                "Remove last",
                move |s, _| {
                    s.setup.teams[index].pop();
                    Ok(())
                },
            ));
        }
        if roster.len() < 3 {
            options = options.child(action(&format!("add-{index}"), "Add unit", move |s, _| {
                s.setup.teams[index].push(RosterEntry::new(UnitKind::Knight, false));
                Ok(())
            }));
        }
        sides = sides.child(side.child(options));
    }
    col().gap(16.)
        .child(title("Bombs, Banners & Knights"))
        .child(note("Classic V4   /   14 × 14   /   Noon start   /   Offline"))
        .child(note("Choose a class and controller for each turn slot. Play together on this device or face the local planner."))
        .child(sides)
        .child(controls().child(action("start","Start Classic", |s,tx| {
            s.start()?;
            tx.scroll_to_y("bbk-scroll", 0.);
            tx.focus("board", true);
            Ok(())
        })).child(note("Moves save automatically. Learned opponents are unavailable offline.")))
        .child(card().child(title("How to play"))
            .child(note("Defeat every opposing unit. Move one square at a time. Knights attack nearby enemies, Bombers plant or throw explosives and Banners summon ghost fields."))
            .child(note("Each unit sees its own surroundings. Cyan squares mark its current sight. Sight changes as daylight fades. End the turn to pass play.")))
}

fn history(state: &State) -> El {
    let offset = state.offset;
    let resume = state.resume_only;
    let mut page = card().child(title(if resume {
        "Resume a match"
    } else {
        "BBK Studio · Match history"
    }));
    if state.history.is_empty() {
        page = page.child(note("No saved matches here yet. Start a new Classic game."));
    }
    for (index, entry) in state.history.iter().take(PAGE).enumerate() {
        let id = entry.id.clone();
        let id_copy = id.clone();
        let mut line = controls().child(note(format!(
            "{} UTC  ·  {}  ·  {}",
            entry.created,
            id.chars().take(8).collect::<String>(),
            if entry.resumable {
                "In progress"
            } else {
                "Recorded"
            }
        )));
        if entry.resumable {
            line = line.child(action(
                &format!("continue-{index}"),
                "Resume",
                move |s, tx| {
                    s.show(&id_copy, None, false)?;
                    tx.focus("board", true);
                    Ok(())
                },
            ));
        }
        page = page.child(line.child(action(
            &format!("review-{index}"),
            "Review match",
            move |s, tx| {
                tx.scroll_to_y("bbk-scroll", 0.);
                s.show(&id, None, true)
            },
        )));
    }
    let mut nav = controls();
    if offset > 0 {
        nav = nav.child(action("newer", "Newer", move |s, _| {
            s.history(offset.saturating_sub(PAGE), resume)
        }));
    }
    if state.history.len() > PAGE {
        nav = nav.child(action("older", "Older", move |s, _| {
            s.history(offset + PAGE, resume)
        }));
    }
    page.child(nav)
}

fn play(state: &State, compact: bool, width: f32, height: f32) -> Result<El> {
    let Some(position) = &state.position else {
        return Ok(note("Recording unavailable."));
    };
    let replay = state.screen == Screen::Replay;
    let (view, events, receipt) = position.project(state.observer.as_deref())?;
    let rules = board_rules(&view);
    let side_by_side = compact && width >= 470. && height < 600.;
    let env = view.environment.as_ref();
    let clock = env.map_or_else(
        || format!("Legacy V{}", view.ruleset_version),
        |board| {
            format!(
                "{}   ·   {:02}:00   ·   Sight {}",
                board.mode.label(),
                board.hour,
                board.sight_radius
            )
        },
    );
    let mut header = controls()
        .child(title(format!("Turn {}", view.turn)))
        .child(note(clock));
    if let Some(outcome) = view.outcome {
        header = header.child(
            title(match outcome {
                Outcome::Draw => "Draw".into(),
                Outcome::Winner { team } => format!("Player {} wins", team.index() + 1),
            })
            .color(theme::hex(theme::MOLTEN_ACCENT)),
        );
        if !replay {
            let id = view.session.clone();
            header = header.child(action("review", "Review match", move |s, _| {
                s.show(&id, None, true)
            }));
        }
    }
    if let Some(unit) = view.active() {
        let color = theme::hex(if unit.team == Team::P1 {
            theme::ACCENT
        } else {
            theme::MOLTEN_ACCENT
        });
        let mut energy = row().gap(3.).center_y().a11y_hidden();
        for point in 0..rules.turn_ap {
            energy = energy.child(
                rune::el()
                    .size(11., 8.)
                    .radius(2.)
                    .fill(if point < unit.ap {
                        color
                    } else {
                        theme::hex(theme::BORDER_CONTROL)
                    }),
            );
        }
        let unit_label = row()
            .gap(8.)
            .center_y()
            .child(icon(unit.kind, unit.team, 24.))
            .child(note(format!("{} · {} AP", unit.kind.title(), unit.ap)).color(color));
        let summary = if side_by_side {
            col().gap(4.).child(unit_label).child(energy)
        } else {
            unit_label.child(energy)
        };
        header = header.child(
            summary
                .px(10.)
                .py(6.)
                .radius(10.)
                .fill(theme::hex("#0A151E")),
        );
    }
    let detail_width = (width * 0.28).clamp(270., 420.);
    let board_width = if side_by_side {
        width - 172.
    } else if compact {
        width - 36.
    } else {
        width - detail_width - 52.
    };
    let columns = f32::from(rules.board_size);
    let size = ((height - 316.) / columns)
        .clamp(20., 44.)
        .min(board_width / columns)
        .floor();
    let controls = if replay {
        Some(timeline(position))
    } else if view.outcome.is_none() {
        Some(actions(state, position, &view))
    } else {
        None
    };
    let mut content = card().grow(1.).min_w(0.);
    if side_by_side {
        let commands = col().grow(1.).min_w(0.).gap(12.).child(header);
        content = content.padding(10.).child(
            row()
                .gap(16.)
                .child(board(state, &view, size))
                .child(commands.children(controls)),
        );
    } else {
        content = content
            .child(header)
            .child(board(state, &view, size).self_center())
            .children(controls);
    }
    let details = panel(state, position, &view, events, receipt);
    if compact {
        content = content.child(action(
            "drawer",
            if state.drawer {
                "Hide turn details"
            } else {
                "Show turn details"
            },
            |s, tx| {
                s.drawer = !s.drawer;
                tx.scroll_into_view("drawer");
                Ok(())
            },
        ));
        if state.drawer {
            content = content.child(details);
        }
        Ok(content)
    } else {
        Ok(row().gap(16.).child(content).child(details.w(detail_width)))
    }
}

// Board hints and the action bar use the same projected squares. Never
// probe hidden occupancy to decide what a player can select.
fn available_square(view: &SessionView, cell: Cell) -> bool {
    view.environment
        .as_ref()
        .is_none_or(|board| board.visible_cells.contains(&cell) && !board.is_structure(cell))
}

fn move_target(view: &SessionView, rules: &Ruleset, cell: Cell) -> bool {
    view.active().is_some_and(|unit| {
        unit.cell.is_adjacent(cell)
            && available_square(view, cell)
            && view.occupant(cell).is_none()
            && !unit.field.as_ref().is_some_and(|field| field.active)
            && unit.ap >= action_cost(rules, unit, ActionKind::Move)
    })
}

fn board_rules(view: &SessionView) -> &'static Ruleset {
    Ruleset::for_version(view.ruleset_version).unwrap_or(Ruleset::current())
}

fn action_cost(rules: &Ruleset, unit: &UnitView, action: ActionKind) -> u8 {
    if action == ActionKind::Move && unit.kind == UnitKind::Knight && unit.free_steps > 0 {
        0
    } else {
        rules.action_cost(action).unwrap_or(0)
    }
}

fn board(state: &State, view: &SessionView, size: f32) -> El {
    let rules = board_rules(view);
    let width = rules.board_size;
    let extent = size * f32::from(width);
    let env = view.environment.as_ref();
    let start = view.active().map_or(Cell::new(0, 0), |unit| unit.cell);
    let playing = state.screen == Screen::Live
        && view.outcome.is_none()
        && view
            .active()
            .is_some_and(|unit| unit.controller == Controller::Manual);
    let mut grid = col()
        .key("board")
        .focusable(true)
        .focus_ring(2., 3., theme::hex(theme::ACCENT))
        .label("Board. Use arrow keys to select a square, then Tab to choose an action.")
        .size(extent, extent)
        .on_key(move |s: &mut State, event, _| {
            let mut cursor = s.selected.unwrap_or(start);
            match event.key {
                Key::Left => cursor.x = cursor.x.saturating_sub(1),
                Key::Right => cursor.x = (cursor.x + 1).min(width - 1),
                Key::Up => cursor.y = cursor.y.saturating_sub(1),
                Key::Down => cursor.y = (cursor.y + 1).min(width - 1),
                _ => return false,
            }
            s.selected = Some(cursor);
            s.pending = None;
            true
        });
    for y in 0..width {
        let mut line = row();
        for x in 0..width {
            let cell = Cell::new(x, y);
            let structure = env.is_some_and(|b| b.is_structure(cell));
            let visible = env.is_none_or(|b| b.visible_cells.contains(&cell));
            let known = env.is_some_and(|b| b.known_cells.contains(&cell));
            let fill = if structure {
                theme::BORDER_CONTROL
            } else if visible {
                if (x + y) % 2 == 0 {
                    "#164348"
                } else {
                    "#13393E"
                }
            } else if known || view.public_view {
                theme::SURFACE_ELEVATED
            } else if (x + y) % 2 == 0 {
                theme::SURFACE_RAISED
            } else {
                theme::SURFACE
            };
            let mut tile = row()
                .size(size, size)
                .center()
                .fill(theme::hex(fill))
                .radius(3.)
                .border(0.6, theme::hex(theme::BACKGROUND));
            if let Some(unit) = view.occupant(cell) {
                tile = tile.child(icon(unit.kind, unit.team, size * 0.73));
                if view.active_unit.as_ref() == Some(&unit.id) {
                    tile = tile.border(2., theme::hex(theme::TEXT_PRIMARY)).shadow(
                        0.,
                        12.,
                        theme::hex(theme::ACCENT).alpha(0.42),
                    );
                }
            } else if structure {
                tile = tile.child(
                    row()
                        .size(size * 0.55, size * 0.55)
                        .border(1., theme::hex(theme::TEXT_MUTED)),
                );
            } else if let Some(contact) =
                env.and_then(|b| b.last_seen.iter().find(|c| c.cell == cell && !visible))
            {
                tile = tile.child(icon(contact.kind, contact.team, size * 0.6).opacity(0.4));
            }
            if view.bombs.iter().any(|b| b.cell == cell) {
                tile = tile.child(
                    rune::icon(&icons::BOMB, size * 0.45)
                        .absolute(1., 1.)
                        .color(theme::hex(theme::STATUS_ERR)),
                );
            }
            let step = playing && move_target(view, rules, cell);
            let selectable = !playing || available_square(view, cell);
            let label = if step {
                tile = tile.border(1.5, theme::hex(theme::ACCENT));
                format!("Square {cell}, available move")
            } else if !selectable {
                format!("Square {cell}, unavailable")
            } else {
                format!("Square {cell}")
            };
            if state.selected == Some(cell) {
                // The arrow-key cursor may cross blocked cells to reach a
                // distant target. Distinguish it from an actionable target.
                tile = tile.border(
                    2.,
                    theme::hex(if selectable {
                        theme::MOLTEN_ACCENT
                    } else {
                        theme::TEXT_MUTED
                    }),
                );
            }
            if selectable {
                tile = tile.hover(theme::hex(theme::ACCENT_DEEP));
            }
            line = line.child(
                tile.key(format!("square-{x}-{y}"))
                    .label(label)
                    .on_press_tx(move |s: &mut State, tx| {
                        s.selected = selectable.then_some(cell);
                        s.pending = None;
                        tx.focus("board", false);
                    })
                    .focusable(false),
            );
        }
        grid = grid.child(line);
    }
    grid
}

fn actions(state: &State, position: &Position, view: &SessionView) -> El {
    let Some(unit) = view.active() else {
        return note("No active unit");
    };
    if unit.controller == Controller::Autopilot {
        return note("Local planner is playing");
    }
    let rules = board_rules(view);
    let revision = view.revision;
    if let Some(command) = state.pending.clone() {
        let id = view.session.clone();
        return controls()
            .child(note(command.canonical()))
            .child(action("confirm", "Confirm move", move |s, tx| {
                tx.focus("board", true);
                s.submit(&id, revision, Input::Play(command.clone()))
            }))
            .child(action("cancel", "Cancel", |s, tx| {
                s.pending = None;
                tx.focus("board", true);
                Ok(())
            }));
    }
    let mut commands = Vec::new();
    if let Some(cell) = state.selected.filter(|&cell| available_square(view, cell)) {
        if move_target(view, rules, cell) {
            commands.push(Command::Move { to: cell });
        }
        match unit.kind {
            UnitKind::Knight => {
                if let Some(target) = view.occupant(cell).filter(|u| u.team != unit.team) {
                    commands.push(Command::Attack {
                        target: target.id.clone(),
                    });
                }
            }
            UnitKind::Bomber => match view.occupant(cell) {
                None => commands.push(Command::PlantBomb { cell }),
                Some(target) if target.id != unit.id => commands.push(Command::ThrowBomb { cell }),
                Some(_) => {}
            },
            UnitKind::Banner => {}
        }
    }
    if unit.kind == UnitKind::Banner {
        commands.push(if unit.field.as_ref().is_some_and(|field| field.active) {
            Command::FieldOff
        } else {
            Command::FieldOn
        });
    }
    commands.push(Command::EndTurn);
    let mut bar = controls();
    let mut unavailable = Vec::new();
    for command in commands {
        let kind = command.kind();
        let cost = action_cost(rules, unit, kind);
        if unit.ap < cost {
            unavailable.push(note(format!("{} needs {cost} AP.", kind.title())));
            continue;
        }
        // Check a weapon's range, geometry and turn limits only for a target
        // the authorized projection already exposed. The transition is not saved.
        if matches!(
            kind,
            ActionKind::Attack | ActionKind::PlantBomb | ActionKind::ThrowBomb
        ) {
            if let Err(error) = crate::game::transition(
                &position.frame.state,
                revision,
                Input::Play(command.clone()),
            ) {
                unavailable.push(note(format!("{} · {error}", kind.title())));
                continue;
            }
        }
        let label = if kind.spends_ap() {
            format!("{} · {cost} AP", kind.title())
        } else {
            "End turn".into()
        };
        let id = view.session.clone();
        bar = bar.child(action(kind.title(), &label, move |s, tx| {
            if s.confirm && kind.spends_ap() {
                s.pending = Some(command.clone());
                tx.focus("confirm", true);
                Ok(())
            } else {
                tx.focus("board", true);
                s.submit(&id, revision, Input::Play(command.clone()))
            }
        }));
    }
    let hint = state.selected.map_or_else(
        || "Move one step to a cyan-outlined square. Use the pointer or arrow keys.".to_string(),
        |cell| {
            if !available_square(view, cell) {
                return format!("Square {cell} is unavailable. Choose a visible, open square.");
            }
            view.occupant(cell).map_or_else(
                || {
                    if move_target(view, rules, cell) {
                        format!("Target {cell}")
                    } else {
                        format!("Square {cell} · Move one step to a cyan-outlined square.")
                    }
                },
                |u| {
                    format!(
                        "{} at {cell} · {} health · {} shield",
                        u.id, u.health, u.shield
                    )
                },
            )
        },
    );
    col()
        .gap(6.)
        .child(note(hint))
        .child(bar)
        .children(unavailable)
}

fn timeline(position: &Position) -> El {
    let revision = position.frame.state.revision;
    let head = position.summary.head;
    let mut bar = controls().child(note(format!("Replay · {revision} / {head}")));
    if position.previous.unwrap_or(0).saturating_add(1) < revision
        || position.next.unwrap_or(head) > revision.saturating_add(1)
    {
        bar = bar.child(note("Recording gap · missing moves skipped"));
    }
    for (label, to) in [
        ("First", 1),
        ("Previous", position.previous.unwrap_or(0)),
        ("Next", position.next.unwrap_or(0)),
        ("Latest", head),
    ] {
        if to == revision || to == 0 || to > head {
            continue;
        }
        let id = position.summary.id.clone();
        bar = bar.child(action(label, label, move |s, _| {
            s.show(&id, Some(to), true)
        }));
    }
    bar
}

fn panel(
    state: &State,
    position: &Position,
    view: &SessionView,
    events: Vec<EventRecord>,
    receipt: Option<String>,
) -> El {
    let mut side = card();
    if state.screen == Screen::Replay {
        side = side
            .child(title("Perspective"))
            .child(note(state.observer.as_deref().unwrap_or("Public")));
        let mut choices = controls().child(action("public", "Public", |s, _| {
            s.observer = None;
            s.explain = false;
            Ok(())
        }));
        for (index, order) in view.order.iter().enumerate() {
            if position.summary.perspectives & (1 << index) == 0 {
                continue;
            }
            for id in order {
                let id_copy = id.clone();
                choices = choices.child(action(id, id, move |s, _| {
                    s.observer = Some(id_copy.clone());
                    s.explain = false;
                    Ok(())
                }));
            }
        }
        side = side.child(choices);
    }
    if let Some(unit) = view.active() {
        side = side
            .child(
                controls()
                    .child(icon(unit.kind, unit.team, 32.))
                    .child(title(&unit.id)),
            )
            .child(note(format!(
                "{} AP   ·   {} health   ·   {} shield",
                unit.ap, unit.health, unit.shield
            )))
            .child(note(match unit.controller {
                Controller::Manual => "Controller · Human",
                Controller::Autopilot => "Controller · Local planner",
            }));
        if state.labels {
            side = side.child(note(format!(
                "{}   ·   {}",
                unit.kind.title(),
                unit.team.label()
            )));
        }
        if let Some(field) = &unit.field {
            side = side.child(note(format!(
                "{} ghosts · Field {}",
                field.ghosts.len(),
                if field.active { "on" } else { "off" }
            )));
        }
    }
    side = side.child(title("Narration"));
    for event in events.iter().rev().take(6).rev() {
        let text = match &event.kind {
            EventKind::Action {
                unit,
                action,
                ap_cost,
                ..
            } => format!("{unit} · {} cost {ap_cost} AP", action.title()),
            EventKind::Moved { unit, to, .. } => format!("{unit} moved to {to}"),
            EventKind::TurnStarted { unit, ap, .. } => format!("{unit} begins with {ap} AP"),
            EventKind::TurnEnded { unit } => format!("{unit} ended the turn"),
            EventKind::Damage {
                target,
                health_loss,
                shield_loss,
                ..
            } => format!("{target} lost {health_loss} health and {shield_loss} shield"),
            EventKind::SessionCreated { first_team, .. } => {
                format!("{} moves first", first_team.label())
            }
            EventKind::GameOver { .. } => "Match complete".into(),
            EventKind::UnitDefeated { unit } => format!("{unit} fell"),
            _ => continue,
        };
        side = side.child(note(text));
    }
    if events.is_empty() {
        side = side.child(note("No recorded events in this view."));
    }
    side = side.child(action("why", "Why this move?", |s, _| {
        s.explain = !s.explain;
        Ok(())
    }));
    if state.explain {
        side = side.child(note(receipt.unwrap_or_else(|| {
            "No decision receipt available for this perspective.".into()
        })));
    }
    side = side.child(title("Recorded turns"));
    if position.turns.is_empty() {
        return side.child(note("No completed turns in this window."));
    }
    let mut turns = controls();
    for &(turn, revision) in &position.turns {
        let id = view.session.clone();
        turns = turns.child(action(
            &format!("turn-{turn}"),
            &format!("{turn}"),
            move |s, _| {
                s.show(&id, Some(revision), true)?;
                if let Some(frame) = s.position.as_mut().map(|p| &mut p.frame) {
                    if let Some(closed) = frame.closed.take() {
                        frame.events.retain(|event| event.turn <= closed.turn);
                        frame.state = closed;
                    }
                }
                Ok(())
            },
        ));
    }
    side.child(turns)
}
