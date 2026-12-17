//! The BBK session catalog and read-only replay timeline.
//!
//! Playback reads recorded end-of-turn snapshots and events only. It never computes
//! randomness, spends AP or runs Auto pilot. "Resume current game" opens the live head.

mod guide;
pub(crate) mod interpretation;
mod positions;

use fleetworks_contracts::bbk::AutopilotDecision;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::EventKind;
use fleetworks_contracts::bbk::Outcome;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::SessionSummary;
use fleetworks_contracts::bbk::SessionView;
use fleetworks_contracts::bbk::Team;
use fleetworks_contracts::bbk::TurnRecord;
use rune::Cx;
use rune::El;
use rune::Key;
use rune_kit::Kit;
use rune_kit::SegmentedControl;

use crate::accessibility::ViewPreferences;
use crate::app::Load;
use crate::app::Page;
use crate::app::State;
use crate::bbk::Timeline;
use crate::bbk::Viewer;
use crate::bbk_narration;
use crate::bbk_narration::DetailScope;
use crate::bbk_views;
use crate::icons;
use crate::material;
use crate::material::MetalFinish;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

/// Data collection trigger next to Actors.
pub(crate) const BBK_COLLECTION_TRIGGER: &str = "bbk-collection";

/// BBK avatar beside the Actors avatar on the Data landing.
pub(crate) fn collection_avatar(kit: &Kit) -> El {
    crate::data_catalog::avatar(BBK_COLLECTION_TRIGGER, "BBK", &icons::BBK, 86.0, kit).on_press_tx(
        |state: &mut State, tx| {
            state.open_bbk_data();
            tx.focus("bbk-data-back", tx.focus_visible());
        },
    )
}

fn team_name(team: Team) -> &'static str {
    match team {
        Team::P1 => "P1",
        Team::P2 => "P2",
    }
}

/// One line for a recorded event.
pub(crate) fn event_text(kind: &EventKind) -> String {
    match kind {
        EventKind::SessionCreated { first_team, .. } => {
            format!("{} drawn to go first", team_name(*first_team))
        }
        EventKind::TurnStarted {
            unit,
            ap,
            frightened,
        } => format!(
            "{unit} starts with {ap} AP{}",
            if *frightened { " (frightened)" } else { "" }
        ),
        EventKind::Action {
            unit,
            action,
            ap_cost,
            ap_left,
            source,
            ..
        } => format!(
            "{unit}: {} ({ap_cost} AP, {ap_left} left) · {}",
            action.title(),
            source_text(*source)
        ),
        EventKind::Moved {
            unit,
            to,
            free_step,
            ..
        } => format!(
            "{unit} moves to {to}{}",
            if *free_step { " (free step)" } else { "" }
        ),
        EventKind::BombPlanted { unit, cell, .. } => format!("{unit} plants a bomb at {cell}"),
        EventKind::Explosion { cell, .. } => format!("Explosion at {cell}"),
        EventKind::GhostAttack {
            banner,
            ghost,
            target,
            ..
        } => format!("{banner} ghost {} hits {target}", ghost + 1),
        EventKind::GhostAcquired {
            banner,
            defeated,
            count,
            ..
        } => {
            format!("{banner} +1 ghost after {defeated} falls · {count} total")
        }
        EventKind::Damage {
            target,
            shield_loss,
            health_loss,
            health,
            ..
        } => format!("{target} loses {shield_loss} shield, {health_loss} HP ({health} HP left)"),
        EventKind::FrightenRoll {
            target, success, ..
        } => format!(
            "{target} {}",
            if *success {
                "is frightened for its next turn"
            } else {
                "resists fright"
            }
        ),
        EventKind::FieldChanged { unit, active } => {
            format!("{unit} field {}", if *active { "on" } else { "off" })
        }
        EventKind::ShieldRecovered { unit, shield } => format!("{unit} shield {shield}"),
        EventKind::FrightExpired { unit } => format!("{unit} is no longer frightened"),
        EventKind::UnitDefeated { unit } => format!("{unit} is defeated"),
        EventKind::TurnEnded { unit } => format!("{unit} ends its turn"),
        EventKind::GameOver { outcome } => outcome_text(*outcome),
        EventKind::SuddenDeath { field_radius } => {
            format!("Sudden death: Banner fields shrink to radius {field_radius}")
        }
        EventKind::Paused => "Paused".to_owned(),
        EventKind::Resumed { .. } => "Resumed".to_owned(),
        EventKind::ControllerChanged { unit, controller } => format!(
            "{unit} now {}",
            match controller {
                fleetworks_contracts::bbk::Controller::Manual => "manual",
                fleetworks_contracts::bbk::Controller::Autopilot => "on Auto pilot",
            }
        ),
    }
}

