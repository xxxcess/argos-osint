//! Trace the published memberships without projecting row-to-row matches.
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::GraphEdge;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::GraphNode;
use rune::Cursor;
use rune::El;
use rune::LineCap;
use rune::Path;
use rune::Shape;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::theme;
use crate::theme::hex;
use crate::views::quiet;

const PAGE: usize = 6;
const GOLD: &str = theme::MOLTEN_ACCENT;

pub(super) fn len(finding: &Finding) -> usize {
    match &finding.data {
        Some(FindingData::Graph { edges, .. }) => edges.len(),
        Some(FindingData::Table { rows, .. }) => rows.len(),
        _ => 0,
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
    let body = match &finding.data {
        Some(FindingData::Graph { nodes, edges }) if !edges.is_empty() => {
            graph(nodes, edges, cursor, width, preferences, kit)
        }
        Some(FindingData::Table { columns, rows }) if !rows.is_empty() && !columns.is_empty() => {
            table(columns, rows, cursor, width, kit)
        }
        _ => quiet("No published links or rows.", kit),
    };
    if preferences.reduced_motion {
        body.instant_changes()
    } else {
        body.animated_changes()
    }
}

fn caption(label: &str, ink: &str, kit: &Kit) -> El {
    rune::text(label)
        .font(kit.ty.small)
        .color(hex(ink))
        .min_w(0.0)
        .truncate()
}

fn mark(node: El, index: usize, label: String, selected: bool, kit: &Kit) -> El {
    node.key(format!("analysis-atlas-mark-{index}"))
        .role("button")
        .checked(selected)
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .cursor(Cursor::Pointer)
        .hover(kit.c.hover)
        .press(kit.c.pressed)
        .label(label.clone())
        .help(label)
        .on_press_tx(super::pick(index))
}

fn kind(edge: &GraphEdge) -> &'static str {
    match edge.kind {
        GraphEdgeKind::SharedAttribute => "Shared value",
        GraphEdgeKind::Recorded => "Recorded",
        _ => "Unconfirmed",
    }
}

fn arc(a: [f32; 2], b: [f32; 2]) -> Path {
    let mid = (a[0] + b[0]) * 0.5;
    Path::new().move_to(a).cubic_to([mid, a[1]], [mid, b[1]], b)
}

