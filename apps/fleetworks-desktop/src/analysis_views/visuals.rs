//! Native charts and scoped relationship graphs for published analysis.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::rc::Rc;

use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::GraphEdge;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::GraphNode;
use rune::Align;
use rune::Color;
use rune::Cursor;
use rune::El;
use rune::Key;
use rune::KeyEvent;
use rune::LineCap;
use rune::Shape;
use rune::Tx;
use rune_kit::Kit;
use serde_json::Number;

use crate::app::State;
use crate::theme;
use crate::theme::StatusTone;
use crate::views::count_label;
use crate::views::count_with_total;
use crate::views::heading;
use crate::views::quiet;

const INSET: f32 = 8.0;
const MAX_MARKS: usize = 32;

type MarkSelection = Rc<dyn Fn(&mut State, usize, &str, &mut Tx)>;

#[derive(Clone)]
enum MarkAction {
    None,
    Product,
    Source(MarkSelection),
    Studio {
        single: Option<usize>,
        open_inspector: bool,
    },
}

struct Marks<'a> {
    finding: usize,
    selected: Option<usize>,
    action: MarkAction,
    chart_count: Option<usize>,
    kit: &'a Kit,
}

impl Marks<'_> {
    fn ink(&self, index: usize) -> Color {
        if self.selected == Some(index) {
            theme::hex(theme::MOLTEN_ACCENT)
        } else {
            theme::hex(theme::ACCENT)
        }
    }

    fn button(&self, index: usize, label: String) -> El {
        let finding = self.finding;
        if matches!(self.action, MarkAction::None) {
            return rune::row()
                .key(format!("analysis-visual-{finding}-{index}"))
                .role("group")
                .label(label);
        }
        let action = self.action.clone();
        let source_index = match &action {
            MarkAction::Studio {
                single: Some(index),
                ..
            } => *index,
            _ => index,
        };
        let prefix = if matches!(action, MarkAction::Source(_)) {
            "source"
        } else {
            "analysis"
        };
        let key = format!("{prefix}-visual-{finding}-{source_index}");
        let count = self.chart_count;
        let may_step = count.is_some()
            && !matches!(
                action,
                MarkAction::Studio {
                    single: Some(_),
                    ..
                }
            );
        rune::row()
            .key(key.clone())
            .role("button")
            .label(label.clone())
            .help(label)
            .description("View evidence")
            .checked(self.selected == Some(index))
            .focusable(true)
            .focus_ring(2.0, 2.0, self.kit.c.border_focus)
            .radius(4.0)
            .cursor(Cursor::Pointer)
            .hover(self.kit.c.hover)
            .press(self.kit.c.pressed)
            .on_key(move |_: &mut State, event: &KeyEvent, tx| {
                if !may_step
                    || event.mods.alt
                    || event.mods.ctrl
                    || event.mods.cmd
                    || event.mods.shift
                {
                    return false;
                }
                let step = match event.key {
                    Key::Left => index.checked_sub(1),
                    Key::Right => (index + 1 < count.unwrap_or_default()).then_some(index + 1),
                    Key::Escape => {
                        tx.focus(format!("analysis-chart-{finding}"), true);
                        return true;
                    }
                    _ => return false,
                };
                if let Some(step) = step {
                    tx.focus(format!("{prefix}-visual-{finding}-{step}"), true);
                }
                true
            })
            .on_press_tx(move |state: &mut State, tx| match &action {
                MarkAction::Product => {
                    state.select_analysis_product_mark(finding, source_index, tx)
                }
                MarkAction::Studio { open_inspector, .. } => {
                    state.select_studio_mark(
                        finding,
                        source_index,
                        open_inspector.then_some(key.as_str()),
                        tx,
                    );
                }
                MarkAction::Source(select) => select(state, source_index, &key, tx),
                MarkAction::None => {}
            })
    }
}

#[derive(Clone, Copy)]
struct Scale {
    low: f64,
    high: f64,
}

impl Scale {
    fn fit(values: impl IntoIterator<Item = f64>, zero_based: bool) -> Option<Self> {
        let mut values = values.into_iter();
        let first = values.next()?;
        let (mut low, mut high) = values.fold((first, first), |(low, high), value| {
            (low.min(value), high.max(value))
        });
        if zero_based {
            low = low.min(0.0);
            high = high.max(0.0);
        }
        if high == low {
            if zero_based {
                high = 1.0;
            } else {
                let padding = (high.abs() * 0.05).max(0.001);
                low -= padding;
                high += padding;
            }
        }
        (high > low && (high - low).is_finite()).then_some(Self { low, high })
    }

    fn fraction(self, value: f64) -> f32 {
        ((value - self.low) / (self.high - self.low)).clamp(0.0, 1.0) as f32
    }

    fn ticks(self) -> [f64; 3] {
        [self.low, self.low.midpoint(self.high), self.high]
    }
}

