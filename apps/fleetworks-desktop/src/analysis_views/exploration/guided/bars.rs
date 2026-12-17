//! A single shared scale keeps the rows in a saved finding comparable.
use super::*;
use rune::{Align, Cursor, Key, KeyEvent, LineCap, Shape};

const ACTIVE: &str = "#55E5DE";

fn domain(chart: &ChartData) -> (f64, f64) {
    let paired = chart.kind == ChartKind::Paired;
    let mut low = if paired { f64::INFINITY } else { 0.0 };
    let mut high = if paired { f64::NEG_INFINITY } else { 0.0 };
    for mark in &chart.marks {
        for value in std::iter::once(&mark.value).chain(mark.comparison.iter()) {
            if let Some(n) = value.as_f64() {
                low = low.min(n);
                high = high.max(n);
            }
        }
    }
    if !paired {
        return (low, high);
    }
    // Round out to a common tick so the two end markers can be read in full.
    let step = (high - low) / 5.0;
    if step > 0.0 && step.is_finite() {
        let power = 10_f64.powf(step.log10().floor());
        let tick = [1.0, 2.0, 5.0, 10.0]
            .into_iter()
            .map(|multiple| multiple * power)
            .find(|t| *t >= step)
            .unwrap_or(step);
        let bounds = ((low / tick).floor() * tick, (high / tick).ceil() * tick);
        if bounds.0.is_finite() && bounds.1.is_finite() {
            return bounds;
        }
    }
    (low, high)
}

fn track(mark: &ChartMark, bounds: (f64, f64), width: f32, active: bool) -> El {
    let (low, high) = bounds;
    let x = |value: f64| {
        let fraction = if high == low {
            if mark.comparison.is_some() {
                0.5
            } else {
                0.0
            }
        } else if (high - low).is_infinite() {
            (value * 0.5 - low * 0.5) / (high * 0.5 - low * 0.5)
        } else {
            (value - low) / (high - low)
        };
        width * fraction.clamp(0.0, 1.0) as f32
    };
    let ink = hex(if active { ACTIVE } else { "#7296BB" });
    let cap = LineCap::Round;
    let mut shape = Shape::new().view_box(width, 20.0).line(
        [4.5, 10.0],
        [width - 4.5, 10.0],
        9.0,
        cap,
        hex("#1D2A3A"),
    );
    if let Some(value) = mark.value.as_f64() {
        let before = mark.comparison.as_ref().and_then(|n| n.as_f64());
        let left = x(before.unwrap_or_default());
        let right = x(value);
        let length = (right - left).abs();
        if length > 0.0 {
            let thickness = length.min(9.0);
            let inset = thickness * 0.5;
            shape = shape.line(
                [left.min(right) + inset, 10.0],
                [left.max(right) - inset + 0.01, 10.0],
                thickness,
                cap,
                ink,
            );
        }
        if before.is_some() {
            let dot = |pos: f32| {
                let px = pos.clamp(6.5, width - 6.5);
                ([px, 10.0], [px + 0.01, 10.0])
            };
            let (a, b) = dot(left);
            let (c, d) = dot(right);
            shape = shape
                .line(a, b, 13.0, cap, hex("#A8BDD3"))
                .line(a, b, 9.0, cap, hex("#0B1623"))
                .line(
                    c,
                    d,
                    13.0,
                    cap,
                    hex(if active { ACTIVE } else { "#6585A7" }),
                );
        }
    }
    rune::canvas(shape).size(width, 20.0).a11y_hidden()
}

pub(super) fn graph(chart: &ChartData, selected: usize, width: f32, kit: &Kit) -> El {
    let compact = width < 600.0;
    let inset = if compact { 6.0 } else { 13.0 };
    let pad = if compact { 6.0 } else { 12.0 };
    let inner = width - 2.0 * (inset + pad);
    let labels = if compact && chart.kind == ChartKind::Bars {
        131.0_f32.min(inner * 0.48)
    } else {
        if compact { 108.0 } else { 169.0_f32 }.min(inner * 0.36)
    };
    let values = if compact && chart.kind == ChartKind::Bars {
        58.0
    } else {
        if compact { 102.0 } else { 154.0_f32 }.min(inner * 0.34)
    };
    let plot = (inner - labels - values).max(16.0);
    let bounds = domain(chart);
    let mut body = rune::col()
        .key("analysis-chart-0")
        .role("group")
        .label(if chart.kind == ChartKind::Paired {
            "Paired comparison"
        } else {
            "Bar chart"
        })
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .w(width)
        .min_w(0.0)
        .padding(inset)
        .radius(10.0)
        .border(1.0, hex("#223044"))
        .fill(hex("#0A121D"));
    let count = chart.marks.len();
    for (i, mark) in chart.marks.iter().enumerate() {
        let active = selected == i;
        let color = hex(if active { ACTIVE } else { "#EFF6FF" });
        let label = visuals::mark_description(mark, chart);
        let value = mark.comparison.as_ref().map_or_else(
            || mark.value.to_string(),
            |before| format!("{before} → {}", mark.value),
        );
        let mut row = rune::row()
            .key(format!("analysis-visual-0-{i}"))
            .role("button")
            .label(&label)
            .help(label)
            .description("View evidence")
            .checked(active)
            .focusable(true)
            .focus_ring(2.0, -1.0, kit.c.border_focus)
            .cursor(Cursor::Pointer)
            .hover(kit.c.hover)
            .press(kit.c.pressed)
            .on_press_tx(pick(i))
            .on_key(move |_: &mut State, event: &KeyEvent, tx| {
                if event.mods.alt || event.mods.ctrl || event.mods.cmd || event.mods.shift {
                    return false;
                }
                let next = match event.key {
                    Key::Left => i.checked_sub(1),
                    Key::Right => (i + 1 < count).then_some(i + 1),
                    Key::Escape => {
                        tx.focus("analysis-chart-0", true);
                        return true;
                    }
                    _ => return false,
                };
                if let Some(index) = next {
                    tx.focus(format!("analysis-visual-0-{index}"), true);
                }
                true
            })
            .radius(7.0)
            .w_full()
            .min_h(if compact { 36.5 } else { 39.75 })
            .px(pad)
            .center_y();
        if active {
            row = row.fill(hex("#103236"));
        }
        body = body.child(
            row.child(
                rune::text(&mark.label)
                    .font(rune::TextStyle {
                        size: if compact { 13.0 } else { 15.0 },
                        ..kit.ty.body_medium
                    })
                    .color(color)
                    .w(labels - 6.0)
                    .mr(6.0)
                    .truncate()
                    .a11y_hidden(),
            )
            .child(track(mark, bounds, plot, active))
            .child(
                rune::text(value)
                    .font(rune::TextStyle {
                        size: if compact { 13.0 } else { 15.0 },
                        ..kit.ty.body
                    })
                    .color(color)
                    .w(values - 6.0)
                    .ml(6.0)
                    .align(Align::End)
                    .wrap_anywhere()
                    .a11y_hidden(),
            ),
        );
    }
    body
}