// Deduplicate by ID, preserving first appearance. Identical previews may be distinct nodes.
fn endpoints<'a>(page: &'a [GraphEdge], left: bool) -> Vec<&'a str> {
    let mut ids = Vec::new();
    for edge in page {
        let id = if left {
            edge.from.as_str()
        } else {
            edge.to.as_str()
        };
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

fn graph(
    nodes: &[GraphNode],
    edges: &[GraphEdge],
    cursor: usize,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let start = cursor / PAGE * PAGE;
    let page = &edges[start..edges.len().min(start + PAGE)];
    let selected = cursor - start;
    let left = endpoints(page, true);
    let right = endpoints(page, false);
    let height = (page.len() as f32 * 39.0 + 12.0).max(126.0);
    let center = width / 2.0;
    let badge = if width < 420.0 { 38.0 } else { 116.0 };
    let side = ((width - badge) * 0.31).clamp(12.0, 280.0);
    let y = |i: usize, n: usize| {
        let pitch = ((height - 12.0) / n as f32).min(65.0);
        height / 2.0 + (i as f32 - (n - 1) as f32 / 2.0) * pitch
    };
    let position = |ids: &[&str], id: &str| {
        let index = ids.iter().position(|key| *key == id).unwrap_or_default();
        y(index, ids.len())
    };
    let label = |id: &str| {
        nodes
            .iter()
            .find(|node| node.id == id)
            .map(|node| node.label.as_str())
            .unwrap_or("Unknown endpoint")
    };
    let trace = |i: usize, shape: Shape, thickness, ink| {
        let edge = &page[i];
        let middle = y(i, page.len());
        let source = [side, position(&left, &edge.from)];
        let target = [width - side, position(&right, &edge.to)];
        shape
            .stroke_path(
                &arc(source, [center - badge / 2.0, middle]),
                thickness,
                LineCap::Round,
                hex(ink),
            )
            .stroke_path(
                &arc([center + badge / 2.0, middle], target),
                thickness,
                LineCap::Round,
                hex(ink),
            )
    };
    let mut network = Shape::new();
    for i in 0..page.len() {
        network = trace(i, network, 1.7, theme::ACCENT_DEEP);
    }
    let layer = |shape| {
        rune::canvas(shape)
            .size(width, height)
            .absolute(0.0, 0.0)
            .a11y_hidden()
    };
    let highlight = trace(selected, Shape::new(), 3.0, GOLD);
    let mut plot = rune::row().size(width, height).child(layer(network)).child(
        layer(highlight)
            .key(format!("analysis-atlas-trace-{cursor}"))
            .transition(if preferences.reduced_motion {
                rune::Transition::none()
            } else {
                rune::Transition::opacity()
            }),
    );
    for (ids, x, active) in [
        (&left, 6.0, &page[selected].from),
        (&right, width - side, &page[selected].to),
    ] {
        for (index, &id) in ids.iter().enumerate() {
            let chosen = id == active.as_str();
            let ink = if chosen { GOLD } else { theme::ACCENT };
            let surface = if chosen {
                theme::MOLTEN_SELECTION
            } else {
                theme::SELECTION_SURFACE
            };
            let text = label(id);
            plot = plot.child(
                rune::row()
                    .size(side - 6.0, 32.0)
                    .absolute(x, y(index, ids.len()) - 16.0)
                    .center()
                    .px(6.0)
                    .radius(8.0)
                    .fill(hex(surface))
                    .border(if chosen { 1.6 } else { 1.0 }, hex(ink))
                    .child(caption(text, theme::TEXT_PRIMARY, kit).help_when_truncated(text)),
            );
        }
    }
    for (i, edge) in page.iter().enumerate() {
        let index = start + i;
        let chosen = i == selected;
        let number = index + 1;
        let title = if width < 420.0 {
            number.to_string()
        } else {
            format!("{number}  {}", kind(edge))
        };
        let name = format!(
            "Link {number} · {} · {} · {}",
            label(&edge.from),
            kind(edge),
            label(&edge.to)
        );
        let tag = rune::row()
            .size(badge, 30.0)
            .absolute(center - badge / 2.0, y(i, page.len()) - 15.0)
            .center()
            .radius(15.0)
            .border(1.0, hex(if chosen { GOLD } else { theme::BORDER_CONTROL }))
            .fill(hex(if chosen { GOLD } else { theme::SURFACE_RAISED }))
            .child(caption(
                &title,
                if chosen {
                    theme::ON_ACCENT
                } else {
                    theme::TEXT_PRIMARY
                },
                kit,
            ));
        plot = plot.child(mark(tag, index, name, chosen, kit));
    }
    if width < 420.0 {
        rune::col()
            .w_full()
            .child(quiet(kind(&page[selected]), kit))
            .child(plot)
    } else {
        plot
    }
}

fn table(columns: &[String], rows: &[Vec<String>], cursor: usize, width: f32, kit: &Kit) -> El {
    let path = columns == ["Path"];
    let counts = columns == ["Field", "Shared value", "Rows"];
    let count = |row: &[String]| row.get(2)?.parse::<usize>().ok();
    let maximum = counts
        .then(|| rows.iter().filter_map(|row| count(row)).max())
        .flatten();
    let start = cursor / PAGE * PAGE;
    let mut plot = rune::col().w_full().gap(3.0);
    let cells = |values: &[String], ink| {
        let mut group = rune::row().w(0.0).grow(1.0).min_w(0.0).gap(6.0);
        for value in values {
            group = group.child(
                caption(value, ink, kit)
                    .w(0.0)
                    .grow(1.0)
                    .help_when_truncated(value),
            );
        }
        group
    };
    plot = plot.child(
        rune::row()
            .w_full()
            .h(24.0)
            .center_y()
            .px(8.0)
            .gap(8.0)
            .child(caption("#", theme::TEXT_SECONDARY, kit).w(30.0))
            .child(cells(columns, theme::TEXT_SECONDARY)),
    );
    for (index, row) in rows.iter().enumerate().skip(start).take(PAGE) {
        let chosen = index == cursor;
        let ink = if chosen { GOLD } else { theme::ACCENT };
        let mut band = rune::row()
            .w_full()
            .h(34.0)
            .radius(6.0)
            .center_y()
            .px(8.0)
            .gap(8.0)
            .fill(hex(if chosen {
                theme::MOLTEN_SELECTION
            } else {
                theme::SURFACE_RAISED
            }));
        if let (Some(n), Some(max)) = (count(row), maximum.filter(|&m| m > 0)) {
            band = band.child(
                rune::row()
                    .absolute(0.0, 31.0)
                    .size(width * n as f32 / max as f32, 3.0)
                    .radius(1.5)
                    .fill(hex(ink))
                    .a11y_hidden(),
            );
        }
        let number = (index + 1).to_string();
        let mut pin = rune::row().size(30.0, 28.0).center();
        if path {
            pin = pin.radius(14.0).border(1.0, hex(ink));
            if index > start {
                band = band.child(
                    rune::row()
                        .absolute(22.0, -7.0)
                        .size(2.0, 10.0)
                        .fill(hex(ink))
                        .a11y_hidden(),
                );
            }
        }
        let node = band
            .child(pin.child(caption(&number, ink, kit)))
            .child(cells(row, theme::TEXT_PRIMARY));
        let summary = columns
            .iter()
            .zip(row)
            .map(|(field, value)| format!("{field} {value}"))
            .collect::<Vec<_>>()
            .join(" · ");
        plot = plot.child(mark(
            node,
            index,
            format!("Row {number} · {summary}"),
            chosen,
            kit,
        ));
    }
    plot
}