fn number(value: f64) -> String {
    let magnitude = value.abs();
    if value == 0.0 {
        "0".to_owned()
    } else if !(0.001..10_000_000.0).contains(&magnitude) {
        format!("{value:.2e}")
    } else {
        format!("{value:.3}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

fn numeric_bounds(mark: &ChartMark) -> Option<[f64; 2]> {
    let [low, high] = mark.bounds.as_ref()?;
    Some([low.as_f64()?, high.as_f64()?])
}

fn coverage(mark: &ChartMark) -> Option<String> {
    match (mark.count, mark.denominator) {
        (Some(count), Some(total)) => Some(count_with_total(count, Some(total), "record")),
        (Some(count), None) | (None, Some(count)) => Some(format!("n = {count}")),
        (None, None) => None,
    }
}

fn mark_value(mark: &ChartMark, kind: ChartKind) -> String {
    let value = display_value(&mark.value);
    if let (ChartKind::Paired, Some(before)) = (kind, &mark.comparison) {
        format!("{} → {value}", display_value(before))
    } else {
        value
    }
}

fn display_value(value: &Number) -> String {
    if value.is_f64() {
        value.as_f64().map_or_else(String::new, number)
    } else {
        value.to_string()
    }
}

pub(super) fn evidence_table_button(
    key: String,
    label: String,
    selected: bool,
    select: impl Fn(&mut State, &mut rune::Tx) + 'static,
    kit: &Kit,
) -> El {
    rune::row()
        .key(key)
        .role("button")
        .label(&label)
        .checked(selected)
        .focusable(true)
        .focus_ring(2.0, -1.0, kit.c.border_focus)
        .radius(5.0)
        .padding(7.0)
        .w_full()
        .min_w(0.0)
        .fill(if selected {
            kit.c.layer_02
        } else {
            kit.c.layer_01
        })
        .hover(kit.c.hover)
        .on_press_tx(select)
        .child(
            crate::views::line(label, kit)
                .min_w(0.0)
                .shrink()
                .wrap_anywhere()
                .a11y_hidden(),
        )
}

pub(super) fn mark_description(mark: &ChartMark, data: &ChartData) -> String {
    let mut parts = Vec::with_capacity(5);
    parts.extend(mark.section.iter().cloned());
    parts.push(mark.label.clone());
    let value = mark_value(mark, data.kind);
    if data.kind == ChartKind::Histogram {
        parts.push(match mark.denominator {
            Some(total) => format!("{value} of {}", count_label(total, "record")),
            None if value == "1" => "1 record".to_owned(),
            None => format!("{value} records"),
        });
        return parts.join(" · ");
    }
    if data.unit.is_empty() {
        parts.push(value);
    } else {
        parts.push(format!("{} {value}", data.unit));
    }
    parts.extend(coverage(mark));
    if let (ChartKind::Dots, Some([low, high])) = (data.kind, numeric_bounds(mark)) {
        parts.push(format!("Fences {} to {}", number(low), number(high)));
    }
    parts.join(" · ")
}

pub(crate) fn chart(
    data: &ChartData,
    finding: usize,
    width: f32,
    selected: Option<usize>,
    interactive: bool,
    kit: &Kit,
) -> Option<El> {
    chart_with_action(
        data,
        finding,
        width,
        selected,
        if interactive {
            MarkAction::Product
        } else {
            MarkAction::None
        },
        kit,
    )
}

/// Only expose a second measure when every mark has a comparable saved count.
/// Counts on averages, forecasts and other scores can mean different things.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Comparison {
    Periods,
    Rate,
}

pub(super) fn percentage_bars(data: &ChartData) -> bool {
    data.kind == ChartKind::Bars
        && (data.unit.ends_with("(%)")
            || data.unit == "%"
            || data.unit.eq_ignore_ascii_case("percent"))
}

pub(super) fn comparison(data: &ChartData) -> Option<Comparison> {
    if !(2..=MAX_MARKS).contains(&data.marks.len()) || data.unit.trim().is_empty() {
        return None;
    }
    match data.kind {
        ChartKind::Paired
            if data
                .comparison_labels
                .as_ref()
                .is_some_and(|[first, last]| {
                    !first.trim().is_empty() && !last.trim().is_empty() && first != last
                })
                && data.marks.iter().all(|mark| {
                    mark.comparison.is_some()
                        && mark.count.is_some_and(|n| n > 0)
                        && mark.denominator.is_none()
                }) =>
        {
            Some(Comparison::Periods)
        }
        ChartKind::Bars
            if percentage_bars(data)
                && data.marks.iter().all(|mark| {
                    let (Some(n), Some(total), Some(percent)) =
                        (mark.count, mark.denominator, mark.value.as_f64())
                    else {
                        return false;
                    };
                    total > 0
                        && n <= total
                        && (percent - 100.0 * n as f64 / total as f64).abs() < 1e-8
                        && mark.section == data.marks[0].section
                }) =>
        {
            Some(Comparison::Rate)
        }
        _ => None,
    }
}

/// Preserve mark order, source evidence and table indexes. The inspector still
/// resolves the original finding rather than a presentation-only bar.
pub(super) fn count_chart(data: &ChartData) -> Option<ChartData> {
    let kind = comparison(data)?;
    let mut bars = data.clone();
    bars.kind = ChartKind::Bars;
    bars.comparison_labels = None;
    bars.unit = match kind {
        Comparison::Periods => "Records across both periods".to_owned(),
        Comparison::Rate => match data
            .unit
            .strip_suffix("(%)")
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(label) => format!("{label} · record count"),
            None => "Matching records".to_owned(),
        },
    };
    for mark in &mut bars.marks {
        mark.value = mark.count?.into();
        mark.comparison = None;
        if kind == Comparison::Periods {
            mark.count = None;
        }
    }
    Some(bars)
}

pub(super) fn studio_chart(
    data: &ChartData,
    finding: usize,
    width: f32,
    selected: Option<usize>,
    single: Option<usize>,
    open_inspector: bool,
    kit: &Kit,
) -> Option<El> {
    let action = MarkAction::Studio {
        single,
        open_inspector,
    };
    if let Some(single) = single {
        let mut filtered = data.clone();
        filtered.marks = vec![data.marks.get(single)?.clone()];
        chart_with_action(
            &filtered,
            finding,
            width,
            (selected == Some(single)).then_some(0),
            action,
            kit,
        )
    } else {
        chart_with_action(data, finding, width, selected, action, kit)
    }
}

/// Render chart marks whose snapshot-scoped indexes are resolved by the owning surface.
pub(crate) fn chart_with_selection(
    data: &ChartData,
    target: usize,
    width: f32,
    selected: Option<usize>,
    select: MarkSelection,
    kit: &Kit,
) -> Option<El> {
    chart_with_action(
        data,
        target,
        width,
        selected,
        MarkAction::Source(select),
        kit,
    )
}

fn chart_with_action(
    data: &ChartData,
    finding: usize,
    width: f32,
    selected: Option<usize>,
    action: MarkAction,
    kit: &Kit,
) -> Option<El> {
    if !(220.0..=1024.0).contains(&width) || !(1..=MAX_MARKS).contains(&data.marks.len()) {
        return None;
    }
    let marks = Marks {
        finding,
        selected,
        chart_count: Some(data.marks.len()),
        action,
        kit,
    };
    let plot_width = width - INSET * 2.0;
    let (label, plot) = match data.kind {
        ChartKind::Bars => ("Bar chart", horizontal(data, plot_width, &marks)?),
        ChartKind::Dots => ("Dot plot", horizontal(data, plot_width, &marks)?),
        ChartKind::Paired => ("Paired comparison", horizontal(data, plot_width, &marks)?),
        ChartKind::Line => ("Time series", ordered(data, plot_width, &marks)?),
        ChartKind::Points => ("Ordered observations", ordered(data, plot_width, &marks)?),
        ChartKind::Histogram => ("Histogram", histogram(data, plot_width, &marks)?),
        _ => return None,
    };
    let mut body = rune::col()
        .key(format!("analysis-chart-{finding}"))
        .role("group")
        .label(label)
        .focusable(!matches!(marks.action, MarkAction::None))
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .w_full()
        .min_w(0.0)
        .gap(5.0)
        .padding(INSET)
        .radius(6.0)
        .fill(kit.c.bg_deep);
    let axis = if data.kind == ChartKind::Histogram {
        "Records"
    } else {
        data.unit.as_str()
    };
    if !axis.is_empty() {
        body = body.child(quiet(axis, kit).wrap_anywhere());
    }
    body = body.child(plot);
    if let Some(mark) = selected.and_then(|index| data.marks.get(index)) {
        body = body.child(
            quiet(mark_description(mark, data), kit)
                .role("status")
                .wrap_anywhere(),
        );
    }
    Some(body)
}

fn horizontal(data: &ChartData, width: f32, marks: &Marks<'_>) -> Option<El> {
    let kit = marks.kit;
    let values: Vec<_> = data
        .marks
        .iter()
        .map(|mark| mark.value.as_f64())
        .collect::<Option<_>>()?;
    let mut domain_values = values.clone();
    for mark in &data.marks {
        match data.kind {
            ChartKind::Dots => domain_values.extend(numeric_bounds(mark).into_iter().flatten()),
            ChartKind::Paired => domain_values.push(mark.comparison.as_ref()?.as_f64()?),
            _ => {}
        }
    }
    let scale = Scale::fit(domain_values, data.kind == ChartKind::Bars)?;
    let label_width = (width * 0.27).clamp(64.0, 164.0);
    let value_width = if data.kind == ChartKind::Paired {
        (width * 0.27).clamp(78.0, 126.0)
    } else {
        (width * 0.18).clamp(56.0, 95.0)
    };
    let chart_width = width - label_width - value_width - 24.0;
    if chart_width < 88.0 {
        return None;
    }
    let mut body = rune::col().gap(3.0).w_full().min_w(0.0);
    if data.kind == ChartKind::Paired {
        let [before, after] = data.comparison_labels.as_ref()?;
        body = body.child(
            rune::row()
                .flex_wrap()
                .gap(10.0)
                .child(
                    quiet(format!("○ {before}"), kit)
                        .min_w(0.0)
                        .shrink()
                        .wrap_anywhere(),
                )
                .child(
                    quiet(format!("● {after}"), kit)
                        .min_w(0.0)
                        .shrink()
                        .wrap_anywhere(),
                ),
        );
    }
    if data.kind == ChartKind::Dots && data.marks.iter().any(|mark| mark.bounds.is_some()) {
        body = body.child(quiet("Vertical rules mark the outlier fences", kit));
    }
    let mut previous_section = None;
    for (index, (mark, value)) in data.marks.iter().zip(values).enumerate() {
        if mark.section.as_deref() != previous_section {
            if let Some(section) = &mark.section {
                body = body.child(heading(section, kit).wrap_anywhere());
            }
            previous_section = mark.section.as_deref();
        }
        let shape = horizontal_mark(mark, value, data.kind, scale, marks.ink(index), kit);
        let mut name = rune::col()
            .w(label_width)
            .min_w(0.0)
            .gap(1.0)
            .a11y_hidden()
            .child(
                rune::text(&mark.label)
                    .font(kit.ty.small)
                    .color(kit.c.text_base)
                    .truncate(),
            );
        if let Some(count) = coverage(mark) {
            name = name.child(quiet(count, kit).truncate());
        }
        let studio = matches!(marks.action, MarkAction::Studio { .. });
        let height = if studio && width >= 580.0 { 53.0 } else { 28.0 };
        let mut row = marks
            .button(index, mark_description(mark, data))
            .w_full()
            .min_h(height)
            .gap(6.0)
            .px(6.0)
            .center_y();
        if marks.selected == Some(index) {
            row = row.fill(kit.c.layer_02);
        }
        body = body.child(
            row.child(name)
                .child(rune::canvas(shape).size(chart_width, 24.0).a11y_hidden())
                .child(
                    rune::text(mark_value(mark, data.kind))
                        .font(kit.ty.small_medium)
                        .color(kit.c.text_base)
                        .align(Align::End)
                        .w(value_width)
                        .truncate()
                        .a11y_hidden(),
                ),
        );
    }
    let [low, middle, high] = scale.ticks();
    let mut ticks = rune::row()
        .w(chart_width)
        .min_w(0.0)
        .ml(label_width + 12.0)
        .justify_between()
        .child(quiet(number(low), kit));
    if chart_width >= 145.0 {
        ticks = ticks.child(quiet(number(middle), kit));
    }
    Some(body.child(ticks.child(quiet(number(high), kit))))
}

// The stroke widths remain in logical points when Rune stretches the track.
fn horizontal_mark(
    mark: &ChartMark,
    value: f64,
    kind: ChartKind,
    scale: Scale,
    ink: Color,
    kit: &Kit,
) -> Shape {
    let x = |value| 18.0 + scale.fraction(value) * 964.0;
    let target = x(value);
    let mut shape = Shape::new().view_box(1000.0, 24.0).line(
        [18.0, 12.0],
        [982.0, 12.0],
        1.0,
        LineCap::Butt,
        kit.c.border_base,
    );
    match kind {
        ChartKind::Bars => bar(shape, x(0.0), target, 8.0, 16.0, ink),
        ChartKind::Paired => {
            let before = mark.comparison.as_ref().and_then(Number::as_f64);
            if let Some(before) = before {
                let before = x(before);
                shape = shape.line([before, 12.0], [target, 12.0], 2.0, LineCap::Round, ink);
                shape = point(shape, [before, 12.0], 10.0, kit.c.text_muted);
                shape = point(shape, [before, 12.0], 6.0, kit.c.bg_deep);
            }
            point(shape, [target, 12.0], 8.0, ink)
        }
        _ => {
            if let Some(fences) = numeric_bounds(mark) {
                for fence in fences {
                    let point = x(fence);
                    shape = shape.line(
                        [point, 4.0],
                        [point, 20.0],
                        1.0,
                        LineCap::Butt,
                        kit.c.text_muted,
                    );
                }
            }
            point(shape, [target, 12.0], 8.0, ink)
        }
    }
}

fn bar(shape: Shape, left: f32, right: f32, top: f32, bottom: f32, ink: Color) -> Shape {
    if (right - left).abs() < f32::EPSILON || (bottom - top).abs() < f32::EPSILON {
        return shape;
    }
    shape.fill(
        vec![[left, top], [right, top], [right, bottom], [left, bottom]],
        ink,
    )
}

fn point(shape: Shape, at: [f32; 2], size: f32, ink: Color) -> Shape {
    shape.line(at, [at[0] + 0.01, at[1]], size, LineCap::Round, ink)
}

struct Plane {
    width: f32,
    height: f32,
    right: f32,
    bottom: f32,
    y_scale: Scale,
}

impl Plane {
    const LEFT: f32 = 57.0;
    const TOP: f32 = 13.0;

    fn new(width: f32, height: f32, y_scale: Scale) -> Self {
        Self {
            width,
            height,
            right: width - 31.0,
            bottom: height - 23.0,
            y_scale,
        }
    }

    fn x(&self, fraction: f32) -> f32 {
        Self::LEFT + fraction * (self.right - Self::LEFT)
    }

    fn y(&self, value: f64) -> f32 {
        self.bottom - self.y_scale.fraction(value) * (self.bottom - Self::TOP)
    }

    fn grid(&self, kit: &Kit) -> Shape {
        self.y_scale
            .ticks()
            .into_iter()
            .fold(Shape::new(), |shape, value| {
                let y = self.y(value);
                shape.line(
                    [Self::LEFT, y],
                    [self.right, y],
                    1.0,
                    LineCap::Butt,
                    kit.c.border_base,
                )
            })
    }

    fn view(&self, shape: Shape, kit: &Kit) -> El {
        let mut frame = rune::row().w(self.width).h(self.height).child(
            rune::canvas(shape)
                .size(self.width, self.height)
                .absolute(0.0, 0.0)
                .a11y_hidden(),
        );
        for value in self.y_scale.ticks() {
            frame = frame.child(
                rune::text(number(value))
                    .font(kit.ty.small)
                    .color(kit.c.text_muted)
                    .align(Align::End)
                    .w(Self::LEFT - 6.0)
                    .truncate()
                    .absolute(0.0, self.y(value) - 8.0),
            );
        }
        frame
    }

    fn x_label(&self, x: f32, label: &str, kit: &Kit) -> El {
        let label_width: f32 = 74.0;
        rune::text(label)
            .font(kit.ty.small)
            .color(kit.c.text_muted)
            .align(Align::Center)
            .w(label_width)
            .truncate()
            .absolute(
                (x - label_width * 0.5).clamp(Self::LEFT - 25.0, self.width - label_width),
                self.bottom + 6.0,
            )
    }
}

struct Observation<'a> {
    index: usize,
    position: i64,
    value: f64,
    mark: &'a ChartMark,
}

