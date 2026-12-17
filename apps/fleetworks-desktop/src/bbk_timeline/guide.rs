use super::*;
use crate::guided::review::{button, Item, Review, Surface};

pub(super) fn sessions(state: &State, rows: &[SessionSummary], width: f32, kit: &Kit) -> El {
    let items = rows
        .iter()
        .take(8)
        .map(|r| Item {
            id: r.session.clone(),
            name: r.name.clone(),
            value: r.turns as f64,
            display: r.turns.to_string(),
            note: format!("Recorded turns · {}", status_text(r)),
            source: format!(
                "{} · {} · {} turns · {} units started on Auto pilot",
                r.name, r.session, r.turns, r.autopilot_units
            ),
        })
        .collect::<Vec<_>>();
    let review = Review {
        surface: Surface::Bbk,
        selection: &state.bbk.guide,
        title: "BBK Studio",
        lens: "Saved sessions",
        stage: 0,
        question: "Choose a recorded game to inspect",
        instruction: "Compare up to eight saved games. Select a game to see its recorded turns.",
        unit: "Recorded turns",
        method: "Read the turn count retained for each saved session.",
        caveat: "Session length says little about decision quality.",
        rows: &items,
    };
    let selected = rows[review.index()].clone();
    let next = Surface::Bbk.advance("review-continue", "Turn replay   →", kit, move |s, tx| {
        s.bbk.guide = Default::default();
        s.bbk_open_timeline(&selected);
        s.bbk.guide.open = true;
        tx.focus("bbk-replay-back-to-apps", tx.focus_visible());
    });
    review.page(width - 40.0, kit, None, Some(next))
}

// Use the same projected turns as the replay controls. Never reconstruct a hidden position.
pub(super) fn replay(
    state: &State,
    t: &Timeline,
    turn: &TurnRecord,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    let selection = &state.bbk.guide;
    let records = t
        .turns
        .iter()
        .take(t.selected + 1)
        .rev()
        .take(6)
        .filter(|r| {
            r.end.session == t.session
                && r.end.public_view == turn.end.public_view
                && r.end.perspective == turn.end.perspective
                && r.end.ruleset_version == turn.end.ruleset_version
        })
        .collect::<Vec<_>>();
    if records.first()?.turn != turn.turn {
        return None;
    }
    let unit = turn.unit.as_deref();
    let items = records
        .iter()
        .map(|r| {
            let pos = unit
                .and_then(|id| r.end.unit(id))
                .map(|u| u.cell)
                .filter(|c| c.in_board(crate::bbk::rules_of(&r.end).board_size));
            let display = pos.map_or_else(|| "Unseen".into(), positions::coordinate);
            Item {
                id: r.turn.to_string(),
                name: format!("Turn {}", r.turn),
                value: 0.0,
                display: display.clone(),
                note: format!("{} · end of turn", unit.unwrap_or("No selected unit")),
                source: format!(
                    "{} · Turn {} · {} · {} · {} visible events",
                    t.name,
                    r.turn,
                    turn_source(r),
                    display,
                    r.events.len()
                ),
            }
        })
        .collect::<Vec<_>>();
    let decisions = selection.secondary;
    let review = Review {
        surface: Surface::Bbk,
        selection,
        title: &t.name,
        lens: if decisions {
            "Decision evidence"
        } else {
            "Turn replay"
        },
        stage: if decisions { 2 } else { 1 },
        question: if decisions {
            "Which decision was recorded?"
        } else {
            "Where did the unit move?"
        },
        instruction: if decisions {
            "Review the saved decision in the selected player's view."
        } else {
            "Choose a recorded turn to inspect the unit’s last visible square."
        },
        unit: unit.unwrap_or("Deployed board"),
        method: "Read the visible position in each recorded end-of-turn snapshot.",
        caveat: "Unobserved positions stay hidden. Only the recorded move has an observed outcome.",
        rows: &items,
    };
    let i = review.index();
    let record = records[i];
    let mut frame = record.end.clone();
    if !frame.public_view && !t.is_finished() {
        crate::bbk::hide_archived_opponent_bombs(&mut frame);
    }
    let n = f32::from(crate::bbk::rules_of(&frame).board_size).max(1.0);
    let size = ((width - 120.0) / n).clamp(7.0, 17.0);
    let board = bbk_views::board(
        "guided-replay-board",
        &frame,
        bbk_views::Overlay {
            reduced_motion: preferences.reduced_motion,
            selected_position: unit
                .and_then(|id| frame.unit(id))
                .map(|u| u.cell)
                .filter(|c| c.in_board(crate::bbk::rules_of(&frame).board_size)),
            ..Default::default()
        },
        size,
        kit,
    );
    let mut choices = rune::col().min_w(0.0).gap(4.0);
    if decisions {
        choices = choices
            .child(line(
                format!("Turn {} · {}", record.turn, turn_source(record)),
                kit,
            ))
            .child(quiet(
                format!("{} recorded Auto pilot decisions", record.autopilot.len()),
                kit,
            ))
            .child(quiet(
                "Open turn details for recorded events and available decision evidence.",
                kit,
            ));
    } else {
        for (j, r) in items.iter().enumerate() {
            let mut choice = button(
                &format!("review-item-{j}"),
                &format!("{}     ·     {}", r.name, r.display),
                kit,
                review.select(j),
            )
            .w_full()
            .checked(i == j);
            if i == j {
                choice = choice.fill(crate::theme::hex("#443422"))
            }
            choices = choices.child(choice);
        }
    }
    let plot = if width < 720.0 {
        rune::col()
            .center()
            .gap(14.0)
            .child(board)
            .child(choices.w_full())
    } else {
        rune::row()
            .center()
            .gap(50.0)
            .child(board)
            .child(choices.w(320.0))
    };
    let tick = ReplayTick {
        viewer: state.bbk_timeline_viewer(),
        session: t.session.clone(),
        turn: record.turn,
    };
    let next = Surface::Bbk.advance(
        "review-continue",
        if decisions {
            "Open turn details   →"
        } else {
            "Decision evidence   →"
        },
        kit,
        move |s, tx| {
            if !decisions {
                s.bbk.guide.secondary = true;
                return;
            }
            if tick.select(s, 0).is_some() {
                s.bbk.guide = Default::default();
                tx.scroll_into_view("bbk-replay-inspector");
            }
        },
    );
    Some(review.page(width - 40.0, kit, Some(plot.w_full()), Some(next)))
}
