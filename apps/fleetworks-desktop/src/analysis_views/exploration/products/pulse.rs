//! Pulse keeps the publication's mark indexes, even when ordered by bucket on screen.
use std::rc::Rc;

use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use rune::Align;
use rune::El;
use rune::LineCap;
use rune::Shape;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::analysis_views::visuals;
use crate::presentation::comparison::MAX_MARKS;
use crate::theme;
use crate::views::heading;
use crate::views::quiet;

pub(super) fn len(finding: &Finding) -> usize {
    if let Some(chart) = &finding.chart {
        chart.marks.len()
    } else if let Some(FindingData::Table { rows, .. }) = &finding.data {
        rows.len()
    } else {
        0
    }
}

pub(super) fn canvas(
    finding: &Finding,
    cursor: usize,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let cursor = cursor.min(len(finding).saturating_sub(1));
    if let Some(chart) = &finding.chart {
        if let Some(plot) = timeline(chart, cursor, width, preferences, kit) {
            return plot;
        }
        // Share the Studio scales, period legend and evidence labels for paired groups.
        if let Some(plot) = visuals::chart_with_selection(
            chart,
            usize::MAX, // Distinct from the underlying run’s finding keys.
            width.min(1024.0),
            Some(cursor),
            Rc::new(|state, index, _, tx| super::pick(index)(state, tx)),
            kit,
        ) {
            return plot;
        }
        if let Some(mark) = chart.marks.get(cursor) {
            return heading(visuals::mark_description(mark, chart), kit)
                .role("status")
                .wrap_anywhere();
        }
    } else if let Some(FindingData::Table { columns, rows }) = &finding.data {
        // No inferred order or quantitative scale for untyped cells.
        if let Some(row) = rows.get(cursor) {
            let mut fields = rune::row().w_full().min_w(0.0).flex_wrap().gap(6.0);
            for (column, value) in columns.iter().zip(row) {
                fields = fields.child(
                    rune::col()
                        .w((width * 0.31).clamp(100.0, 218.0))
                        .padding(8.0)
                        .radius(6.0)
                        .fill(kit.c.layer_01)
                        .gap(4.0)
                        .child(quiet(column, kit).wrap_anywhere())
                        .child(heading(value, kit).wrap_anywhere()),
                );
            }
            return fields;
        }
    }
    quiet("No observations in this finding.", kit)
}

struct Observation<'a> {
    index: usize,
    mark: &'a ChartMark,
    position: i64,
    value: f64,
}

const LEFT: f32 = 74.0;
const TOP: f32 = 16.0;
const BASE: f32 = 166.0;
const HEIGHT: f32 = BASE + 32.0;