fn ordered(data: &ChartData, width: f32, marks: &Marks<'_>) -> Option<El> {
    let kit = marks.kit;
    let mut sections = BTreeMap::<Option<&str>, Vec<Observation<'_>>>::new();
    let mut ticks = BTreeMap::<i64, &str>::new();
    for (index, mark) in data.marks.iter().enumerate() {
        let position = mark.position?;
        let observation = Observation {
            index,
            position,
            value: mark.value.as_f64()?,
            mark,
        };
        ticks.entry(position).or_insert(&mark.label);
        sections
            .entry(mark.section.as_deref())
            .or_default()
            .push(observation);
    }
    if sections.len() > 4 {
        return None;
    }
    let scale = Scale::fit(sections.values().flatten().map(|item| item.value), false)?;
    let first = *ticks.first_key_value()?.0;
    let last = *ticks.last_key_value()?.0;
    let span = (i128::from(last) - i128::from(first)) as f64;
    let plane = Plane::new(
        width,
        if sections.len() == 1 { 166.0 } else { 114.0 },
        scale,
    );
    let projected_x = |position: i64| {
        let fraction = if span == 0.0 {
            0.5
        } else {
            ((i128::from(position) - i128::from(first)) as f64 / span) as f32
        };
        plane.x(fraction)
    };
    let mut body = rune::col().gap(5.0).w_full().min_w(0.0);
    for (section, mut observations) in sections {
        if let Some(section) = section {
            body = body.child(heading(section, kit));
        }
        observations.sort_by_key(|item| item.position);
        let projected = |item: &Observation<'_>| [projected_x(item.position), plane.y(item.value)];
        let mut shape = plane.grid(kit);
        if data.kind == ChartKind::Line {
            for pair in observations.windows(2) {
                let [older, newer] = pair else { continue };
                if newer.position.checked_sub(older.position) == Some(1) {
                    shape = shape.line(
                        projected(older),
                        projected(newer),
                        1.7,
                        LineCap::Round,
                        theme::hex(theme::ACCENT),
                    );
                }
            }
        }
        for item in &observations {
            let size = if marks.selected == Some(item.index) {
                9.0
            } else {
                6.5
            };
            shape = point(shape, projected(item), size, marks.ink(item.index));
        }
        let mut frame = plane.view(shape, kit);
        let mut last_tick = f32::NEG_INFINITY;
        for (&position, &label) in &ticks {
            let x = projected_x(position);
            if x - last_tick >= 76.0 && (position == last || projected_x(last) - x >= 76.0) {
                frame = frame.child(plane.x_label(x, label, kit));
                last_tick = x;
            }
        }
        for item in &observations {
            let [x, y] = projected(item);
            frame = frame.child(
                marks
                    .button(item.index, mark_description(item.mark, data))
                    .size(18.0, 18.0)
                    .absolute(x - 9.0, y - 9.0),
            );
        }
        body = body.child(frame);
    }
    if let Some(label) = &data.x_label {
        body = body.child(quiet(label, kit).wrap_anywhere());
    }
    Some(body)
}

