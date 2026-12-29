//! Decisions from the current workspace only. An absence of scores means
//! that no numbers are shown, even if the producer reported a final choice.
use super::{
    chip,
    decisions::{option, timeline},
};
use crate::cloud::{
    decision::{Replay, COLORS},
    galaxy::decisions::projection,
    Cloud,
};
use crate::{theme, State};
use rune::{El, ScrollSpec};
use rune_kit::Kit;

fn controls(cloud: &Cloud, kit: &Kit, still: bool) -> El {
    let text = kit.c.text_base;
    let cyan = theme::hex(COLORS[0]);
    let mut bar = rune::row().gap(4.).center_y().child(
        rune::text("Live decisions")
            .font(kit.ty.ui_medium)
            .color(text)
            .grow(1.),
    );
    if let Some(play) = cloud.decision.as_ref() {
        let history = &cloud.live.records;
        let id = play.receipt.as_ref().expect("live decision").id;
        for (key, label, direction, enabled) in [
            (
                "live-older",
                "Older",
                -1,
                history.front().is_some_and(|first| first.id < id),
            ),
            (
                "live-newer",
                "Newer",
                1,
                history.back().is_some_and(|last| last.id > id),
            ),
        ] {
            bar = bar.child(if enabled {
                chip(key, label, false, text, kit, move |s, tx| {
                    s.browse_live(direction, tx)
                })
                .help("")
            } else {
                rune::row().h(26.).center().px(7.).child(
                    rune::text(label)
                        .font(kit.ty.small_medium)
                        .color(kit.c.text_muted),
                )
            });
        }
        bar = bar
            .child(
                chip(
                    "live-follow",
                    if play.follow {
                        "Following"
                    } else {
                        "Follow latest"
                    },
                    play.follow,
                    cyan,
                    kit,
                    |s, tx| {
                        if let Some(play) = s.cloud.decision.as_mut().filter(|p| p.follow) {
                            play.follow = false;
                        } else {
                            s.open_live_decisions(tx);
                        }
                    },
                )
                .help("Follow the latest live decision, or hold this one"),
            )
            .child(
                chip(
                    "live-replay",
                    if still { "Step" } else { "Replay" },
                    false,
                    text,
                    kit,
                    move |s, tx| {
                        if still {
                            if let Some(play) = &mut s.cloud.decision {
                                play.inspect((play.stage + 1) % 3);
                            }
                        } else {
                            s.browse_live(0, tx);
                        }
                    },
                )
                .help(""),
            );
    }
    bar.child(
        chip(
            "decision-return",
            "Active trace",
            false,
            cyan,
            kit,
            State::leave_decision,
        )
        .help(""),
    )
    .child(
        chip(
            "decision-close",
            "Close",
            false,
            text,
            kit,
            State::close_cloud,
        )
        .help(""),
    )
}

pub(super) fn view(cloud: &Cloud, kit: &Kit, w: f32, h: f32, still: bool) -> El {
    let mut panel = rune::col()
        .key("live-panel")
        .role("group")
        .label("Live decisions from this workspace")
        .size(w, h)
        .radius(16.)
        .padding(12.)
        .gap(8.)
        .focus_return("venture-cloud")
        .child(controls(cloud, kit, still));
    let text = kit.c.text_base;
    let Some(play) = &cloud.decision else {
        return panel.child(rune::col().center().grow(1.).gap(8.)
            .child(rune::text("Waiting for a decision").font(kit.ty.body_medium).color(text))
            .child(rune::text("When a source reports a comparison, its choices and evidence will appear here.").font(kit.ty.text_xsmall).color(text).wrap()));
    };
    let r = play.receipt.as_ref().expect("live decision");
    let e = &r.data;
    let basis = if e.initial.is_none() {
        "One pass"
    } else {
        "Paired observations"
    };
    let seconds = r.at.max(0.) as u64;
    let info = format!(
        "{basis}   ·   {:02}:{:02}   ·   Decision {}   ·   {} retained   ·   Illustrative paths",
        seconds / 60,
        seconds % 60,
        r.id,
        cloud.live.records.len()
    );
    panel = panel.child(rune::text(info).font(kit.ty.small_medium).color(text));
    let roomy = w >= 920. && h >= 594.;
    let mut details = rune::col()
        .key("decision-details")
        .gap(if roomy { 12. } else { 6. })
        .py(if roomy { (h - 550.) * 0.5 } else { 0. })
        .w(0.)
        .grow(1.)
        .min_w(0.)
        .min_h(0.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            rune::text(e.task)
                .font(if roomy {
                    kit.ty.body_medium
                } else {
                    kit.ty.ui_medium
                })
                .color(text)
                .wrap(),
        );
    let label = match (play.stage, e.before, e.after, e.initial) {
        (2, Some(_), Some(_), _) => "Scores · Initial → final",
        (2, _, Some(_), _) => "Final scores",
        (2, _, None, _) => "Reported choice · No final scores supplied",
        (_, Some(_), _, _) => "Initial scores",
        (_, None, _, None) => "Candidates · No earlier ranking supplied",
        _ => "Initial preference · No scores supplied",
    };
    details = details.child(rune::text(label).font(kit.ty.small_medium).color(text));
    for index in 0..2 {
        if play.stage > 0 || index == play.first() {
            details = details.child(option(play, index, roomy, kit));
        }
    }
    if e.story[play.stage].chars().count() > 90 {
        details = details.child(
            rune::text(e.story[play.stage].clone())
                .font(kit.ty.text_xsmall)
                .color(text)
                .wrap(),
        );
    }
    if play.stage == 2 {
        details = details.child(
            rune::text(e.influence.clone())
                .font(if roomy { kit.ty.ui } else { kit.ty.text_xsmall })
                .color(text)
                .wrap(),
        );
    }
    let side = (h - 206.).min(w * 0.48);
    let body = rune::row()
        .gap(12.)
        .grow(1.)
        .min_h(0.)
        .child(
            rune::col()
                .center()
                .w(side)
                .child(projection(play, side, kit)),
        )
        .child(details);
    panel.child(body).child(timeline(play, kit))
}

pub(super) fn option_details(play: &Replay, i: usize) -> (String, String, String) {
    let e = &play.receipt.as_ref().expect("live decision").data;
    let values = match (play.stage, e.before, e.after) {
        (2, Some(first), Some(last)) => format!("{:.3} → {:.3}", first[i], last[i]),
        (2, _, Some(last)) => format!("{:.3}", last[i]),
        (2, _, None) => String::new(),
        (_, Some(first), _) => format!("{:.3}", first[i]),
        _ => String::new(),
    };
    let tag = match (play.stage, play.leader()) {
        (2, Some(j)) if i == j => "Chosen",
        (_, None) => "Candidate",
        (_, Some(j)) if j == i => "Initial leader",
        _ => "Alternative",
    };
    (
        e.options[i].clone(),
        values,
        if play.focus == Some(i) {
            format!("{tag} · Selected")
        } else {
            tag.to_owned()
        },
    )
}
