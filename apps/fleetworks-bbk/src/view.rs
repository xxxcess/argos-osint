//! Rune renders only the selected projection and its permitted receipts.
use anyhow::Result;
use fleetworks_bbk_contracts::{
    ActionKind, Cell, Command, Controller, EventKind, EventRecord, Outcome, RosterEntry, Ruleset,
    SessionView, Team, UnitKind, UnitView,
};
use fleetworks_ui::shell::{self, Destination, Glyph};
use fleetworks_ui::{button, icons, theme};
use rune::{col, row, text, Cx, El, Key, Tx};

use crate::game::Input;
use crate::landing::{activate, back, label, primary, primary_with_icon, secondary};
use crate::store::{Position, PAGE};
use crate::{classic_icons, context};
use crate::{Screen, State};

fn title(label: impl Into<String>) -> El {
    heading(label, 20.)
}

fn heading(name: impl Into<String>, size: f32) -> El {
    label(name, size, 720.).role("heading").wrap()
}

fn eyebrow(name: &str) -> El {
    label(name, 13., 720.).color(shell::gold())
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
        .fill(theme::hex("#101D29"))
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
        UnitKind::Knight => &classic_icons::KNIGHT,
        UnitKind::Bomber => &classic_icons::BOMBER,
        UnitKind::Banner => &classic_icons::BANNER,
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
    let rail_width = if width < 800. {
        50.
    } else {
        shell::rail_width(width)
    };
    let expanded = state.context.filter(|_| width >= context::DOCK_MIN_WINDOW);
    let arena = matches!(state.screen, Screen::Live | Screen::Replay);
    let compact_context = width < 800. && arena;
    let dock_width = if expanded.is_some() {
        context::OPEN_WIDTH
    } else if compact_context {
        0.
    } else {
        context::RAIL_WIDTH
    };
    let display_width = width - rail_width - dock_width;
    let compact = display_width < 780.;
    let (left_gutter, right_gutter, vertical_gutter) = if compact_context {
        (5., 10., 5.)
    } else if compact {
        (10., 10., 10.)
    } else {
        (18., 18., 18.)
    };
    let body_width = display_width - left_gutter - right_gutter;
    let content_width = if body_width > 1000. {
        (body_width * 0.86).min(1046.)
    } else {
        body_width
    };
    let mut body = col()
        .key("bbk-scroll")
        .grow(1.)
        .min_h(0.)
        .min_w(0.)
        .items_center()
        .gap(16.)
        .pl(left_gutter)
        .pr(right_gutter)
        .py(vertical_gutter)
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
        body = body.child(
            (match state.screen {
                Screen::Home => crate::landing::view(state, content_width, height),
                Screen::Setup => setup(state, compact),
                Screen::History => history(state, compact),
                _ => match play(state, compact, content_width, height, compact_context) {
                    Ok(board) => board,
                    Err(err) => note(format!("Recording unavailable · {err}")),
                },
            })
            .w(content_width),
        );
    }
    row()
        .key("bbk")
        .w_full()
        .h_full()
        .fill(theme::hex("#090E18"))
        .child(
            shell::artwork(Glyph::Bbk, width - rail_width, height)
                .absolute(rail_width, 0.)
                .opacity(0.08),
        )
        .child(
            rune::el()
                .size(width - rail_width, height)
                .absolute(rail_width, 0.)
                .gradient(
                    theme::hex("#090E18").alpha(0.0),
                    theme::hex("#090E18").alpha(0.86),
                )
                .inert()
                .a11y_hidden(),
        )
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
                .child(crate::landing::header(width < 800.))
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
                                .child(body),
                        )
                        .children((!compact_context).then(|| {
                            match expanded {
                                Some(open) => {
                                    context::panel(open.mode, state.suite_error.as_deref())
                                        .role("complementary")
                                        .label("Workstation context")
                                }
                                None => context::rail(),
                            }
                        })),
                ),
        )
        .children(
            state
                .context
                .filter(|_| expanded.is_none())
                .map(|open| context::modal(open, state.suite_error.as_deref())),
        )
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum SetupChoice {
    Unit { team: usize, slot: usize },
    Controller { team: usize, slot: usize },
}

impl SetupChoice {
    pub(super) fn key(self) -> String {
        match self {
            Self::Unit { team, slot } => format!("unit-{team}-{slot}"),
            Self::Controller { team, slot } => format!("auto-{team}-{slot}"),
        }
    }
}

fn game_title(name: &str, subtitle: &str, compact: bool) -> El {
    row()
        .gap(16.)
        .min_h(if compact { 50. } else { 84. })
        .child(
            col()
                .grow(1.)
                .min_w(0.)
                .gap(if compact { 4. } else { 7. })
                .child(heading(name, if compact { 24. } else { 36. }))
                .child(note(subtitle)),
        )
        .child(back("Back").w(if compact { 88. } else { 128. }).h(47.))
}

fn unit_description(kind: UnitKind) -> &'static str {
    match kind {
        UnitKind::Knight => "Melee / armor",
        UnitKind::Bomber => "Explosives",
        UnitKind::Banner => "Ghost field",
    }
}

fn setup_field(state: &State, choice: SetupChoice, name: &str, content: El) -> El {
    let expanded = state.setup_choice == Some(choice);
    let key = choice.key();
    activate(
        content.child(
            rune::icon(&icons::CHEVRON_DOWN, 14.)
                .color(theme::hex(theme::TEXT_SECONDARY))
                .a11y_hidden(),
        ),
        &key,
        name,
        move |state, tx| {
            if state.setup_choice == Some(choice) {
                state.setup_choice = None;
                tx.focus(choice.key(), true);
            } else {
                state.setup_choice = Some(choice);
                tx.scroll_into_view("bbk-setup-choices");
            }
            Ok(())
        },
    )
    .expanded(expanded)
}

