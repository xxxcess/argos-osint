//! Time gaps and unrecorded relationships are never inferred from nearby marks.
use crate::guided::review::{label, Review};
use crate::theme::hex;
use rune::{El, LineCap, Path, Shape};
use rune_kit::Kit;

const ACCENT: &str = "#ABB3FF";

fn target(node: El, review: &Review<'_>, i: usize, kit: &Kit) -> El {
    let r = &review.rows[i];
    node.key(format!("review-item-{i}"))
        .role("button")
        .label(format!("{} · {}", r.name, r.display))
        .checked(i == review.index())
        .focusable(true)
        .focus_ring(2.0, 1.0, kit.c.border_focus)
        .cursor(rune::Cursor::Pointer)
        .on_press_tx(review.select(i))
}

pub(super) fn traffic(review: &Review<'_>, times: &[u64], w: f32, kit: &Kit) -> El {
    let mut shape = Shape::new();
    let column = w / review.rows.len() as f32;
    let max = review.rows.iter().map(|r| r.value).fold(1.0, f64::max);
    let mut plot = rune::row().size(w, 220.0);
    let mut last = None;
    for i in 0..5 {
        let y = 42.0 + 33.0 * i as f32;
        shape = shape.line([0.0, y], [w, y], 1.0, LineCap::Butt, hex("#243044"));
    }
    for (i, r) in review.rows.iter().enumerate() {
        let x = column * (i as f32 + 0.5);
        let y = 174.0 - 132.0 * (r.value / max) as f32;
        if let Some(previous) = last {
            if times[i].checked_sub(times[i - 1]) == Some(3_600_000) {
                shape = shape.line(previous, [x, y], 3.0, LineCap::Round, hex(ACCENT));
            }
        }
        let active = i == review.index();
        if active {
            plot = plot.child(
                rune::el()
                    .size(column - 6.0, 215.0)
                    .absolute(x - column / 2.0 + 3.0, 0.0)
                    .radius(8.0)
                    .fill(hex("#20283E")),
            );
        }
        shape = shape.line(
            [x, y],
            [x + 0.01, y],
            if active { 14.0 } else { 10.0 },
            LineCap::Round,
            hex(ACCENT),
        );
        last = Some([x, y]);
    }
    plot = plot.child(
        rune::canvas(shape)
            .size(w, 220.0)
            .absolute(0.0, 0.0)
            .a11y_hidden(),
    );
    for (i, r) in review.rows.iter().enumerate() {
        let y = 174.0 - 132.0 * (r.value / max) as f32;
        let stamp = i64::try_from(times[i])
            .ok()
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map_or_else(
                || "Unknown".into(),
                |t| t.with_timezone(&chrono::Local).format("%-I %p").to_string(),
            );
        let display = if column < 85.0 {
            let value = r.display.split_once(' ');
            value.map_or_else(|| r.display.clone(), |(v, unit)| format!("{v}\n{unit}"))
        } else {
            r.display.clone()
        };
        let node = rune::col()
            .size(column, 218.0)
            .absolute(i as f32 * column, 0.0)
            .child(
                label(
                    display,
                    if column < 85.0 { 11.5 } else { 13.0 },
                    550.0,
                    "#EFF5FF",
                    kit,
                )
                .absolute(0.0, y - if column < 85.0 { 40.0 } else { 29.0 })
                .w(column)
                .align(rune::Align::Center),
            )
            .child(
                label(stamp, 13.0, 550.0, ACCENT, kit)
                    .absolute(0.0, 189.0)
                    .w(column)
                    .align(rune::Align::Center),
            );
        plot = plot.child(target(node, review, i, kit));
    }
    plot
}

pub(super) fn graph(review: &Review<'_>, root: &str, w: f32, kit: &Kit) -> El {
    if w < 530.0 {
        let mut col = rune::col()
            .w_full()
            .gap(5.0)
            .child(label(root, 15.0, 550.0, "#EFF5FF", kit).align(rune::Align::Center));
        for (i, item) in review.rows.iter().enumerate() {
            let active = i == review.index();
            let row = rune::row()
                .w_full()
                .min_h(43.0)
                .radius(6.0)
                .px(8.0)
                .center()
                .fill(hex(if active { "#252A49" } else { "#0A121D" }))
                .child(
                    label(
                        format!("↳   {}   ·   {}", item.name, item.display),
                        13.0,
                        550.0,
                        if active { ACCENT } else { "#EFF5FF" },
                        kit,
                    )
                    .wrap_anywhere(),
                );
            col = col.child(target(row, review, i, kit));
        }
        return col;
    }
    let h = (review.rows.len() as f32 * 66.0 + 32.0).max(210.0);
    let mid = h / 2.0;
    let bw = w * 0.25;
    let node = |x, y: f32, name: &str, active: bool| {
        rune::row()
            .absolute(x, y - 23.0)
            .size(bw, 46.0)
            .radius(9.0)
            .px(7.0)
            .border(1.0, hex(if active { ACCENT } else { "#617CA0" }))
            .fill(hex("#142536"))
            .center()
            .child(label(name, 14.0, 500.0, "#E4EDFF", kit).max_lines(1))
    };
    let mut shape = Shape::new();
    let mut plot = rune::row().size(w, h);
    let y = |i: usize| mid + (i as f32 - (review.rows.len() - 1) as f32 * 0.5) * 66.0;
    for i in 0..review.rows.len() {
        let active = i == review.index();
        let path = Path::new().move_to([bw, mid]).cubic_to(
            [w * 0.31, mid],
            [w * 0.31, y(i)],
            [w * 0.375, y(i)],
        );
        let ink = hex(if active { ACCENT } else { "#587897" });
        let thick = if active { 3.0 } else { 1.5 };
        shape = shape.stroke_path(&path, thick, LineCap::Butt, ink).line(
            [w * 0.625, y(i)],
            [w * 0.75, y(i)],
            thick,
            LineCap::Butt,
            ink,
        );
    }
    plot = plot
        .child(
            rune::canvas(shape)
                .size(w, h)
                .absolute(0.0, 0.0)
                .a11y_hidden(),
        )
        .child(node(0.0, mid, root, true));
    for (i, r) in review.rows.iter().enumerate() {
        let active = i == review.index();
        plot = plot
            .child(target(
                node(w * 0.375, y(i), &r.name, active),
                review,
                i,
                kit,
            ))
            .child(
                node(w * 0.75, y(i), &r.display, active)
                    .cursor(rune::Cursor::Pointer)
                    .on_press_tx(review.select(i)),
            );
    }
    plot
}