fn histogram(data: &ChartData, width: f32, marks: &Marks<'_>) -> Option<El> {
    let kit = marks.kit;
    let mut bins = Vec::with_capacity(data.marks.len());
    for (index, mark) in data.marks.iter().enumerate() {
        let [low, high] = numeric_bounds(mark)?;
        let count = mark.value.as_f64()?;
        if high <= low || count < 0.0 || count.fract() != 0.0 {
            return None;
        }
        bins.push((low, high, count, index));
    }
    bins.sort_by(|left, right| left.0.total_cmp(&right.0));
    if bins.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return None;
    }
    let x_scale = Scale::fit(
        bins.iter().flat_map(|&(low, high, _, _)| [low, high]),
        false,
    )?;
    let y_scale = Scale::fit(bins.iter().map(|&(_, _, count, _)| count), true)?;
    let plane = Plane::new(width, 166.0, y_scale);
    let mut shape = plane.grid(kit);
    let mut targets = Vec::with_capacity(bins.len());
    for &(low, high, count, index) in &bins {
        let left = plane.x(x_scale.fraction(low));
        let right = plane.x(x_scale.fraction(high));
        if right - left < 3.0 {
            return None;
        }
        let top = plane.y(count);
        shape = bar(
            shape,
            left + 1.0,
            right - 1.0,
            top,
            plane.bottom,
            marks.ink(index),
        );
        let target_top = top.min(plane.bottom - 18.0);
        targets.push(
            marks
                .button(index, mark_description(&data.marks[index], data))
                .size(right - left, plane.bottom - target_top)
                .absolute(left, target_top),
        );
    }
    let mut frame = plane.view(shape, kit);
    let ticks = x_scale.ticks();
    for (index, value) in ticks.into_iter().enumerate() {
        if index != 1 || plane.right - Plane::LEFT >= 152.0 {
            frame =
                frame.child(plane.x_label(plane.x(x_scale.fraction(value)), &number(value), kit));
        }
    }
    frame = frame.children(targets);
    let label = data.x_label.as_deref().unwrap_or(&data.unit);
    Some(
        rune::col()
            .gap(5.0)
            .child(frame)
            .child(quiet(label, kit).wrap_anywhere()),
    )
}