pub(crate) fn event_caption(kind: &EventKind, view: &SessionView, kit: &Kit) -> El {
    let (icon, unit, tone) = match kind {
        EventKind::Moved { unit, .. } => (&icons::ROUTE, Some(unit), StatusTone::Accent),
        EventKind::Action { unit, .. } => (&icons::BOLT, Some(unit), StatusTone::Accent),
        EventKind::BombPlanted { unit, .. } => (&icons::BOMB, Some(unit), StatusTone::Warn),
        EventKind::Explosion { .. } => (&icons::BOMB, None, StatusTone::Err),
        EventKind::GhostAttack { banner, .. } => (&icons::GHOST, Some(banner), StatusTone::Violet),
        EventKind::GhostAcquired { banner, .. } => {
            (&icons::GHOST_PLUS, Some(banner), StatusTone::Ok)
        }
        EventKind::Damage { target, .. } => (&icons::HEART, Some(target), StatusTone::Err),
        EventKind::FrightenRoll { target, .. } => (&icons::ALERT, Some(target), StatusTone::Warn),
        EventKind::FieldChanged { unit, active } => (
            if *active {
                &icons::FIELD_ACTIVE
            } else {
                &icons::FIELD
            },
            Some(unit),
            StatusTone::Violet,
        ),
        EventKind::ShieldRecovered { unit, .. } => {
            (&icons::SHIELD_CHECK, Some(unit), StatusTone::Info)
        }
        EventKind::UnitDefeated { unit } => (&icons::SKULL, Some(unit), StatusTone::Err),
        EventKind::FrightExpired { unit }
        | EventKind::TurnEnded { unit }
        | EventKind::TurnStarted { unit, .. } => (&icons::CHECK, Some(unit), StatusTone::Ok),
        _ => (&icons::JOBS, None, StatusTone::Neutral),
    };
    rune::row()
        .center_y()
        .gap(5.0)
        .w_full()
        .min_w(0.0)
        .child(rune::icon(icon, 13.0).color(tone.fg()).a11y_hidden())
        .children(
            unit.and_then(|id| view.unit(id))
                .map(|unit| bbk_views::class_avatar(unit.kind, unit.team, 19.0, false)),
        )
        .child(quiet(event_text(kind), kit).min_w(0.0).wrap())
}

fn source_text(source: DecisionSource) -> &'static str {
    match source {
        DecisionSource::Manual => "Manual",
        DecisionSource::Autopilot => "Auto pilot",
        DecisionSource::Fallback => "Planner fallback",
        DecisionSource::Engine => "Engine",
    }
}

fn turn_source(turn: &TurnRecord) -> &'static str {
    // The snapshot's source belongs to the closing action. Earlier actions
    // can have used a different producer before a replan.
    if is_autopilot(turn.source)
        && turn.events.iter().any(|event| {
            matches!(&event.kind, EventKind::Action { source, .. }
                if is_autopilot(*source) && *source != turn.source)
        })
    {
        "Auto pilot · Planner fallback used"
    } else {
        source_text(turn.source)
    }
}

fn is_autopilot(source: DecisionSource) -> bool {
    matches!(source, DecisionSource::Autopilot | DecisionSource::Fallback)
}

/// An expandable input/output row for one recorded Auto pilot decision.
fn decision_row(
    decision: &AutopilotDecision,
    scope: &DetailScope<'_>,
    expanded: Option<u64>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    if decision.policy.is_some() && !decision.hidden {
        return scope.policy(decision);
    }
    let revision = decision.revision;
    let open = expanded == Some(revision);
    let key = format!("bbk-decision-{revision}");
    let mut row = rune::col().w_full().min_w(0.0).gap(4.0).pl(16.0).child(
        bbk_views::autopilot_toggle(
            key.clone(),
            bbk_views::decision_summary(decision),
            open,
            kit,
        )
        .on_press(move |state: &mut State| {
            if let Some(timeline) = state.bbk.timeline.as_mut() {
                timeline.expanded = if open { None } else { Some(revision) };
            }
        }),
    );
    if open {
        row = row.child(bbk_views::autopilot_detail(
            decision,
            &key,
            preferences,
            kit,
        ));
    }
    row
}

fn outcome_text(outcome: Outcome) -> String {
    match outcome {
        Outcome::Winner { team } => format!("{} wins", team_name(team)),
        Outcome::Draw => "Draw".to_owned(),
    }
}

fn status_text(summary: &SessionSummary) -> String {
    match (summary.status, summary.outcome) {
        (_, Some(outcome)) => outcome_text(outcome),
        (SessionStatus::Paused, None) => "Paused".to_owned(),
        (SessionStatus::Finished, None) => "Finished".to_owned(),
        (SessionStatus::Active, None) => "In progress".to_owned(),
    }
}

fn back(label: &str, key: &str, kit: &Kit, preferences: ViewPreferences) -> El {
    ActionButton::new(label)
        .key(key)
        .icon(&icons::CHEVRON_LEFT)
        .finish(MetalFinish::Gunmetal)
        .on_press_tx(move |state: &mut State, tx| {
            state.close_bbk_data();
            state.restore_data_catalog(
                Some(&crate::data_catalog::CatalogOpener::Dataset(
                    fleetworks_contracts::analysis::DatasetKey::Bbk { session_id: None },
                )),
                tx,
            );
        })
        .build(kit, preferences, None)
}