fn setup_options(choice: SetupChoice) -> El {
    let menu = controls().key("bbk-setup-choices").role("group");
    match choice {
        SetupChoice::Unit { team, slot } => menu.children(
            [UnitKind::Knight, UnitKind::Bomber, UnitKind::Banner].map(|kind| {
                action(
                    &format!("select-{}", kind.title()),
                    kind.title(),
                    move |state, tx| {
                        state.setup.teams[team][slot].kind = kind;
                        state.setup_choice = None;
                        tx.focus(choice.key(), true);
                        Ok(())
                    },
                )
            }),
        ),
        SetupChoice::Controller { team, slot } => menu.children(
            [(false, "Human"), (true, "Local planner")].map(|(autopilot, label)| {
                action(
                    if autopilot {
                        "select-planner"
                    } else {
                        "select-human"
                    },
                    label,
                    move |state, tx| {
                        state.setup.teams[team][slot].autopilot = autopilot;
                        state.setup_choice = None;
                        tx.focus(choice.key(), true);
                        Ok(())
                    },
                )
            }),
        ),
    }
}

fn setup(state: &State, compact: bool) -> El {
    let rules = Ruleset::current();
    let mut sides = if compact { col() } else { row() }.gap(16.);
    for (team, roster) in Team::BOTH.into_iter().zip(&state.setup.teams) {
        let index = team.index();
        let accent = if team == Team::P1 {
            shell::mint()
        } else {
            shell::gold()
        };
        let header = row()
            .h(58.)
            .px(18.)
            .center_y()
            .gap(10.)
            .fill(theme::hex("#142735"))
            .child(
                rune::el()
                    .size(12., 12.)
                    .radius(6.)
                    .fill(accent)
                    .a11y_hidden(),
            )
            .child(heading(format!("Player {}", index + 1), 22.).color(accent))
            .child(rune::el().grow(1.))
            .child(note(format!(
                "{} of {} units",
                roster.len(),
                rules.max_units
            )));
        let mut roster_body = col().padding(16.).gap(10.);
        for (slot, entry) in roster.iter().enumerate() {
            let class = SetupChoice::Unit { team: index, slot };
            let controller = SetupChoice::Controller { team: index, slot };
            let field = row()
                .center_y()
                .min_w(0.)
                .grow(1.)
                .h(46.)
                .radius(8.)
                .px(6.)
                .gap(13.)
                .hover(theme::hex("#162C3A"))
                .press(theme::hex("#1C3341"))
                .child(icon(entry.kind, team, 29.))
                .child(
                    col()
                        .grow(1.)
                        .min_w(0.)
                        .gap(2.)
                        .child(label(entry.kind.title(), 17., 720.))
                        .child(
                            label(unit_description(entry.kind), 12., 460.)
                                .color(theme::hex(theme::TEXT_SECONDARY)),
                        ),
                );
            let controller_name = if entry.autopilot {
                "Local planner"
            } else {
                "Human"
            };
            let controller_field = row()
                .center_y()
                .h(40.)
                .w(if compact { 122. } else { 170. })
                .px(if compact { 8. } else { 14. })
                .gap(5.)
                .radius(9.)
                .fill(theme::hex("#1E3343"))
                .border(1., theme::hex("#2A414F"))
                .hover(theme::hex("#294756"))
                .press(theme::hex("#172A39"))
                .child(label(controller_name, 14., 690.))
                .child(rune::el().grow(1.));
            let row = row()
                .center_y()
                .h(66.)
                .px(if compact { 9. } else { 15. })
                .gap(if compact { 7. } else { 15. })
                .radius(10.)
                .fill(theme::hex("#0B1823"))
                .border(1., theme::hex("#233B4C"))
                .child(
                    label(format!("{}.", slot + 1), 14., 710.)
                        .color(theme::hex(theme::TEXT_SECONDARY)),
                )
                .child(setup_field(state, class, entry.kind.title(), field))
                .children((!compact).then(|| rune::el().size(1., 40.).fill(theme::divider())))
                .child(setup_field(
                    state,
                    controller,
                    controller_name,
                    controller_field,
                ));
            roster_body = roster_body.child(row);
            if let Some(choice) = state
                .setup_choice
                .filter(|choice| *choice == class || *choice == controller)
            {
                roster_body = roster_body.child(setup_options(choice));
            }
        }
        let mut options = controls();
        if roster.len() > 1 {
            options = options.child(
                action(&format!("remove-{index}"), "Remove last", move |s, tx| {
                    s.setup.teams[index].pop();
                    s.setup_choice = None;
                    tx.focus(format!("add-{index}"), true);
                    Ok(())
                })
                .size(145., 40.),
            );
        }
        if roster.len() < usize::from(rules.max_units) {
            options = options.child(action(&format!("add-{index}"), "Add unit", move |s, tx| {
                s.setup.teams[index].push(RosterEntry::new(UnitKind::Knight, false));
                s.setup_choice = None;
                tx.focus(
                    format!("unit-{index}-{}", s.setup.teams[index].len() - 1),
                    true,
                );
                Ok(())
            }));
        }
        sides = sides.child(
            card()
                .padding(0.)
                .gap(0.)
                .clip_rounded(16.)
                .grow(1.)
                .min_w(0.)
                .child(header)
                .child(
                    roster_body.child(
                        options
                            .mt(4.)
                            .child(rune::el().grow(1.))
                            .child(note("Local planner available")),
                    ),
                ),
        );
    }
    let guide = if compact { col() } else { row() };
    let guide = guide.gap(18.).children(
        [
            (
                UnitKind::Knight,
                "Attack nearby enemies. Armor absorbs damage.",
            ),
            (
                UnitKind::Bomber,
                "Plant or throw explosives. Choose a legal target.",
            ),
            (
                UnitKind::Banner,
                "Summon ghost fields. Manage field and AP.",
            ),
        ]
        .map(|(kind, detail)| {
            row()
                .grow(1.)
                .min_w(0.)
                .gap(10.)
                .child(icon(kind, Team::P2, 30.))
                .child(
                    col()
                        .grow(1.)
                        .min_w(0.)
                        .gap(4.)
                        .child(title(kind.title()))
                        .child(note(detail)),
                )
        }),
    );
    col()
        .gap(18.)
        .child(game_title(
            "Set up Classic",
            "14 × 14 · Noon start · Offline",
            compact,
        ))
        .child(sides)
        .child(
            card()
                .min_h(if compact { 0. } else { 149. })
                .child(title("How to play"))
                .child(guide),
        )
        .child(
            controls()
                .child(
                    col()
                        .gap(4.)
                        .child(note("Learned opponents are unavailable offline."))
                        .child(note(
                            "Set the controller for each turn slot before starting.",
                        )),
                )
                .child(rune::el().grow(1.))
                .child(
                    primary("start", "Start Classic", Glyph::Play, |s, tx| {
                        s.start()?;
                        s.setup_choice = None;
                        tx.scroll_to_y("bbk-scroll", 0.);
                        tx.focus("board", true);
                        Ok(())
                    })
                    .size(
                        if compact { 164. } else { 220. },
                        if compact { 46. } else { 56. },
                    ),
                ),
        )
}