struct Link<'a> {
    from: usize,
    to: usize,
    edge: &'a GraphEdge,
}

pub(crate) fn relationship_graph(
    nodes: &[GraphNode],
    edges: &[GraphEdge],
    finding: usize,
    width: f32,
    selected: Option<usize>,
    interactive: bool,
    kit: &Kit,
) -> Option<El> {
    graph_with_action(
        nodes,
        edges,
        width,
        Marks {
            finding,
            selected,
            action: if interactive {
                MarkAction::Product
            } else {
                MarkAction::None
            },
            chart_count: None,
            kit,
        },
        None,
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GraphSelection {
    Node(usize),
    Edge(usize),
}

type GraphSelectionHandler = Rc<dyn Fn(&mut State, GraphSelection, &str, &mut Tx)>;

/// Resolve node and edge indexes within the graph supplied by the owning surface.
pub(crate) fn graph_with_selection(
    nodes: &[GraphNode],
    edges: &[GraphEdge],
    target: usize,
    width: f32,
    selected: Option<GraphSelection>,
    select: GraphSelectionHandler,
    kit: &Kit,
) -> Option<El> {
    let edge_selected = match selected {
        Some(GraphSelection::Edge(index)) => Some(index),
        _ => None,
    };
    let edge_select = Rc::clone(&select);
    graph_with_action(
        nodes,
        edges,
        width,
        Marks {
            finding: target,
            selected: edge_selected,
            action: MarkAction::Source(Rc::new(move |state, index, key, tx| {
                edge_select(state, GraphSelection::Edge(index), key, tx);
            })),
            chart_count: None,
            kit,
        },
        Some((select, selected)),
    )
}

fn graph_with_action(
    nodes: &[GraphNode],
    edges: &[GraphEdge],
    width: f32,
    marks: Marks<'_>,
    node_selection: Option<(GraphSelectionHandler, Option<GraphSelection>)>,
) -> Option<El> {
    if !(260.0..=1024.0).contains(&width)
        || !(2..=10).contains(&nodes.len())
        || !(1..=nodes.len() + 2).contains(&edges.len())
    {
        return None;
    }
    let ids: BTreeMap<_, _> = nodes
        .iter()
        .enumerate()
        .map(|(i, node)| (&node.id, i))
        .collect();
    if ids.len() != nodes.len() {
        return None;
    }
    let mut known = BTreeSet::new();
    let mut links = Vec::with_capacity(edges.len());
    for edge in edges {
        let from = *ids.get(&edge.from)?;
        let to = *ids.get(&edge.to)?;
        if from == to || !known.insert((from.min(to), from.max(to))) {
            return None;
        }
        links.push(Link { from, to, edge });
    }

    let Marks {
        finding,
        selected,
        kit,
        ..
    } = marks;
    let plot_width = width - INSET * 2.0;
    let layout = GraphLayout::new(plot_width, nodes.len(), &links)?;
    let mut shape = Shape::new();
    let mut buttons = Vec::with_capacity(edges.len());
    let mut occupied = Vec::with_capacity(edges.len());
    for (index, link) in links.iter().enumerate() {
        let [from, to] = layout.endpoints(link);
        let marker = [0.5, 0.36, 0.64, 0.24, 0.76]
            .into_iter()
            .map(|fraction| interpolate(from, to, fraction))
            .find(|&at| occupied.iter().all(|&other| distance(at, other) >= 22.0))?;
        occupied.push(marker);
        let (_, ink) = relationship_style(link.edge.kind);
        let active = selected == Some(index);
        shape = link_stroke(
            shape,
            from,
            to,
            link.edge.kind,
            ink,
            if active { 2.7 } else { 1.5 },
        );
        let label = link_label(link, nodes);
        buttons.push(
            marks
                .button(index, label)
                .size(20.0, 20.0)
                .absolute(marker[0] - 10.0, marker[1] - 10.0)
                .center()
                .child(
                    rune::row()
                        .size(8.0, 8.0)
                        .radius(4.0)
                        .fill(if active { ink } else { kit.c.bg_deep })
                        .border(1.5, ink)
                        .a11y_hidden(),
                ),
        );
    }
    let mut frame = rune::row().size(plot_width, layout.height).child(
        rune::canvas(shape)
            .size(plot_width, layout.height)
            .absolute(0.0, 0.0)
            .a11y_hidden(),
    );
    for (index, (node, &[x, y])) in nodes.iter().zip(&layout.centers).enumerate() {
        let mut target = rune::row()
            .size(layout.node_width, GraphLayout::NODE_HEIGHT)
            .absolute(
                x - layout.node_width * 0.5,
                y - GraphLayout::NODE_HEIGHT * 0.5,
            )
            .center()
            .px(5.0)
            .radius(5.0)
            .fill(kit.c.layer_02)
            .border(1.0, kit.c.border_base)
            .child(rune::text(&node.label).font(kit.ty.small).truncate());
        if let Some((select, selected)) = &node_selection {
            let node = GraphSelection::Node(index);
            let key = format!("source-graph-{finding}-node-{index}");
            let select = Rc::clone(select);
            target = target
                .role("button")
                .key(key.clone())
                .help(format!("Inspect {}", nodes[index].label))
                .focusable(true)
                .checked(*selected == Some(node))
                .focus_ring(2.0, 2.0, kit.c.border_focus)
                .on_press_tx(move |state: &mut State, tx| select(state, node, &key, tx));
        }
        frame = frame.child(target);
    }
    let mut legend = rune::row().gap(10.0).flex_wrap();
    for kind in [
        GraphEdgeKind::Recorded,
        GraphEdgeKind::SharedAttribute,
        GraphEdgeKind::Candidate,
    ] {
        if edges.iter().any(|edge| edge.kind == kind) {
            let (label, ink) = relationship_style(kind);
            let swatch = link_stroke(Shape::new(), [0.0, 5.0], [23.0, 5.0], kind, ink, 1.5);
            legend = legend.child(
                rune::row()
                    .gap(5.0)
                    .center_y()
                    .child(rune::canvas(swatch).size(24.0, 10.0).a11y_hidden())
                    .child(quiet(label, kit)),
            );
        }
    }
    let mut body = rune::col()
        .key(format!("analysis-graph-{finding}"))
        .role("group")
        .label("Relationship preview")
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .padding(INSET)
        .radius(6.0)
        .fill(kit.c.bg_deep)
        .child(quiet(
            format!(
                "{} nodes · {} relationships in preview",
                nodes.len(),
                edges.len()
            ),
            kit,
        ))
        .child(legend)
        .child(frame.children(buttons));
    if let Some(link) = selected.and_then(|index| links.get(index)) {
        body = body.child(
            quiet(link_label(link, nodes), kit)
                .role("status")
                .wrap_anywhere(),
        );
    }
    Some(body)
}

fn link_label(link: &Link<'_>, nodes: &[GraphNode]) -> String {
    relationship_label(
        link.edge.kind,
        &nodes[link.from].label,
        &nodes[link.to].label,
    )
}

pub(super) fn relationship_label(kind: GraphEdgeKind, from: &str, to: &str) -> String {
    let separator = if kind == GraphEdgeKind::Recorded {
        "→"
    } else {
        "↔"
    };
    let (label, _) = relationship_style(kind);
    format!("{from} {separator} {to} · {label}")
}

fn relationship_style(kind: GraphEdgeKind) -> (&'static str, Color) {
    match kind {
        GraphEdgeKind::Recorded => ("Recorded", StatusTone::Cyan.fg()),
        GraphEdgeKind::SharedAttribute => ("Shared attribute", StatusTone::Info.fg()),
        GraphEdgeKind::Candidate => ("Candidate", StatusTone::Warn.fg()),
        _ => ("Relationship", StatusTone::Neutral.fg()),
    }
}

struct GraphLayout {
    centers: Vec<[f32; 2]>,
    two_columns: bool,
    node_width: f32,
    height: f32,
}

impl GraphLayout {
    const NODE_HEIGHT: f32 = 30.0;

    fn new(width: f32, count: usize, links: &[Link<'_>]) -> Option<Self> {
        let (mut sources, mut targets) = (BTreeSet::new(), BTreeSet::new());
        for link in links {
            sources.insert(link.from);
            targets.insert(link.to);
        }
        if sources.union(&targets).count() != count {
            return None;
        }
        let node_width = (width * 0.32).clamp(77.0, 151.0);
        let (centers, height) = if sources.is_disjoint(&targets) {
            let rows = sources.len().max(targets.len());
            let height = (rows as f32 * 40.0 + 12.0).max(118.0);
            let mut centers = vec![[0.0, 0.0]; count];
            for (column, x) in [
                (sources, node_width * 0.5 + 4.0),
                (targets, width - node_width * 0.5 - 4.0),
            ] {
                let step = height / (column.len() + 1) as f32;
                for (row, index) in column.into_iter().enumerate() {
                    centers[index] = [x, step * (row + 1) as f32];
                }
            }
            return Some(Self {
                centers,
                two_columns: true,
                node_width,
                height,
            });
        } else {
            let height = (count as f32 * 22.0 + 42.0).max(148.0);
            let radius_x = (width - node_width) * 0.5 - 4.0;
            let radius_y = (height - Self::NODE_HEIGHT) * 0.5 - 4.0;
            let centers: Vec<_> = (0..count)
                .map(|index| {
                    let angle = std::f32::consts::TAU * index as f32 / count as f32;
                    [
                        width * 0.5 + radius_x * angle.sin(),
                        height * 0.5 - radius_y * angle.cos(),
                    ]
                })
                .collect();
            for (index, &point) in centers.iter().enumerate() {
                if centers[..index].iter().any(|other| {
                    (point[0] - other[0]).abs() < node_width + 4.0
                        && (point[1] - other[1]).abs() < Self::NODE_HEIGHT + 4.0
                }) {
                    return None;
                }
            }
            (centers, height)
        };
        Some(Self {
            centers,
            two_columns: false,
            node_width,
            height,
        })
    }

    fn endpoints(&self, link: &Link<'_>) -> [[f32; 2]; 2] {
        let (from, to) = (self.centers[link.from], self.centers[link.to]);
        if self.two_columns {
            return [
                [from[0] + self.node_width * 0.5, from[1]],
                [to[0] - self.node_width * 0.5, to[1]],
            ];
        }
        let delta = [(to[0] - from[0]).abs(), (to[1] - from[1]).abs()];
        let trim = (self.node_width * 0.5 / delta[0]).min(Self::NODE_HEIGHT * 0.5 / delta[1]);
        [interpolate(from, to, trim), interpolate(to, from, trim)]
    }
}

fn interpolate(from: [f32; 2], to: [f32; 2], fraction: f32) -> [f32; 2] {
    [
        from[0] + (to[0] - from[0]) * fraction,
        from[1] + (to[1] - from[1]) * fraction,
    ]
}

fn distance(from: [f32; 2], to: [f32; 2]) -> f32 {
    (from[0] - to[0]).hypot(from[1] - to[1])
}

fn link_stroke(
    mut shape: Shape,
    from: [f32; 2],
    to: [f32; 2],
    kind: GraphEdgeKind,
    ink: Color,
    width: f32,
) -> Shape {
    let length = distance(from, to);
    if length < 1.0 {
        return shape;
    }
    let (dash, gap) = match kind {
        GraphEdgeKind::SharedAttribute => (1.5, 4.0),
        GraphEdgeKind::Candidate => (6.0, 4.0),
        _ => (length, 0.0),
    };
    let mut start = 0.0;
    while start < length {
        shape = shape.line(
            interpolate(from, to, start / length),
            interpolate(from, to, (start + dash).min(length) / length),
            width,
            LineCap::Butt,
            ink,
        );
        start += dash + gap;
    }
    if kind == GraphEdgeKind::Recorded && length > 8.0 {
        let base = interpolate(to, from, 7.0 / length);
        let normal = [
            3.0 * (to[1] - from[1]) / length,
            3.0 * (from[0] - to[0]) / length,
        ];
        shape = shape.fill(
            vec![
                to,
                [base[0] + normal[0], base[1] + normal[1]],
                [base[0] - normal[0], base[1] - normal[1]],
            ],
            ink,
        );
    }
    shape
}

#[cfg(test)]
mod comparison_tests {
    use super::*;

    #[test]
    fn rate_comparison_preserves_mark_order_coverage_and_evidence() {
        let marks = [("Harbor", 12, 12, 100), ("Hill", 20, 8, 40)]
            .into_iter()
            .enumerate()
            .map(|(row, (route, percent, count, total))| {
                let mut mark = ChartMark::new(route, percent.into());
                mark.count = Some(count);
                mark.denominator = Some(total);
                mark.table_row = Some(row);
                mark.evidence.push(route.into());
                mark
            })
            .collect();
        let mut chart = ChartData::new(ChartKind::Bars, "Late (%)", marks);
        let bars = count_chart(&chart).unwrap();
        assert_eq!(bars.unit, "Late · record count");
        assert_eq!(bars.marks[0].value.as_u64(), Some(12));
        assert_eq!(bars.marks[1].value.as_u64(), Some(8));
        assert_eq!(bars.marks[1].denominator, Some(40));
        assert_eq!(bars.marks[1].table_row, Some(1));
        assert_eq!(bars.marks[1].evidence, chart.marks[1].evidence);
        assert_eq!(chart.marks[1].value.as_u64(), Some(20));
        chart.unit = "Mean duration".to_owned();
        assert!(count_chart(&chart).is_none());
        chart.unit = "Late (%)".to_owned();
        for invalid in [None, Some(0), Some(7), Some(80)] {
            chart.marks[1].denominator = invalid;
            assert!(count_chart(&chart).is_none());
        }
    }

    #[test]
    fn paired_counts_are_not_per_period_values() {
        let mut mark = ChartMark::new("North", 72.into());
        mark.comparison = Some(54.into());
        mark.count = Some(12000);
        let mut south = mark.clone();
        south.label = "South".to_owned();
        let mut chart = ChartData::new(ChartKind::Paired, "minutes", vec![mark, south]);
        assert!(count_chart(&chart).is_none());
        chart.comparison_labels = Some(["Aug 17".into(), "Aug 24".into()]);
        let bars = count_chart(&chart).unwrap();
        assert_eq!(bars.kind, ChartKind::Bars);
        assert_eq!(bars.unit, "Records across both periods");
        assert!(bars.comparison_labels.is_none());
        assert!(bars.marks[0].comparison.is_none());
        assert_eq!(bars.marks[0].value.as_u64(), Some(12000));
        chart.marks[1].count = None;
        assert!(count_chart(&chart).is_none());
    }
}