/// Data → BBK view: the sessions list, or one session's timeline.
pub(crate) fn view(state: &State, cx: &mut Cx<State>, kit: &Kit) -> El {
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    if !state.apps_supported() {
        return crate::views::scroll(
            rune::col()
                .gap(8.0)
                .children(
                    (state.page != Page::Bbk)
                        .then(|| back("Back to Studio", "bbk-data-back", kit, preferences)),
                )
                .child(
                    line(
                        "BBK needs access to a registered Embedded workstation.",
                        kit,
                    )
                    .key("bbk-data-unavailable")
                    .role("alert"),
                ),
            "bbk-data-scroll",
        );
    }
    if state.bbk.lab.open {
        return crate::bbk::lab::view(
            state,
            kit,
            preferences,
            cx.layout_size("page-content").unwrap_or([640.0, 480.0])[0],
        );
    }
    let body = if state.bbk.timeline.is_some() {
        timeline(state, cx, preferences, kit)
    } else {
        sessions(
            state,
            preferences,
            kit,
            cx.layout_size("page-content").unwrap_or([640.0, 480.0])[0],
        )
    };
    crate::views::scroll(body, "bbk-data-scroll")
}

pub(crate) fn replay_steps(active: usize, kit: &Kit) -> El {
    crate::guided::steps(
        &["Sessions", "Replay", "Decisions", "Laboratory"],
        active,
        kit,
    )
}

fn sessions(state: &State, preferences: ViewPreferences, kit: &Kit, width: f32) -> El {
    let destination = state.page == Page::Bbk;
    let mut body = rune::col()
        .key("bbk-sessions")
        .w_full()
        .gap(10.0)
        .child(
            rune::row()
                .gap(12.0)
                .center_y()
                .flex_wrap()
                .children(
                    (!destination)
                        .then(|| back("Back to Studio", "bbk-data-back", kit, preferences)),
                )
                .w_full()
                .child(
                    heading(if destination { "BBK" } else { "BBK Studio" }, kit)
                        .key("bbk-destination-heading")
                        .role("heading")
                        .focusable(true)
                        .focus_ring(2.0, 2.0, kit.c.border_focus),
                )
                .child(rune::spacer())
                .child(crate::bbk::lab::open_button(kit, preferences))
                .children(state.analysis_supported().then(|| {
                    crate::analysis_views::source_analyze(
                        fleetworks_contracts::analysis::DatasetKey::Bbk { session_id: None },
                        "analysis-bbk-collection",
                        preferences,
                        kit,
                    )
                })),
        )
        .children(destination.then(|| bbk_views::classic_actions(state, preferences, kit)))
        .children((!destination).then(|| replay_steps(0, kit)));
    match &state.bbk.sessions {
        Load::Idle | Load::Pending | Load::Loading => {
            body = body.child(quiet("Loading games…", kit).key("bbk-sessions-loading"));
        }
        Load::Failed(error) => {
            body = body
                .child(
                    line(error.clone(), kit)
                        .key("bbk-sessions-error")
                        .role("alert"),
                )
                .child(
                    ActionButton::new("Retry")
                        .key("bbk-sessions-retry")
                        .icon(&icons::REFRESH)
                        .on_press(|state: &mut State| state.open_bbk_data())
                        .build(kit, preferences, None),
                );
        }
        Load::Ready(rows) if rows.is_empty() => {
            body = body.child(
                quiet(
                    "No games yet. Start a new Classic game to create a replay.",
                    kit,
                )
                .key("bbk-sessions-empty"),
            );
        }
        Load::Ready(rows) => {
            if state.bbk.guide.open {
                return guide::sessions(state, rows, width, kit);
            }
            body = body.child(crate::guided::review::Surface::Bbk.enter(kit));
            body = body
                .child(heading(format!("Sessions · {} loaded", rows.len()), kit).role("heading"));
            let mut list = rune::col()
                .role("list")
                .label("BBK games")
                .w_full()
                .gap(6.0);
            for row in rows {
                let summary = row.clone();
                let autopilot = if row.autopilot_units > 0 {
                    format!(" · {} on Auto pilot", row.autopilot_units)
                } else {
                    String::new()
                };
                let date = chrono::DateTime::parse_from_rfc3339(&row.created_at)
                    .map(|date| crate::guided::local_time(date.timestamp_millis()))
                    .unwrap_or_else(|_| "Date unavailable".into());
                list = list.child(
                    rune::col()
                        .key(format!("bbk-session-{}", row.session))
                        .role("button")
                        .label(format!("{}, {}", row.name, status_text(row)))
                        .focusable(true)
                        .focus_ring(2.0, 2.0, kit.c.border_focus)
                        .w_full()
                        .padding(10.0)
                        .gap(2.0)
                        .radius(8.0)
                        .hover(kit.c.layer_02)
                        .child(heading(row.name.clone(), kit).a11y_hidden())
                        .child(
                            quiet(
                                format!(
                                    "{date} · {} · {} turns{autopilot}",
                                    status_text(row),
                                    row.turns
                                ),
                                kit,
                            )
                            .a11y_hidden(),
                        )
                        .on_press_tx(move |state: &mut State, tx| {
                            state.bbk_open_timeline(&summary);
                            tx.focus("bbk-replay-back-to-apps", tx.focus_visible());
                        }),
                );
            }
            body = body.child(list);
            if state.bbk.sessions_cursor.is_some() {
                body = body.child(
                    ActionButton::new("Load more")
                        .key("bbk-sessions-more")
                        .on_press(|state: &mut State| state.bbk_load_sessions())
                        .build(kit, preferences, None),
                );
            }
        }
    }
    body
}