fn history(state: &State, compact: bool) -> El {
    let offset = state.offset;
    let resume = state.resume_only;
    let mut page = col().gap(if compact { 14. } else { 18. }).child(game_title(
        if resume {
            "Resume a match"
        } else {
            "Match history"
        },
        "BBK Studio",
        compact,
    ));
    if state.history.is_empty() {
        return page
            .child(card().child(note("No saved matches here yet. Start a new Classic game.")));
    }
    for (index, entry) in state.history.iter().take(PAGE).enumerate() {
        let id = entry.id.clone();
        let id_copy = id.clone();
        let mut buttons = if compact { row().flex_wrap() } else { col() }.gap(10.);
        if entry.resumable {
            buttons = buttons.child(
                primary(
                    &format!("continue-{index}"),
                    "Resume",
                    Glyph::Play,
                    move |s, tx| {
                        s.show(&id_copy, None, false)?;
                        tx.scroll_to_y("bbk-scroll", 0.);
                        tx.focus("board", true);
                        Ok(())
                    },
                )
                .size(
                    if compact { 164. } else { 198. },
                    if compact { 46. } else { 52. },
                ),
            );
        }
        buttons = buttons.child(
            secondary(
                &format!("review-{index}"),
                "Review match",
                Glyph::ArrowUpRight,
                move |s, tx| {
                    s.show(&id, None, true)?;
                    tx.scroll_to_y("bbk-scroll", 0.);
                    tx.focus("board", true);
                    Ok(())
                },
            )
            .size(
                if compact { 148. } else { 198. },
                if compact { 44. } else { 50. },
            ),
        );
        let detail = col()
            .grow(1.)
            .min_w(0.)
            .gap(8.)
            .child(eyebrow("CLASSIC"))
            .child(heading(
                if entry.resumable {
                    "In progress"
                } else {
                    "Recorded"
                },
                if compact { 24. } else { 27. },
            ))
            .child(note(saved_time(&entry.created)))
            .child(
                row()
                    .self_start()
                    .center_y()
                    .h(30.)
                    .mt(if compact { 0. } else { 17. })
                    .px(10.)
                    .gap(7.)
                    .radius(8.)
                    .fill(theme::hex("#17313C"))
                    .child(
                        rune::el()
                            .size(6., 6.)
                            .radius(3.)
                            .fill(shell::mint())
                            .a11y_hidden(),
                    )
                    .child(label("Saved locally", 13., 710.).color(shell::mint())),
            )
            .description(entry.id.clone());
        let item = if compact {
            col()
                .gap(12.)
                .child(
                    row()
                        .gap(12.)
                        .child(shell::artwork(Glyph::Bbk, 104., 84.))
                        .child(detail),
                )
                .child(buttons)
        } else {
            row()
                .center_y()
                .gap(20.)
                .child(shell::artwork(Glyph::Bbk, 228., 162.))
                .child(detail)
                .child(buttons.pr(15.))
        };
        page = page.child(card().padding(10.).child(item));
    }
    let visible = state.history.len().min(PAGE);
    let mut nav = controls()
        .mt(if compact { 0. } else { 18. })
        .child(note(if visible == 1 {
            "1 match".into()
        } else {
            format!("{visible} matches")
        }));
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

fn saved_time(created: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let format_time = || {
        let (date, time) = created.split_once(' ')?;
        let (year, month_day) = date.split_once('-')?;
        let (month, day) = month_day.split_once('-')?;
        let month: usize = month.parse().ok()?;
        let name = MONTHS.get(month.checked_sub(1)?)?;
        Some(format!("{day} {name} {year} · {time} UTC"))
    };
    format_time().unwrap_or_else(|| format!("{created} UTC"))
}

fn play(
    state: &State,
    compact: bool,
    width: f32,
    height: f32,
    compact_context: bool,
) -> Result<El> {
    let Some(position) = &state.position else {
        return Ok(note("Recording unavailable."));
    };
    let replay = state.screen == Screen::Replay;
    let (view, events, receipt) = position.project(state.observer.as_deref())?;
    let compact_live = compact && !replay && view.outcome.is_none();
    let rules = board_rules(&view);
    let side_by_side = !compact || width >= 500.;
    let panel_width = if compact_context && side_by_side {
        (width * 0.4).clamp(188., 225.)
    } else if compact {
        (width * 0.36).clamp(182., 220.)
    } else {
        (width * 0.365).clamp(280., 382.)
    };
    let gaps = if compact { 10. } else { 16. };
    let board_width = if side_by_side {
        width - panel_width - gaps
    } else {
        width
    };
    let board_padding = if compact { 17. } else { 64. };
    let columns = f32::from(rules.board_size);
    let size = ((height - if compact { 120. } else { 210. }) / columns)
        .max(18.)
        .min((board_width - board_padding) / columns)
        .min(46.)
        .floor();
    let left = board_panel(state, &view, size, compact, replay, position.summary.head)
        .w(board_width)
        .min_w(0.);
    let mut inspector = card()
        .w(if side_by_side { panel_width } else { width })
        .padding(if compact { 12. } else { 22. })
        .gap(if compact { 8. } else { 12. });
    if replay {
        inspector = inspector.child(perspectives(state, position, &view, compact));
    } else if let Some(outcome) = view.outcome {
        inspector = inspector.child(match_result(&view, outcome, compact));
    } else {
        let position = view.active().and_then(|unit| {
            let order = &view.order[unit.team.index()];
            let slot = order.iter().position(|id| id == &unit.id)? + 1;
            Some(format!("{} · slot {slot}", unit.team.label()))
        });
        inspector = inspector.child(
            row()
                .center_y()
                .child(eyebrow("ACTIVE UNIT"))
                .child(rune::el().grow(1.))
                .children(position.filter(|_| !compact).map(note)),
        );
    }
    if let Some(unit) = view.active() {
        inspector = inspector.child(unit_profile(
            &view,
            unit,
            rules,
            replay,
            compact,
            state.labels,
        ));
    }
    if !replay && view.outcome.is_none() {
        inspector = inspector.child(actions(state, position, &view, compact));
    }
    let details = turn_details(state, position, &view, events, receipt);
    let footer = if replay {
        timeline(position, compact)
    } else if view.outcome.is_some() {
        let id = view.session.clone();
        col()
            .gap(10.)
            .child(
                primary("review", "Review match", Glyph::Play, move |s, tx| {
                    s.show(&id, None, true)?;
                    tx.scroll_to_y("bbk-scroll", 0.);
                    tx.focus("board", true);
                    Ok(())
                })
                .w_full()
                .h(if compact { 46. } else { 55. }),
            )
            .child(
                row()
                    .gap(9.)
                    .child(
                        secondary("new", "New match", Glyph::Plus, |s, tx| {
                            s.configure(None, tx);
                            Ok(())
                        })
                        .grow(1.)
                        .min_w(0.)
                        .px(5.)
                        .h(if compact { 40. } else { 52. }),
                    )
                    .child(
                        back(if compact { "Back" } else { "Back to BBK" })
                            .grow(1.)
                            .min_w(0.)
                            .px(5.)
                            .h(if compact { 40. } else { 52. }),
                    ),
            )
    } else {
        col().children(end_turn(state, &view, compact))
    };
    if compact {
        inspector = inspector.child(
            action(
                "drawer",
                if state.drawer {
                    "Hide narration & turns"
                } else {
                    "Narration & turns"
                },
                |s, tx| {
                    s.drawer = !s.drawer;
                    if s.drawer {
                        tx.scroll_into_view("bbk-turn-details");
                    }
                    Ok(())
                },
            )
            .expanded(state.drawer)
            .h(38.)
            .mt(if compact_live { 4. } else { 0. })
            .fill(theme::hex("#233242")),
        );
    } else {
        inspector = inspector.child(details);
        inspector = inspector.child(rune::el().grow(1.));
        inspector = inspector.child(footer);
        return Ok(col()
            .gap(10.)
            .child(row().gap(gaps).child(left).child(inspector))
            .child(arena_navigation(replay, view.outcome.is_some()).mt(20.)));
    }
    inspector = inspector.child(footer.mt(if compact_live { 5. } else { 0. }));

    let right = col()
        .w(if side_by_side { panel_width } else { width })
        .gap(8.)
        .mt(if side_by_side { 31. } else { 0. })
        .child(inspector)
        .children(compact_context.then(context::compact_controls));
    let layout = if side_by_side { row() } else { col() };
    Ok(col()
        .gap(10.)
        .child(layout.gap(gaps).child(left).child(right))
        .children(
            state
                .drawer
                .then(|| card().key("bbk-turn-details").child(details)),
        )
        .child(arena_navigation(replay, view.outcome.is_some()).mt(12.)))
}

fn arena_navigation(replay: bool, complete: bool) -> El {
    controls()
        .children((!complete || replay).then(|| back("Back")))
        .child(secondary(
            "studio",
            "Match history",
            Glyph::Studio,
            |state, tx| {
                state.history(0, false)?;
                tx.scroll_to_y("bbk-scroll", 0.);
                tx.focus("review-0", true);
                Ok(())
            },
        ))
}

fn board_panel(
    state: &State,
    view: &SessionView,
    size: f32,
    compact: bool,
    replay: bool,
    head: u64,
) -> El {
    let team = view.active().map(|unit| unit.team);
    let clock = view.environment.as_ref().map(|board| {
        let accent = if (6..18).contains(&board.hour) {
            shell::gold()
        } else {
            theme::hex("#BAC4FF")
        };
        row()
            .center_y()
            .gap(8.)
            .children((!compact).then(|| {
                rune::el()
                    .size(10., 10.)
                    .radius(5.)
                    .fill(accent)
                    .a11y_hidden()
            }))
            .child(
                label(
                    format!("{:02}:00 / Sight {}", board.hour, board.sight_radius),
                    if compact { 11. } else { 16. },
                    if compact { 450. } else { 700. },
                )
                .color(theme::hex(theme::TEXT_SECONDARY)),
            )
    });
    let public = view.public_view;
    let state_label = if view.outcome.is_some() {
        Some("Match complete".to_owned())
    } else if replay {
        Some(
            if public {
                "Public replay"
            } else {
                "Unit replay"
            }
            .to_owned(),
        )
    } else {
        team.map(|value| format!("Player {}", value.index() + 1))
    };
    let heading = if compact {
        format!("Classic · Turn {}", view.turn)
    } else {
        format!("Turn {}", view.turn)
    };
    let legend = row()
        .center_y()
        .flex_wrap()
        .gap(17.)
        .children(
            (!compact).then(|| label("Board", 12., 710.).color(theme::hex(theme::TEXT_SECONDARY))),
        )
        .children((!public).then(|| legend_item("Visible", "#285860", compact)))
        .children((!public).then(|| legend_item("Remembered", "#303D55", compact)))
        .children(public.then(|| legend_item("Recorded", "#263548", compact)))
        .children((!compact).then(|| legend_item("Structure", "#606F80", compact)))
        .children(
            (!replay && view.outcome.is_none())
                .then(|| legend_item("Legal move", "#58DFD4", compact)),
        )
        .child(rune::el().grow(1.))
        .children((!compact && view.outcome.is_some()).then(|| {
            label("Public final position", 12., 690.).color(theme::hex(theme::TEXT_SECONDARY))
        }))
        .children((!compact && replay && view.outcome.is_none()).then(|| {
            label(format!("Revision {} of {head}", view.revision), 12., 690.)
                .color(theme::hex(theme::TEXT_SECONDARY))
        }));
    let header = controls()
        .gap(10.)
        .pl(if compact { 14. } else { 0. })
        .pr(if compact { 16. } else { 0. })
        .child(label(heading, if compact { 17. } else { 28. }, 740.).role("heading"))
        .children(compact.then(|| rune::el().grow(1.)))
        .children((!compact && view.outcome.is_none()).then(|| rune::el().w(48.)))
        .children((view.outcome.is_none()).then_some(clock).flatten())
        .children((!compact).then(|| rune::el().grow(1.)))
        .children(
            (!compact)
                .then_some(state_label)
                .flatten()
                .map(|status| label(status, 14., 710.).color(shell::gold())),
        );
    let body = if compact {
        col().gap(1.)
    } else {
        card()
            .px(24.)
            .pt(15.)
            .pb(23.)
            .gap(8.)
            .gradient(theme::hex("#162E38"), theme::hex("#101D29"))
    };
    body.child(
        col()
            .gap(0.)
            .children((!compact).then(|| eyebrow("CLASSIC")))
            .child(header),
    )
    .child(board(state, view, size, compact).self_center())
    .child(legend.mt(if compact { 16. } else { 14. }))
}

fn legend_item(name: &str, color: &str, compact: bool) -> El {
    let size = if compact { 6. } else { 14. };
    row()
        .center_y()
        .gap(7.)
        .child(
            rune::el()
                .size(size, size)
                .radius(if compact { 3. } else { 2. })
                .fill(theme::hex(color))
                .a11y_hidden(),
        )
        .child(
            label(name, if compact { 10. } else { 12. }, 470.)
                .color(theme::hex(theme::TEXT_SECONDARY)),
        )
}

fn unit_profile(
    view: &SessionView,
    unit: &UnitView,
    rules: &Ruleset,
    replay: bool,
    compact: bool,
    labels: bool,
) -> El {
    let accent = if unit.team == Team::P1 {
        shell::mint()
    } else {
        shell::gold()
    };
    let controller = match unit.controller {
        Controller::Manual => "Human",
        Controller::Autopilot => "Local planner",
    };
    let slot = view.order[unit.team.index()]
        .iter()
        .position(|id| id == &unit.id)
        .map(|i| i + 1);
    let info = if compact {
        slot.map_or_else(
            || controller.to_owned(),
            |slot| format!("{controller} · slot {slot}"),
        )
    } else if replay && labels {
        format!("{} · Player {}", unit.kind.title(), unit.team.index() + 1)
    } else if labels {
        format!("{} · {controller}", unit.kind.title())
    } else {
        controller.to_owned()
    };
    let portrait = if compact {
        icon(unit.kind, unit.team, 23.)
    } else {
        let size = if replay { 60. } else { 73. };
        row()
            .size(size, size)
            .radius(size * 0.5)
            .center()
            .fill(accent.alpha(0.13))
            .border(1., accent.alpha(0.65))
            .child(icon(unit.kind, unit.team, size * 0.75))
    };
    let compact_live = compact && !replay && view.outcome.is_none();
    let mut profile = col()
        .gap(if compact_live {
            9.
        } else if compact {
            5.
        } else {
            12.
        })
        .child(
            row()
                .center_y()
                .gap(if compact { 7. } else { 12. })
                .mt(if compact_live { 4. } else { 0. })
                .child(portrait)
                .child(
                    col()
                        .grow(1.)
                        .min_w(0.)
                        .gap(if compact { 4. } else { 5. })
                        .child(if compact {
                            let unit_label = if labels {
                                format!("{} · {}", unit.id, unit.kind.title())
                            } else {
                                unit.id.clone()
                            };
                            label(unit_label, 14., 710.)
                        } else {
                            heading(&unit.id, if replay { 24. } else { 27. })
                        })
                        .child(
                            label(info, if compact { 12. } else { 14. }, 450.)
                                .color(theme::hex(theme::TEXT_SECONDARY)),
                        ),
                )
                .children((!compact && !replay).then(|| {
                    row()
                        .size(60., 32.)
                        .center()
                        .radius(9.)
                        .fill(accent.alpha(0.12))
                        .border(1., accent.alpha(0.45))
                        .child(
                            label(
                                format!("{}{}", column_name(unit.cell.x), unit.cell.y + 1),
                                13.,
                                720.,
                            )
                            .color(accent),
                        )
                })),
        );
    if replay {
        return profile.child(label(
            format!(
                "{} AP · {} health · {} shield",
                unit.ap, unit.health, unit.shield
            ),
            15.,
            460.,
        ));
    }
    let shield_max = if unit.kind == UnitKind::Knight {
        rules.knight_max_shield.max(unit.shield)
    } else {
        unit.shield
    };
    profile = profile
        .child(
            unit_meter("Health", unit.health, rules.start_health, accent, compact)
                .mt(if compact_live { 10. } else { 0. }),
        )
        .child(unit_meter(
            "Shield",
            unit.shield,
            shield_max,
            shell::mint(),
            compact,
        ))
        .children((!compact).then(|| rune::el().h(1.).fill(theme::divider()).mt(5.)))
        .child(
            row()
                .center_y()
                .child(label(
                    "Action points",
                    if compact { 14. } else { 19. },
                    710.,
                ))
                .child(rune::el().grow(1.))
                .child(
                    label(
                        format!("{} / {}", unit.ap, rules.turn_ap),
                        if compact { 13. } else { 19. },
                        720.,
                    )
                    .color(accent),
                ),
        )
        .child(
            meter(unit.ap, rules.turn_ap, accent)
                .h(if compact { 6. } else { 12. })
                .gap(if compact { 1. } else { 5. })
                .role("status")
                .label(format!("Action points: {} of {}", unit.ap, rules.turn_ap)),
        );
    profile
}

fn unit_meter(name: &str, value: u8, total: u8, accent: rune::Color, compact: bool) -> El {
    row()
        .center_y()
        .gap(4.)
        .role("status")
        .label(format!("{name}: {value} of {total}"))
        .child(
            label(
                name,
                if compact { 11. } else { 14. },
                if compact { 450. } else { 670. },
            )
            .color(theme::hex(theme::TEXT_SECONDARY))
            .w(if compact { 72. } else { 104. })
            .a11y_hidden(),
        )
        .child(
            meter(value, total, accent)
                .h(if compact { 7. } else { 12. })
                .grow(1.),
        )
}

fn meter(value: u8, total: u8, accent: rune::Color) -> El {
    row().h(9.).gap(4.).children((0..total.max(1)).map(|index| {
        rune::el()
            .grow(1.)
            .h_full()
            .radius(3.)
            .fill(if index < value {
                accent
            } else {
                theme::hex("#334454")
            })
            .a11y_hidden()
    }))
}

fn match_result(view: &SessionView, outcome: Outcome, compact: bool) -> El {
    let status = match outcome {
        Outcome::Draw => "Draw".into(),
        Outcome::Winner { team } => format!("Player {} wins", team.index() + 1),
    };
    let survivor = match outcome {
        Outcome::Winner { team } => view
            .units
            .iter()
            .find(|unit| unit.alive && unit.team == team),
        Outcome::Draw => None,
    };
    col().gap(10.).child(eyebrow("MATCH RESULT")).child(
        col()
            .items_center()
            .mt(if compact { 0. } else { 7. })
            .gap(if compact { 5. } else { 11. })
            .children(survivor.map(|unit| {
                let size = if compact { 67. } else { 134. };
                row()
                    .size(size, size)
                    .radius(size * 0.5)
                    .center()
                    .fill(shell::gold().alpha(0.14))
                    .border(1., shell::gold().alpha(0.50))
                    .child(
                        row()
                            .size(size - 14., size - 14.)
                            .radius(size * 0.5)
                            .center()
                            .border(1., shell::gold().alpha(0.35))
                            .child(icon(unit.kind, unit.team, size * 0.71)),
                    )
            }))
            .child(heading(status, if compact { 21. } else { 33. }).color(shell::gold()))
            .child(
                label(
                    format!("Classic · Turn {}", view.turn),
                    if compact { 13. } else { 16. },
                    670.,
                )
                .color(theme::hex(theme::TEXT_SECONDARY)),
            ),
    )
}

fn end_turn(state: &State, view: &SessionView, compact: bool) -> Option<El> {
    if state.pending.is_some()
        || view
            .active()
            .is_none_or(|unit| unit.controller != Controller::Manual)
    {
        return None;
    }
    let id = view.session.clone();
    let revision = view.revision;
    Some(
        primary_with_icon(
            "End turn",
            "End turn",
            (!compact).then_some(Glyph::ArrowUpRight),
            move |s, tx| {
                tx.focus("board", true);
                s.submit(&id, revision, Input::Play(Command::EndTurn))
            },
        )
        .w_full()
        .h(if compact { 36. } else { 51. }),
    )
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

fn column_name(column: u8) -> char {
    char::from(b'A' + column)
}

fn board(state: &State, view: &SessionView, size: f32, compact: bool) -> El {
    let rules = board_rules(view);
    let width = rules.board_size;
    let extent = size * f32::from(width);
    let axis = 17.;
    let axis_height = if compact { 10. } else { 17. };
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
        .size(extent + axis, extent + axis_height)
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
    let axis_labels = rune::TextStyle {
        size: if compact { 7.5 } else { 12. },
        weight: if compact { 570. } else { 650. },
        ..theme::kit().ty.small
    };
    grid = grid.child(
        row()
            .child(rune::el().size(axis, axis_height))
            .children((0..width).map(|x| {
                row().size(size, axis_height).center().child(
                    text(column_name(x).to_string())
                        .font(axis_labels)
                        .color(theme::hex(theme::TEXT_SECONDARY))
                        .a11y_hidden(),
                )
            })),
    );
    for y in 0..width {
        let mut line = row().child(
            row().size(axis, size).center().child(
                text((y + 1).to_string())
                    .font(axis_labels)
                    .color(theme::hex(theme::TEXT_SECONDARY))
                    .a11y_hidden(),
            ),
        );
        for x in 0..width {
            let cell = Cell::new(x, y);
            let structure = env.is_some_and(|b| b.is_structure(cell));
            let visible = env.is_none_or(|b| b.visible_cells.contains(&cell));
            let known = env.is_some_and(|b| b.known_cells.contains(&cell));
            let fill = if structure {
                theme::BORDER_CONTROL
            } else if view.public_view {
                "#263548"
            } else if visible {
                if (x + y) % 2 == 0 {
                    "#285860"
                } else {
                    "#234F57"
                }
            } else if known {
                "#2B384D"
            } else if (x + y) % 2 == 0 {
                "#101C29"
            } else {
                "#0E1925"
            };
            let mut tile = row()
                .size(size, size)
                .center()
                .fill(theme::hex(fill))
                .radius(if compact { 2. } else { 3. })
                .border(0.6, theme::hex(theme::BACKGROUND));
            if let Some(unit) = view.occupant(cell) {
                let accent = if unit.team == Team::P1 {
                    shell::mint()
                } else {
                    shell::gold()
                };
                tile = tile.child(
                    row()
                        .size(size * 0.82, size * 0.82)
                        .radius(size * 0.42)
                        .center()
                        .fill(theme::hex("#0A1B29"))
                        .border(1.1, accent)
                        .child(icon(unit.kind, unit.team, size * 0.68)),
                );
                if view.active_unit.as_ref() == Some(&unit.id) {
                    tile = tile.fill(theme::hex("#685332")).border(1.7, accent);
                }
            } else if structure {
                tile = tile.child(
                    row()
                        .size(size * 0.77, size * 0.77)
                        .center()
                        .radius(2.)
                        .border(1., theme::hex("#91A1B3"))
                        .fill(theme::hex("#536275"))
                        .child(
                            rune::el()
                                .size(size * 0.48, size * 0.48)
                                .border(1., theme::hex("#67798C")),
                        ),
                );
            } else if let Some(contact) =
                env.and_then(|b| b.last_seen.iter().find(|c| c.cell == cell && !visible))
            {
                tile = tile.child(
                    row()
                        .size(size * 0.82, size * 0.82)
                        .radius(size * 0.41)
                        .center()
                        .border(1., shell::gold().alpha(0.55))
                        .opacity(0.52)
                        .child(icon(contact.kind, contact.team, size * 0.64)),
                );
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
                tile = tile.border(1.1, shell::mint()).child(
                    text("◆")
                        .font(axis_labels)
                        .color(shell::mint())
                        .a11y_hidden(),
                );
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
    grid.child(
        rune::el()
            .absolute(axis - 1., axis_height - 1.)
            .size(extent + 2., extent + 2.)
            .border(1., shell::gold().alpha(0.68))
            .inert()
            .a11y_hidden(),
    )
    .children(
        [
            (axis - 1., axis_height - 1.),
            (axis + extent + 1., axis_height - 1.),
            (axis - 1., axis_height + extent + 1.),
            (axis + extent + 1., axis_height + extent + 1.),
        ]
        .map(|(x, y)| {
            let corner = if compact { 4. } else { 7. };
            row()
                .absolute(x - corner * 0.5, y - corner * 0.5)
                .size(corner, corner)
                .center()
                .child(
                    text("◆")
                        .font(rune::TextStyle {
                            size: corner + 2.,
                            ..axis_labels
                        })
                        .color(shell::gold()),
                )
                .inert()
                .a11y_hidden()
        }),
    )
}

fn actions(state: &State, position: &Position, view: &SessionView, compact: bool) -> El {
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
    let mut bar = row().flex_wrap().gap(8.);
    let mut enabled = Vec::new();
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
        enabled.push(kind);
        let name = action_name(kind);
        let label = format!("{name} · {cost} AP");
        let id = view.session.clone();
        bar = bar.child(
            activate(
                control_box(&label, if compact { 38. } else { 42. }),
                kind.title(),
                &label,
                move |s, tx| {
                    if s.confirm && kind.spends_ap() {
                        s.pending = Some(command.clone());
                        tx.focus("confirm", true);
                        Ok(())
                    } else {
                        tx.focus("board", true);
                        s.submit(&id, revision, Input::Play(command.clone()))
                    }
                },
            )
            .grow(1.),
        );
    }
    let unavailable_kinds: &[ActionKind] = match unit.kind {
        UnitKind::Knight => &[ActionKind::Move, ActionKind::Attack],
        UnitKind::Bomber => &[
            ActionKind::Move,
            ActionKind::PlantBomb,
            ActionKind::ThrowBomb,
        ],
        UnitKind::Banner if unit.field.as_ref().is_some_and(|field| field.active) => {
            &[ActionKind::Move, ActionKind::FieldOff]
        }
        UnitKind::Banner => &[ActionKind::Move, ActionKind::FieldOn],
    };
    for kind in unavailable_kinds
        .iter()
        .filter(|kind| !enabled.contains(kind))
    {
        bar = bar
            .child(disabled_control(action_name(*kind), if compact { 38. } else { 42. }).grow(1.));
    }
    let hint = state.selected.map_or_else(
        || {
            if compact {
                "Choose a legal tile."
            } else {
                "Select a cyan square to enable Move."
            }
            .to_owned()
        },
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
    let group = if compact {
        col().gap(8.)
    } else {
        col()
            .padding(12.)
            .gap(8.)
            .radius(14.)
            .fill(theme::hex("#0E1D28"))
            .border(1., theme::hex("#283F4C"))
            .child(
                row()
                    .center_y()
                    .gap(8.)
                    .child(label("Actions", 15., 715.))
                    .child(rune::el().grow(1.))
                    .child(
                        label("Select a legal tile", 12., 460.)
                            .color(theme::hex(theme::TEXT_SECONDARY)),
                    ),
            )
    };
    group
        .child(bar)
        .child(
            label(hint, if compact { 12. } else { 13. }, 450.)
                .color(theme::hex(theme::TEXT_SECONDARY))
                .wrap(),
        )
        .children(unavailable)
}

fn action_name(kind: ActionKind) -> &'static str {
    if kind == ActionKind::Attack {
        "Strike"
    } else {
        kind.title()
    }
}

fn control_box(name: &str, height: f32) -> El {
    row()
        .h(height)
        .px(8.)
        .center()
        .radius(9.)
        .fill(theme::hex("#1A2D3C"))
        .border(1., theme::hex("#283F4E"))
        .hover(theme::hex("#263E4F"))
        .press(theme::hex("#152633"))
        .child(label(name, 14., 710.).a11y_hidden())
}

fn disabled_control(name: &str, height: f32) -> El {
    control_box(name, height)
        .role("button")
        .label(name)
        .disabled(true)
        .opacity(0.57)
}

fn timeline(position: &Position, compact: bool) -> El {
    let revision = position.frame.state.revision;
    let head = position.summary.head;
    let height = if compact { 32. } else { 51. };
    let mut nav = row().gap(if compact { 5. } else { 9. }).flex_wrap();
    for (label, to) in [
        ("First", Some(1)),
        ("Previous", position.previous),
        ("Next", position.next),
        ("Latest", Some(head)),
    ] {
        if let Some(to) = to.filter(|to| *to != revision && *to > 0 && *to <= head) {
            let id = position.summary.id.clone();
            nav = nav.child(
                activate(control_box(label, height), label, label, move |s, _| {
                    s.show(&id, Some(to), true)
                })
                .grow(1.),
            );
        } else if label != "Next" {
            nav = nav.child(disabled_control(label, height).grow(1.));
        }
    }
    let gap = position.previous.unwrap_or(0).saturating_add(1) < revision
        || position.next.unwrap_or(head) > revision.saturating_add(1);
    let segments = head.clamp(1, 12);
    let active = revision
        .saturating_mul(segments)
        .div_ceil(head.max(1))
        .saturating_sub(1);
    col()
        .gap(if compact { 6. } else { 10. })
        .child(rune::el().h(1.).fill(theme::divider()))
        .child(label(
            format!("Replay · {revision} / {head}"),
            if compact { 13. } else { 17. },
            720.,
        ))
        .child(
            row()
                .h(7.)
                .gap(if compact { 4. } else { 7. })
                .a11y_hidden()
                .children((0..segments).map(|segment| {
                    rune::el()
                        .h_full()
                        .grow(1.)
                        .radius(3.)
                        .fill(if segment == active {
                            shell::gold()
                        } else if segment < active {
                            theme::hex("#4C6977")
                        } else {
                            theme::hex("#2B3C4D")
                        })
                })),
        )
        .child(nav.mt(if compact { 0. } else { 19. }))
        .children(gap.then(|| note("Recording gap · missing moves skipped")))
}

fn perspectives(state: &State, position: &Position, view: &SessionView, compact: bool) -> El {
    let mut choices = col().gap(if compact { 5. } else { 7. }).child(
        activate(
            control_box("Public", if compact { 28. } else { 40. }),
            "public",
            "Public",
            |s, _| {
                s.observer = None;
                s.explain = false;
                Ok(())
            },
        )
        .checked(state.observer.is_none()),
    );
    for (index, order) in view.order.iter().enumerate() {
        if position.summary.perspectives & (1 << index) == 0 {
            continue;
        }
        let mut team = row().gap(if compact { 4. } else { 7. }).flex_wrap();
        for id in order {
            let id_copy = id.clone();
            let selected = state.observer.as_ref() == Some(id);
            let symbol = view
                .units
                .iter()
                .find(|unit| &unit.id == id)
                .map(|unit| icon(unit.kind, unit.team, 15.).a11y_hidden());
            team = team.child(
                activate(
                    row()
                        .center_y()
                        .px(if compact { 3. } else { 9. })
                        .gap(4.)
                        .h(if compact { 27. } else { 33. })
                        .radius(8.)
                        .fill(theme::hex(if selected { "#253D4C" } else { "#152735" }))
                        .border(1., theme::hex("#263E4C"))
                        .hover(theme::hex("#203846"))
                        .children((!compact).then_some(symbol).flatten())
                        .child(label(id, if compact { 11. } else { 13. }, 710.).a11y_hidden()),
                    id,
                    id,
                    move |s, _| {
                        s.observer = Some(id_copy.clone());
                        s.explain = false;
                        Ok(())
                    },
                )
                .checked(selected)
                .grow(1.),
            );
        }
        choices = choices.child(team);
    }
    col()
        .gap(if compact { 6. } else { 10. })
        .child(eyebrow("PLAYBACK"))
        .child(heading("Perspective", if compact { 20. } else { 23. }))
        .child(choices)
        .child(
            rune::el()
                .h(1.)
                .fill(theme::divider())
                .mt(if compact { 0. } else { 8. }),
        )
}

fn turn_details(
    state: &State,
    position: &Position,
    view: &SessionView,
    events: Vec<EventRecord>,
    receipt: Option<String>,
) -> El {
    let mut narration = if view.outcome.is_some() {
        col()
            .padding(15.)
            .gap(6.)
            .radius(12.)
            .fill(theme::hex("#0B1723"))
            .border(1., theme::hex("#253F4D"))
    } else {
        col().gap(8.)
    };
    narration = narration.child(title("Narration"));
    for event in events.iter().rev().take(6).rev() {
        let color = if matches!(event.kind, EventKind::TurnStarted { .. }) {
            shell::mint()
        } else {
            shell::gold()
        };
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
        narration = narration.child(
            row()
                .center_y()
                .gap(9.)
                .children(
                    (view.outcome.is_none() && state.screen == Screen::Live)
                        .then(|| rune::el().size(6., 6.).radius(3.).fill(color).a11y_hidden()),
                )
                .child(note(text).min_w(0.)),
        );
    }
    if events.is_empty() {
        narration = narration.child(note("No recorded events in this view."));
    }
    let mut side = col().gap(11.).child(narration).child(
        activate(
            control_box("Why this move?", 40.).child(
                row().absolute(11., 0.).h_full().center_y().child(
                    rune::icon(&classic_icons::SPARKLE, 21.)
                        .color(theme::hex(theme::TEXT_PRIMARY))
                        .a11y_hidden(),
                ),
            ),
            "why",
            "Why this move?",
            |s, _| {
                s.explain = !s.explain;
                Ok(())
            },
        )
        .expanded(state.explain),
    );
    if state.explain {
        side = side.child(note(receipt.unwrap_or_else(|| {
            "No decision receipt available for this perspective.".into()
        })));
    }
    side = side.child(title("Recorded turns").mt(4.));
    if position.turns.is_empty() {
        return side.child(note("No completed turns yet."));
    }
    let mut turns = controls();
    for &(turn, revision) in position.turns.iter().rev() {
        let id = view.session.clone();
        let current = view.outcome.is_some() && turn == view.turn;
        let name = turn.to_string();
        let button = control_box(&name, 34.).w(38.);
        let button = if current {
            button.fill(theme::hex("#604724")).border(1., shell::gold())
        } else {
            button
        };
        turns = turns.child(
            activate(button, &format!("turn-{turn}"), &name, move |s, _| {
                s.show(&id, Some(revision), true)?;
                if let Some(frame) = s.position.as_mut().map(|p| &mut p.frame) {
                    if let Some(closed) = frame.closed.take() {
                        frame.events.retain(|event| event.turn <= closed.turn);
                        frame.state = closed;
                    }
                }
                Ok(())
            })
            .checked(current),
        );
    }
    side.child(turns)
}
