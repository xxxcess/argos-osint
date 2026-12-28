//! Read-only, opt-in playback. Never submits an action to the workstation.
use super::{action, chip};
use crate::cloud::decision::{Replay, COLORS, EXAMPLES, STAGES};
use crate::cloud::galaxy::decisions::projection;
use crate::{theme, State};
use rune::{El, ScrollSpec};
use rune_kit::Kit;

fn recorded_option(play: &Replay, i: usize) -> (String, String, String) {
    let e = play.example();
    let selected = play.focus == Some(i);

    let scores = play.scores();
    let values = if play.restored {
        format!("{:.3} → {:.3}", e.after[i], scores[i])
    } else if play.stage == 2 {
        format!("{:.3} → {:.3}", e.before[i], scores[i])
    } else {
        format!("{:.3}", scores[i])
    };
    let tag = if selected && play.winner() == i {
        "Inspecting leader"
    } else if selected {
        "Inspecting rival"
    } else if play.winner() == i {
        "Leading"
    } else {
        "Rival"
    };
    (e.options[i].clone(), values, tag.to_owned())
}

pub(super) fn option(play: &Replay, i: usize, roomy: bool, kit: &Kit) -> El {
    let color = theme::hex(COLORS[i]);
    let selected = play.focus == Some(i);
    let (option, values, tag) = if play.receipt.is_some() {
        super::live::option_details(play, i)
    } else {
        recorded_option(play, i)
    };
    let name = format!("{}   {option}", ["A", "B"][i]);
    let detail = if values.is_empty() {
        format!("{name} · {tag}")
    } else {
        format!("{name} · {tag} · {values}")
    };
    action(format!("decision-option-{i}"), detail, kit, move |s, _| {
        if let Some(replay) = &mut s.cloud.decision {
            replay.select(Some(i));
        }
    })
    .help("")
    .w_full()
    .h(if roomy { 60. } else { 42. })
    .px(if roomy { 16. } else { 10. })
    .gap(8.)
    .radius(10.)
    .fill(color.alpha(if selected { 0.17 } else { 0.065 }))
    .border(
        1.,
        color.alpha(if selected {
            0.9
        } else if play.leader() == Some(i) {
            0.48
        } else {
            0.2
        }),
    )
    .child(
        rune::col()
            .min_w(0.)
            .grow(1.)
            .gap(2.)
            .child(
                rune::text(name.clone())
                    .truncate()
                    .help_when_truncated(name)
                    .font(if roomy {
                        kit.ty.body_medium
                    } else {
                        kit.ty.text_xsmall_medium
                    })
                    .color(color),
            )
            .child(rune::text(tag).font(kit.ty.small).color(kit.c.text_base)),
    )
    .child(
        rune::text(values)
            .font(if roomy {
                kit.ty.body_medium
            } else {
                kit.ty.text_xsmall_medium
            })
            .color(kit.c.text_base),
    )
}

pub(super) fn timeline(play: &Replay, kit: &Kit) -> El {
    let mut list = rune::col()
        .gap(4.)
        .key("decision-stages")
        .role("group")
        .label("Decision stages");
    for (i, name) in STAGES.iter().enumerate() {
        let current = i == play.stage;
        let name = if i == 0
            && play
                .receipt
                .as_ref()
                .is_some_and(|r| r.data.initial.is_none())
        {
            "Candidate"
        } else if i == 2 && play.restored {
            "What if"
        } else {
            name
        };
        let text = if i > play.stage {
            "Select to inspect this stage"
        } else if let Some(r) = &play.receipt {
            &r.data.story[i]
        } else if i == 2 && play.restored {
            &play.example().influence
        } else {
            &play.example().story[i]
        };
        let color = if current {
            play.leader()
                .map_or(kit.c.text_base, |i| theme::hex(COLORS[i]))
        } else {
            kit.c.text_base
        };
        list = list.child(
            action(
                format!("decision-stage-{i}"),
                format!("{name} · {text}"),
                kit,
                move |s, _| {
                    if let Some(replay) = &mut s.cloud.decision {
                        replay.inspect(i);
                    }
                },
            )
            .help("")
            .h(34.)
            .px(12.)
            .radius(16.)
            .gap(8.)
            .w_full()
            .border(1., color.alpha(if current { 0.55 } else { 0.08 }))
            .fill(color.alpha(if current { 0.095 } else { 0.035 }))
            .child(
                rune::text(format!("{}  {name}", i + 1))
                    .font(kit.ty.text_xsmall_medium)
                    .color(color)
                    .w(96.),
            )
            .child(
                rune::text(text.to_owned())
                    .font(kit.ty.text_xsmall)
                    .color(if i > play.stage {
                        kit.c.text_muted
                    } else {
                        kit.c.text_base
                    })
                    .wrap()
                    .max_lines(2)
                    .help_when_truncated(text.to_owned())
                    .min_w(0.)
                    .grow(1.),
            ),
        );
    }
    list
}

