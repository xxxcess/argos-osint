use super::{action, chip};
use crate::cloud::{narrative::Message, Cloud};
use crate::{theme, State};
use rune::{El, ScrollSpec};
use rune_kit::Kit;

pub(super) fn height(cloud: &Cloud, available: f32) -> f32 {
    let n = cloud.narrative.messages.len();
    if n == 0 {
        return 0.;
    }
    let rows = if cloud.narrative.expanded {
        n
    } else {
        n.min(3)
    };
    (rows as f32 * 31. + 10.)
        .max(70.)
        .min((available * 0.37).max(105.))
}

fn row(cloud: &Cloud, m: Message, newest: bool, compact: bool, kit: &Kit) -> El {
    let e = m.last;
    let linked = cloud.linked(m);
    let color = e.signal.color();
    let text = m.text();
    let count = if m.count == 1 {
        "1 event".into()
    } else {
        format!("{} events", m.count)
    };
    let seconds = e.at.max(0.) as u64;
    let time = format!("{:02}:{:02}", seconds / 60, seconds % 60);
    let state = if linked { "Related. " } else { "" };
    action(
        m.key(),
        format!("{state}{time} · {text} Show {count}."),
        kit,
        move |s, tx| {
            let cloud = &mut s.cloud;
            if !cloud
                .narrative
                .messages
                .iter()
                .any(|item| item.last.id == e.id)
            {
                return;
            }
            cloud.reset_selection();
            cloud.narrative.active = Some(m);
            if compact {
                cloud.processes = false;
            } else if cloud.processes {
                cloud.expanded = Some(e.source);
            }
            tx.scroll_to("cloud-list", 0., 0.);
        },
    )
    .help("")
    .h(29.)
    .w_full()
    .radius(14.)
    .gap(8.)
    .px(12.)
    .border(
        1.,
        color.alpha(if linked {
            0.68
        } else if newest {
            0.32
        } else {
            0.09
        }),
    )
    .fill(color.alpha(if linked {
        0.15
    } else if newest {
        0.095
    } else {
        0.037
    }))
    .child(rune::el().size(6., 6.).radius(3.).fill(color))
    .child(rune::text(time).font(kit.ty.small).color(kit.c.text_muted))
    .child(
        rune::text(text.clone())
            .truncate()
            .help_when_truncated(text)
            .min_w(0.)
            .grow(1.)
            .font(if newest || linked {
                kit.ty.text_xsmall_medium
            } else {
                kit.ty.small
            })
            .color(if newest || linked {
                kit.c.text_base
            } else {
                kit.c.text_muted
            }),
    )
    .child(rune::text(count).font(kit.ty.small_medium).color(color))
}

pub(super) fn deck(cloud: &Cloud, height: f32, compact: bool, kit: &Kit) -> El {
    let history = &cloud.narrative;
    let expanded = history.expanded;
    let label = if expanded {
        "Show latest".to_owned()
    } else {
        format!("History ({})", history.messages.len())
    };
    let toggle = chip(
        "cloud-history",
        &label,
        expanded,
        theme::hex("#80dce8"),
        kit,
        |s: &mut State, tx| {
            let history = &mut s.cloud.narrative;
            history.expanded = !history.expanded;
            tx.scroll_to("cloud-messages", 0., 0.);
        },
    )
    .expanded(expanded)
    .help("");
    let mut list = rune::col()
        .key("cloud-messages")
        .role("group")
        .label("Cloud messages")
        .min_w(0.)
        .grow(1.)
        .gap(2.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    for (i, &m) in history
        .messages
        .iter()
        .rev()
        .take(if expanded { usize::MAX } else { 3 })
        .enumerate()
    {
        list = list.child(row(cloud, m, i == 0, compact, kit));
    }
    rune::row()
        .h(height)
        .gap(10.)
        .padding(6.)
        .radius(10.)
        .fill(theme::hex("#0b1421"))
        .child(
            rune::col()
                .w(104.)
                .center()
                .gap(6.)
                .child(
                    rune::text("Cloud updates")
                        .font(kit.ty.text_xsmall_medium)
                        .color(kit.c.text_base),
                )
                .child(toggle),
        )
        .child(list)
}