fn timeline(
    chart: &ChartData,
    cursor: usize,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    if !matches!(chart.kind, ChartKind::Line | ChartKind::Points)
        || chart.marks.len() > MAX_MARKS
        || width < 248.0
    {
        return None;
    }
    let selected = chart.marks.get(cursor)?;
    let mut observations = Vec::new();
    for (index, mark) in chart.marks.iter().enumerate() {
        if mark.section == selected.section {
            observations.push(Observation {
                index,
                mark,
                position: mark.position?,
                value: mark.value.as_f64()?,
            });
        }
    }
    observations.sort_by_key(|item| item.position);
    let first = observations.first()?.position;
    let last = observations.last()?.position;
    let right = width - 40.0;
    let x = |position: i64| {
        if first == last {
            return LEFT.midpoint(right);
        }
        let span = (i128::from(last) - i128::from(first)) as f64;
        LEFT + (right - LEFT) * ((i128::from(position) - i128::from(first)) as f64 / span) as f32
    };
    let mut high = selected.value.as_f64()?;
    let mut low = high;
    for item in &observations {
        low = low.min(item.value);
        high = high.max(item.value);
    }
    if !(high - low).is_finite() {
        return None;
    }
    let y = |value: f64| {
        if high == low {
            return TOP.midpoint(BASE);
        }
        BASE - ((value - low) / (high - low)) as f32 * (BASE - TOP)
    };
    let xy = |item: &Observation<'_>| [x(item.position), y(item.value)];
    let accent = theme::hex(theme::ACCENT);
    let focus = theme::hex(theme::MOLTEN_ACCENT);
    let mut shape = Shape::new();
    let mut frame = rune::row()
        .role("group")
        .label("Ordered observations")
        .size(width, HEIGHT);
    let ticks = if high == low {
        vec![low]
    } else {
        vec![low, low.midpoint(high), high]
    };
    for tick in ticks {
        let h = y(tick);
        shape = shape.line([LEFT, h], [right, h], 1.0, LineCap::Butt, kit.c.border_base);
        frame = frame.child(
            rune::text(tick.to_string())
                .font(kit.ty.small)
                .color(kit.c.text_muted)
                .align(Align::End)
                .w(LEFT - 9.0)
                .truncate()
                .absolute(0.0, h - 8.0),
        );
    }
    if chart.kind == ChartKind::Line {
        for pair in observations.windows(2) {
            // Never bridge an unpublished interval or imply continuity between points.
            if pair[1].position.checked_sub(pair[0].position) != Some(1) {
                continue;
            }
            let a = xy(&pair[0]);
            let b = xy(&pair[1]);
            shape = shape
                .fill(vec![a, b, [b[0], BASE], [a[0], BASE]], accent.alpha(0.11))
                .line(a, b, 2.5, LineCap::Round, accent);
        }
    }
    let guide = x(selected.position?);
    shape = shape.line(
        [guide, TOP],
        [guide, BASE],
        1.5,
        LineCap::Butt,
        focus.alpha(0.68),
    );
    for item in &observations {
        let [x, y] = xy(item);
        let at = [x, y];
        let end = [x + 0.01, y];
        if item.index == cursor {
            shape = shape
                .line(at, end, 26.0, LineCap::Round, focus.alpha(0.2))
                .line(at, end, 15.0, LineCap::Round, kit.c.bg_deep)
                .line(at, end, 10.0, LineCap::Round, focus);
        } else {
            shape = shape.line(at, end, 7.0, LineCap::Round, accent);
        }
    }
    frame = frame.child(
        rune::canvas(shape)
            .size(width, HEIGHT)
            .absolute(0.0, 0.0)
            .a11y_hidden(),
    );
    let mut last_tick = f32::NEG_INFINITY;
    for item in &observations {
        let [x, y] = xy(item);
        if x - last_tick >= 90.0 && (item.position == last || right - x >= 90.0) {
            frame = frame.child(
                rune::text(&item.mark.label)
                    .font(kit.ty.small)
                    .color(kit.c.text_muted)
                    .align(Align::Center)
                    .w(80.0)
                    .truncate()
                    .absolute(x - 40.0, BASE + 7.0),
            );
            last_tick = x;
        }
        let description = visuals::mark_description(item.mark, chart);
        frame = frame.child(
            rune::row()
                .key(format!("analysis-pulse-mark-{}", item.index))
                .role("button")
                .label(&description)
                .help(description)
                .checked(item.index == cursor)
                .focusable(true)
                .focus_ring(2.0, 1.0, kit.c.border_focus)
                .radius(10.0)
                .cursor(rune::Cursor::Pointer)
                .hover(kit.c.hover)
                .press(kit.c.pressed)
                .on_press_tx(super::pick(item.index))
                .size(20.0, 20.0)
                .absolute(x - 10.0, y - 10.0),
        );
    }
    let prefix = selected
        .section
        .as_ref()
        .map(|s| format!("{s} · "))
        .unwrap_or_default();
    let mut readout = heading(
        format!(
            "{prefix}{} · {} {}",
            selected.label, selected.value, chart.unit
        ),
        kit,
    )
    .key(format!("analysis-pulse-value-{cursor}"))
    .role("status")
    .color(focus)
    .wrap_anywhere();
    if !preferences.reduced_motion {
        readout = readout.transition(rune::Transition::opacity());
    }
    let mut body = rune::col()
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .child(readout)
        .child(frame);
    if let Some(label) = &chart.x_label {
        body = body.child(quiet(label, kit).wrap_anywhere());
    }
    Some(body)
}