pub(super) fn view(play: &Replay, kit: &Kit, w: f32, h: f32, still: bool) -> El {
    let e = play.example();
    let count = EXAMPLES.len();
    let index = play.index;
    let cyan = theme::hex(COLORS[0]);
    let text = kit.c.text_base;
    let title = rune::row()
        .gap(5.)
        .center_y()
        .child(
            rune::text("Decision replay")
                .font(kit.ty.ui_medium)
                .color(text)
                .grow(1.),
        )
        .child(
            chip(
                "decision-prev",
                "Previous",
                false,
                text,
                kit,
                move |s, tx| s.start_decision((index + count - 1) % count, tx),
            )
            .help(""),
        )
        .child(
            rune::text(format!("{} / {count}", index + 1))
                .font(kit.ty.small)
                .color(text),
        )
        .child(
            chip("decision-next", "Next", false, text, kit, move |s, tx| {
                s.start_decision((index + 1) % count, tx)
            })
            .help(""),
        )
        .child(
            chip(
                "decision-replay",
                if still { "Step" } else { "Replay" },
                false,
                cyan,
                kit,
                move |s, tx| {
                    if still {
                        if let Some(play) = &mut s.cloud.decision {
                            play.inspect((play.stage + 1) % 3);
                        }
                    } else {
                        s.start_decision(index, tx);
                    }
                },
            )
            .help(""),
        )
        .child(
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
        );
    let basis = if play.restored {
        "Settled → restored"
    } else if play.stage == 2 {
        "Initial → settled"
    } else {
        "Initial scores"
    };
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
            rune::text(format!("{}   ·   {}", e.task, e.id))
                .font(if roomy {
                    kit.ty.body_medium
                } else {
                    kit.ty.ui_medium
                })
                .color(text),
        )
        .child(
            rune::text(format!("{basis}   ·   Higher scores lead"))
                .font(kit.ty.small_medium)
                .color(kit.c.text_base),
        )
        .child(option(play, 0, roomy, kit));
    if play.stage > 0 {
        details = details.child(option(play, 1, roomy, kit));
    }
    if roomy {
        let summary = if play.stage == 0 {
            "The first route shows the initial leader.".to_owned()
        } else {
            let scores = play.scores();
            let gap = (scores[0] - scores[1]).abs();
            format!("{} leads by {gap:.3} points.", e.options[play.winner()])
        };
        details = details.child(
            rune::text(summary)
                .font(kit.ty.ui_medium)
                .color(theme::hex(COLORS[play.winner()])),
        );
    }
    if play.stage == 2 {
        let toggle = if play.restored {
            "Show recorded result".to_string()
        } else {
            format!("Restore earlier {}", e.feature)
        };
        let explanation = if play.restored {
            format!("Recorded result · {}", e.story[2])
        } else {
            e.influence.clone()
        };
        details = details
            .child(
                rune::text(explanation)
                    .font(if roomy { kit.ty.ui } else { kit.ty.text_xsmall })
                    .color(text)
                    .wrap(),
            )
            .child(
                rune::row().child(
                    chip(
                        "decision-restore",
                        &toggle,
                        play.restored,
                        cyan,
                        kit,
                        |s, _| {
                            if let Some(replay) = &mut s.cloud.decision {
                                let restore = !replay.restored;
                                replay.inspect(2);
                                replay.restored = restore;
                            }
                        },
                    )
                    .help(""),
                ),
            );
    }
    let side = (h - 206.).min(w * 0.49);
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
    let notes = if e.task == "Vigil" {
        "Recorded scores with Vigil’s wait cutoff"
    } else {
        "Recorded model scores"
    };
    let disclosure = format!("Simulated example and paths   ·   {notes}   ·   No live action");
    rune::col()
        .key("decision-panel")
        .role("group")
        .label("Recorded decision on simulated inputs")
        .size(w, h)
        .radius(16.)
        .padding(12.)
        .gap(8.)
        .focus_return("venture-cloud")
        .child(title)
        .child(
            rune::text(disclosure)
                .font(kit.ty.small_medium)
                .color(kit.c.text_base),
        )
        .child(body)
        .child(timeline(play, kit))
}