fn jump_picker(timeline: &Timeline, compact: bool, preferences: ViewPreferences, kit: &Kit) -> El {
    let button = |index: usize, number: u32, saved: bool| {
        let suffix = if saved { "saved-" } else { "" };
        ActionButton::new(format!("Turn {number}"))
            .key(format!("bbk-jump-{suffix}{number}"))
            .on_press_tx(move |state: &mut State, tx| {
                if let Some(timeline) = &mut state.bbk.timeline {
                    timeline.select_turn(index);
                    if compact && !timeline.details_only {
                        tx.scroll_key_to("bbk-replay-header", 20.0);
                        tx.focus("bbk-timeline-play", tx.focus_visible());
                    } else {
                        tx.focus("bbk-jump", tx.focus_visible());
                    }
                }
            })
            .build(kit, preferences, None)
    };
    let mut saved = rune::row().center_y().gap(6.0).flex_wrap();
    let mut all = rune::row().gap(6.0).flex_wrap();
    for (index, turn) in timeline.turns.iter().enumerate() {
        if timeline.saved_turns.contains(&turn.turn) {
            saved = saved.child(button(index, turn.turn, true));
        }
        all = all.child(button(index, turn.turn, false));
    }
    material::glass_panel(
        rune::col()
            .key("bbk-jump-list")
            .w_full()
            .gap(6.0)
            .padding(10.0)
            .radius(10.0)
            .child(heading("Saved in this replay view", kit))
            .child(if timeline.saved_turns.is_empty() {
                quiet("Use Save place to bookmark a turn.", kit)
            } else {
                saved
            })
            .child(heading("Recorded turns", kit))
            .child(
                rune::col()
                    .w_full()
                    .max_h(150.0)
                    .scroll(rune::ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(all),
            ),
        preferences,
    )
}

#[derive(Clone)]
struct ReplayTick {
    session: String,
    viewer: Viewer,
    turn: u32,
}

impl ReplayTick {
    fn select(&self, state: &mut State, offset: isize) -> Option<u32> {
        if !state.bbk_canvas_focused() || state.bbk_timeline_viewer() != self.viewer {
            return None;
        }
        let timeline = state.bbk.timeline.as_mut()?;
        if timeline.session != self.session {
            return None;
        }
        let index = timeline
            .turns
            .iter()
            .position(|turn| turn.turn == self.turn)?;
        let target = index
            .saturating_add_signed(offset)
            .min(timeline.turns.len() - 1);
        let turn = timeline.turns[target].turn;
        timeline.select_turn(target);
        Some(turn)
    }
}

fn timeline(state: &State, cx: &Cx<State>, preferences: ViewPreferences, kit: &Kit) -> El {
    let Some(timeline) = state.bbk.timeline.as_ref() else {
        return rune::col();
    };
    let [width, height] = cx.layout_size("page-content").unwrap_or([1000.0, 700.0]);
    let compact = width < 760.0;
    let viewer = state.bbk_timeline_viewer();
    let labels = Viewer::labels(viewer == Viewer::Public || state.bbk_public_view_supported());
    let actions = |row: El| {
        row.children(timeline.current().map(|turn| {
            let number = turn.turn;
            ActionButton::new(if timeline.saved_turns.contains(&number) {
                "Remove bookmark"
            } else {
                "Save place"
            })
            .key("bbk-save-place")
            .on_press(move |state: &mut State| {
                if let Some(timeline) = &mut state.bbk.timeline {
                    timeline.playing = false;
                    if timeline.saved_turns.contains(&number) {
                        timeline.saved_turns.retain(|turn| *turn != number);
                    } else {
                        timeline.saved_turns.push(number);
                    }
                }
            })
            .build(kit, preferences, None)
        }))
        .children(timeline.current().map(|_| {
            ActionButton::new(if timeline.jumping {
                "Close turns"
            } else {
                "Jump to turn"
            })
            .key("bbk-jump")
            .on_press_tx(move |state: &mut State, tx| {
                if let Some(timeline) = &mut state.bbk.timeline {
                    timeline.playing = false;
                    timeline.jumping = !timeline.jumping;
                    if timeline.jumping {
                        tx.scroll_key_to("bbk-jump", 8.0);
                    }
                }
            })
            .build(kit, preferences, None)
        }))
        .child(crate::bbk::lab::open_button(kit, preferences))
        .children(timeline.can_resume().then(|| {
            ActionButton::new("Resume current game")
                .key("bbk-timeline-resume")
                .finish(MetalFinish::Fractured)
                .on_press_tx(|state: &mut State, tx| state.bbk_resume_from_timeline(tx))
                .build(kit, preferences, None)
        }))
        .children(state.analysis_supported().then(|| {
            crate::analysis_views::source_analyze(
                fleetworks_contracts::analysis::DatasetKey::Bbk {
                    session_id: Some(timeline.session.clone()),
                },
                "analysis-bbk-session",
                preferences,
                kit,
            )
        }))
    };
    let back_to_apps = ActionButton::new("Back to BBK")
        .key("bbk-replay-back-to-apps")
        .icon(&icons::CHEVRON_LEFT)
        .on_press_tx(State::bbk_replay_back_to_apps)
        .build(kit, preferences, None);
    let row = rune::row().w_full().gap(8.0).center_y();
    let header = if compact {
        row.key("bbk-replay-header")
            .items_start()
            .child(back_to_apps)
            .child(
                rune::col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(heading("BBK Studio", kit).role("heading"))
                    .child(
                        line(timeline.name.clone(), kit)
                            .key("bbk-timeline-name")
                            .max_w((width - 230.0).max(160.0))
                            .wrap_anywhere(),
                    ),
            )
    } else {
        row.key("bbk-replay-header")
            .gap(12.0)
            .flex_wrap()
            .child(back_to_apps)
            .child(
                heading(timeline.name.clone(), kit)
                    .key("bbk-timeline-name")
                    .role("heading")
                    .max_w((width - 40.0).max(0.0))
                    .wrap_anywhere(),
            )
            .child(rune::spacer())
    };
    let replay_actions = actions(
        rune::row()
            .key("bbk-replay-actions")
            .w_full()
            .center_y()
            .gap(6.0)
            .flex_wrap(),
    );
    let can_guide = timeline.current().is_some()
        && state.bbk.timeline_error.is_none()
        && timeline.unavailable_turn.is_none();
    let tools = rune::row()
        .key("bbk-replay-view-tools")
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .children((!compact).then(|| heading("BBK Studio", kit).role("heading")))
        .children((!compact).then(rune::spacer))
        .child(
            SegmentedControl::new(labels, Some(viewer.index()))
                .label("Timeline perspective")
                .fit()
                .on_pick(|state: &mut State, index, _| {
                    state.bbk_set_timeline_viewer(Viewer::from_index(index))
                })
                .build(kit),
        )
        .children(
            (compact && timeline.current().is_some() && !timeline.board_focused).then(|| {
                ActionButton::new(if timeline.details_only {
                    "Back to board"
                } else {
                    "Why this move?"
                })
                .key("bbk-replay-details")
                .on_press_tx(|state: &mut State, tx| {
                    if let Some(timeline) = &mut state.bbk.timeline {
                        timeline.details_only = !timeline.details_only;
                        timeline.playing = false;
                        tx.scroll_key_to("bbk-replay-header", 20.0);
                        let target = if timeline.details_only {
                            "bbk-replay-details"
                        } else {
                            "bbk-timeline-play"
                        };
                        tx.focus(target, tx.focus_visible());
                    }
                })
                .build(kit, preferences, None)
            }),
        )
        .children(timeline.current().map(|_| {
            ActionButton::new(if timeline.board_focused {
                "Show turn details"
            } else {
                "Focus board"
            })
            .key("bbk-replay-focus")
            .on_press_tx(move |state: &mut State, tx| {
                if let Some(timeline) = &mut state.bbk.timeline {
                    timeline.board_focused = !timeline.board_focused;
                    timeline.details_only = false;
                    if compact {
                        tx.scroll_key_to("bbk-replay-header", 20.0);
                        let target = if timeline.board_focused {
                            "bbk-replay-focus"
                        } else {
                            "bbk-timeline-play"
                        };
                        tx.focus(target, tx.focus_visible());
                    }
                }
            })
            .build(kit, preferences, None)
        }));
    // Compact playback needs the whole first viewport for the board and clock.
    // Its tools follow the board, while wide replay keeps the same tools above it.
    let tools = tools.children(can_guide.then(|| crate::guided::review::Surface::Bbk.enter(kit)));
    let tools_before_board =
        !compact || timeline.details_only || timeline.board_focused || timeline.current().is_none();
    let (top_tools, footer_tools) = if tools_before_board {
        (Some(tools), None)
    } else {
        (None, Some(tools))
    };
    let footer_jump = timeline
        .jumping
        .then(|| jump_picker(timeline, compact, preferences, kit));
    let reviewing = timeline.details_only
        || timeline.preview_route.is_some()
        || timeline.decision_revision.is_some();
    let step = 1 + usize::from(reviewing);
    let show_steps = !compact && !timeline.board_focused;
    let mut body = rune::col()
        .key("bbk-timeline")
        .w_full()
        .gap(if compact { 8.0 } else { 12.0 })
        .child(header)
        .children(show_steps.then(|| replay_steps(step, kit)))
        .children(top_tools)
        .children(timeline.unavailable_turn.map(|turn| {
            quiet(format!("Turn {turn} is unavailable in this view."), kit)
                .key("bbk-timeline-turn-unavailable")
                .role("status")
        }));
    if state.bbk.timeline_error.is_some() {
        let after_turn = timeline.next_after_turn;
        body = body.child(
            rune::row()
                .center_y()
                .gap(8.0)
                .flex_wrap()
                .child(
                    line("Couldn’t load the recorded turns.", kit)
                        .key("bbk-timeline-error")
                        .role("alert"),
                )
                .child(
                    ActionButton::new("Retry")
                        .key("bbk-timeline-retry")
                        .icon(&icons::REFRESH)
                        .on_press(move |state: &mut State| state.bbk_load_history(after_turn))
                        .build(kit, preferences, None),
                ),
        );
        if timeline.current().is_none() {
            return body.child(replay_actions);
        }
    }
    let (Some(chapter), Some(frame)) = (timeline.chapter(), timeline.frame()) else {
        let notice = if state.bbk.loading_history() {
            body.child(quiet("Loading recorded turns…", kit).key("bbk-timeline-loading"))
        } else {
            body.child(quiet("No recorded turns in this view. Choose a different perspective or return to games.", kit)
                .key("bbk-timeline-empty"))
        };
        return notice.child(replay_actions);
    };
    let turn = chapter.selected;
    if can_guide && state.bbk.guide.open {
        if let Some(guide) = guide::replay(state, timeline, turn, width, preferences, kit) {
            return guide;
        }
    }
    let review = interpretation::Review::new(turn, timeline);
    let preview = review.preview();
    let mut projected = preview.map(|(view, _, _)| view.clone());
    if let Some(view) = &mut projected {
        if !timeline.is_finished() {
            crate::bbk::hide_archived_opponent_bombs(view);
        }
    }
    let board_frame = projected.as_ref().unwrap_or(&frame);
    let unit_observed = frame.environment.is_some();
    let board_size = f32::from(crate::bbk::rules_of(&frame).board_size);
    let docked = width >= 760.0 && !timeline.board_focused;
    let available = (width - 40.0).max(0.0);
    let compact_sidecar = !docked && !timeline.board_focused && available >= 420.0;
    let sidecar_width = if docked {
        (available * 0.32).clamp(270.0, 350.0)
    } else {
        (available * 0.36).clamp(156.0, 195.0)
    };
    let board_room = if docked || compact_sidecar {
        available - sidecar_width - 12.0
    } else {
        available
    };
    let size = ((board_room - 2.0).min(height - 180.0) / board_size).clamp(15.0, 34.0);
    let recorded_board = preview.is_none() && timeline.event.is_none();
    let trail = recorded_board
        .then(|| positions::Trail::read(timeline, turn))
        .flatten();
    let previous_positions = trail
        .as_ref()
        .map(positions::Trail::previous_cells)
        .unwrap_or_default();
    let scope = DetailScope::timeline(
        state,
        &frame,
        turn.turn,
        timeline.is_finished(),
        preferences,
        kit,
    );
    let board = bbk_views::board(
        "bbk-replay-board",
        board_frame,
        bbk_views::Overlay {
            plan: preview.map(|(_, commands, _)| commands),
            alternative: preview.is_some_and(|(_, _, alternative)| alternative),
            reduced_motion: preferences.reduced_motion,
            previous_positions: &previous_positions,
            selected_position: trail.as_ref().and_then(positions::Trail::current_cell),
            ..bbk_views::Overlay::default()
        },
        size,
        kit,
    );
    let label = match (&turn.unit, turn.turn) {
        (_, 0) => "Turn 0 · deployed board".to_owned(),
        (Some(unit), number) => {
            let source = turn_source(turn);
            format!("Turn {number} · {unit} · {source}")
        }
        (None, number) => format!("Turn {number}"),
    };
    let label = match timeline.event {
        Some(event) => format!("{label} · event {} of {}", event + 1, turn.events.len()),
        None => label,
    };
    let label = match preview {
        Some((observation, _, alternative)) => {
            let mode = if alternative {
                "Unplayed alternative"
            } else {
                "Chosen route"
            };
            format!(
                "Turn {} · {mode} · before decision r{}",
                turn.turn, observation.revision
            )
        }
        None => label,
    };
    let last = timeline.turns.len().saturating_sub(1);
    let controls = rune::row()
        .key("bbk-timeline-controls")
        .role("group")
        .label("Turn playback")
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .child(
            ActionButton::new(if docked { "Previous turn" } else { "Earlier" })
                .key("bbk-timeline-prev")
                .icon(&icons::CHEVRON_LEFT)
                .disabled(chapter.previous().is_none())
                .on_press(|state: &mut State| {
                    if let Some(timeline) = state.bbk.timeline.as_mut() {
                        timeline.step(-1);
                    }
                })
                .build(kit, preferences, None),
        )
        .child(
            ActionButton::new(if timeline.playing { "Pause" } else { "Play" })
                .key("bbk-timeline-play")
                .on_press(|state: &mut State| {
                    let now = state.clock;
                    if let Some(timeline) = state.bbk.timeline.as_mut() {
                        timeline.reset_preview();
                        timeline.playing = !timeline.playing;
                        timeline.next_step_at = now;
                    }
                })
                .build(kit, preferences, None),
        )
        .child(
            ActionButton::new(if docked { "Next turn" } else { "Later" })
                .key("bbk-timeline-next")
                .icon(&icons::CHEVRON_RIGHT)
                .disabled(chapter.next().is_none())
                .on_press(|state: &mut State| {
                    if let Some(timeline) = state.bbk.timeline.as_mut() {
                        timeline.step(1);
                    }
                })
                .build(kit, preferences, None),
        );
    let with_advanced_playback = |row: El| {
        row.child(
            ActionButton::new(format!("Speed {}×", timeline.speed))
                .key("bbk-timeline-speed")
                .on_press(|state: &mut State| {
                    if let Some(timeline) = state.bbk.timeline.as_mut() {
                        timeline.speed = if timeline.speed >= 4.0 {
                            1.0
                        } else {
                            timeline.speed * 2.0
                        };
                    }
                })
                .build(kit, preferences, None),
        )
        .children(
            (!unit_observed && !frame.public_view)
                .then(|| {
                    [
                        ("Previous event", "bbk-timeline-prev-event", -1),
                        ("Next event", "bbk-timeline-next-event", 1),
                    ]
                    .map(|(label, key, direction)| {
                        ActionButton::new(label)
                            .key(key)
                            .on_press(move |state: &mut State| {
                                if let Some(timeline) = state.bbk.timeline.as_mut() {
                                    timeline.step_event(direction);
                                }
                            })
                            .build(kit, preferences, None)
                    })
                })
                .into_iter()
                .flatten(),
        )
    };
    let (controls, advanced_playback) = if compact {
        (
            controls,
            Some(with_advanced_playback(
                rune::row().gap(6.0).center_y().flex_wrap(),
            )),
        )
    } else {
        (with_advanced_playback(controls), None)
    };
    // Keep nearby turns visible. Jump to turn and playback can traverse the entire archive.
    let visible_ticks = if compact { 5 } else { 9 };
    let start = timeline
        .selected
        .saturating_sub(visible_ticks / 2)
        .min(timeline.turns.len().saturating_sub(visible_ticks));
    let mut strip = rune::row()
        .gap(4.0)
        .flex_wrap()
        .key("bbk-turn-strip")
        .role("list")
        .label("Recorded turns")
        .child(
            rune::col()
                .gap(3.0)
                .child(quiet("Loaded turns", kit))
                .child(
                    crate::presentation::dots(chapter.index, chapter.count, kit)
                        .key("bbk-replay-progress"),
                ),
        );
    for (index, record) in timeline.turns.iter().enumerate().filter(|(index, _)| {
        *index == 0 || *index == last || (start..start + visible_ticks).contains(index)
    }) {
        let selected = index == timeline.selected;
        let actor = record.unit.as_deref().and_then(|id| record.end.unit(id));
        let who = actor.map_or_else(
            || record.unit.as_deref().unwrap_or("Start"),
            |unit| unit.kind.title(),
        );
        let origin = if record.turn == 0 {
            "Deployed"
        } else {
            turn_source(record)
        };
        let tick = ReplayTick {
            session: timeline.session.clone(),
            viewer,
            turn: record.turn,
        };
        let keyboard = tick.clone();
        strip = strip.child(
            rune::row()
                .key(format!("bbk-turn-{}", record.turn))
                .role("button")
                .label(format!("Turn {} · {who} · {origin}", record.turn))
                .focusable(true)
                .focus_selected(selected)
                .focus_ring(2.0, 2.0, kit.c.border_focus)
                .px(8.0)
                .py(3.0)
                .radius(6.0)
                .fill(if selected {
                    crate::theme::hex(crate::theme::SELECTION_SURFACE)
                } else {
                    kit.c.layer_01
                })
                .border(
                    1.0,
                    if selected {
                        crate::theme::hex(crate::theme::ACCENT)
                    } else {
                        kit.c.border_base
                    },
                )
                .child(
                    rune::row()
                        .gap(4.0)
                        .center_y()
                        .children(actor.map(|unit| {
                            bbk_views::class_avatar(unit.kind, unit.team, 17.0, selected)
                        }))
                        .child(
                            rune::text(record.turn.to_string())
                                .font(kit.ty.small)
                                .color(kit.c.text_base)
                                .a11y_hidden(),
                        ),
                )
                .on_press(move |state: &mut State| {
                    let _ = tick.select(state, 0);
                })
                .on_key(move |state: &mut State, event, tx| {
                    if event.mods != rune::Mods::default() {
                        return false;
                    }
                    let offset = match event.key {
                        Key::Left => -1,
                        Key::Right => 1,
                        Key::Enter => 0,
                        _ => return false,
                    };
                    if !tx.key_repeat() || offset != 0 {
                        if let Some(turn) = keyboard.select(state, offset) {
                            tx.focus(format!("bbk-turn-{turn}"), true);
                        }
                    }
                    true
                }),
        );
    }
    let (early_controls, late_controls) = if docked {
        (None, Some(controls))
    } else {
        (Some(controls), None)
    };
    let playback = rune::col()
        .key("bbk-replay-playback")
        .grow(1.0)
        .min_w(0.0)
        .gap(if compact { 5.0 } else { 8.0 })
        .child(
            rune::row()
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(
                    rune::text(label)
                        .key("bbk-timeline-label")
                        .role("status")
                        .font(kit.ty.body_medium)
                        .color(kit.c.text_base),
                )
                .children((timeline.at_end() && timeline.selected == last).then(|| {
                    ui_components::status_pill(
                        "Latest recorded turn",
                        None,
                        StatusTone::Neutral,
                        kit,
                    )
                    .key("bbk-timeline-end")
                })),
        )
        .children(early_controls)
        .children(bbk_views::environment_bar(board_frame, kit))
        .child(rune::row().w_full().center().child(board))
        .children(bbk_views::environment_legend(board_frame, kit))
        .children(late_controls)
        .child(material::glass_panel(
            strip.padding(5.0).radius(8.0),
            preferences,
        ))
        .children(advanced_playback);
    if timeline.board_focused {
        return body
            .child(playback)
            .child(replay_actions)
            .children(footer_jump);
    }
    let overview = positions::view(turn, trail.as_ref(), recorded_board, preferences, kit);
    let mut log = rune::col()
        .key("bbk-event-log")
        .role("log")
        .label("Action log")
        .w_full()
        .gap(3.0);
    // Each recorded decision gets its row right after the first Auto pilot action it caused.
    let mut decisions = turn
        .autopilot
        .iter()
        .filter(|decision| {
            if turn.end.public_view {
                return false;
            }
            if decision.hidden {
                return true;
            }
            if decision.team != turn.end.perspective {
                return false;
            }
            // Older disclosures have no saved observation.
            if decision
                .policy
                .as_ref()
                .is_none_or(|policy| policy.observation.is_none())
            {
                return true;
            }
            interpretation::authorized_observation(
                decision,
                &turn.end,
                turn.turn,
                turn.unit.as_deref().unwrap_or_default(),
            )
            .is_some()
        })
        .peekable();
    for (index, event) in turn.events.iter().enumerate() {
        let selected = timeline.event == Some(index);
        let indent = if event.parent.is_some() { 16.0 } else { 0.0 };
        let mut caused = Vec::new();
        if matches!(&event.kind, EventKind::Action { source, .. } if is_autopilot(*source)) {
            while let Some(decision) =
                decisions.next_if(|decision| decision.revision < event.revision)
            {
                caused.push(decision);
            }
        }
        log = log.child(
            scope
                .event(&format!("bbk-event-{}", event.seq), event)
                .pl(indent)
                .fill(if selected {
                    StatusTone::Accent.bg()
                } else {
                    rune::Color::TRANSPARENT
                }),
        );
        // Decisions issued before this action that have no row yet.
        for decision in caused {
            log = log.child(decision_row(
                decision,
                &scope,
                timeline.expanded,
                preferences,
                kit,
            ));
        }
    }
    for decision in decisions {
        log = log.child(decision_row(
            decision,
            &scope,
            timeline.expanded,
            preferences,
            kit,
        ));
    }
    if is_autopilot(turn.source) && turn.autopilot.is_empty() && turn.turn > 0 {
        log = log.child(
            quiet("Auto pilot input and output: not recorded.", kit)
                .key("bbk-autopilot-not-recorded"),
        );
    }
    if turn.events.is_empty() {
        let empty = if unit_observed {
            "No visible events in this turn."
        } else {
            "No events in this turn."
        };
        log = log.child(quiet(empty, kit));
    }
    let decision = material::glass_panel(
        rune::col()
            .key("bbk-replay-inspector")
            .role("region")
            .label("Turn details")
            .w_full()
            .min_w(0.0)
            .padding(10.0)
            .radius(10.0)
            .child(review.card(preferences, kit)),
        preferences,
    );
    // The decision preview can change the board. Anchor outcomes and events
    // to the recorded frame, never to a projected alternative.
    let evidence = crate::guided::evidence(
        rune::col()
            .key("bbk-turn-evidence")
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .child(heading("Recorded outcome", kit).role("heading"))
            .child(quiet(
                format!("Turn {} · {}", turn.turn, turn_source(turn)),
                kit,
            ))
            .children(preview.is_some().then(|| {
                quiet(
                    "These events belong to the saved turn. Alternative moves have no recorded outcome.",
                    kit,
                )
            }))
            .children(
                turn.unit
                    .as_deref()
                    .and_then(|unit| frame.unit(unit))
                    .map(|unit| bbk_narration::profile(&scope, unit, frame.autopilot.available)),
            )
            .child(log),
        kit,
    );
    if docked {
        let visual = rune::row()
            .w_full()
            .gap(12.0)
            .items_start()
            .child(playback)
            .child(
                rune::col()
                    .w(sidecar_width)
                    .gap(8.0)
                    .child(overview)
                    .child(decision),
            );
        return body
            .child(visual)
            .child(replay_actions)
            .children(footer_jump)
            .child(evidence);
    }
    if timeline.details_only {
        return body
            .child(replay_steps(step, kit))
            .child(decision)
            .child(evidence)
            .child(replay_actions)
            .children(footer_jump);
    }
    let body = if compact_sidecar {
        body.child(
            rune::row()
                .w_full()
                .gap(12.0)
                .items_start()
                .child(playback)
                .child(overview.w(sidecar_width)),
        )
    } else {
        body.child(playback).child(overview)
    };
    body.children(footer_tools)
        .child(replay_steps(step, kit))
        .child(decision)
        .child(evidence)
        .child(replay_actions)
        .children(footer_jump)
}
