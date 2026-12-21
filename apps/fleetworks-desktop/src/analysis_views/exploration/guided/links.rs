//! One candidate pair, with a selectable path through each recorded match.
use super::*;
use rune::{Cursor, LineCap, Path, Shape};

struct Pair<'a> {
    records: [&'a str; 2],
    matches: Vec<(String, String)>,
}

fn field_name(field: &str) -> String {
    let mut label = field.replace('_', " ");
    if let Some(initial) = label.get_mut(..1) {
        initial.make_ascii_uppercase();
    }
    label
}

fn pair(finding: &Finding) -> Option<Pair<'_>> {
    let pair = match finding.data.as_ref()? {
        FindingData::Table { columns, rows }
            if columns.as_slice() == ["Field", "First record", "Second record", "Review"] =>
        {
            let [first, second] = finding.evidence.as_slice() else {
                return None;
            };
            let matches = rows
                .iter()
                .filter_map(|row| {
                    let [field, left, _, status] = row.as_slice() else {
                        return None;
                    };
                    // Honor the comparison receipt, never infer a match from truncated text.
                    (status == "Shared value").then(|| (field_name(field), left.clone()))
                })
                .collect();
            Pair {
                records: [first, second],
                matches,
            }
        }
        FindingData::Graph { nodes, edges } => {
            if edges
                .iter()
                .any(|edge| edge.kind != GraphEdgeKind::SharedAttribute)
            {
                return None;
            }
            let rows: Vec<_> = nodes
                .iter()
                .filter(|node| edges.iter().any(|edge| edge.from == node.id))
                .collect();
            let [first, second] = rows.as_slice() else {
                return None;
            };
            // Larger neighborhoods and incomplete paths belong in the general graph.
            let mut matches = Vec::new();
            for node in nodes
                .iter()
                .filter(|node| node.id != first.id && node.id != second.id)
            {
                if !rows.iter().all(|row| {
                    edges
                        .iter()
                        .any(|edge| edge.from == row.id && edge.to == node.id)
                }) {
                    return None;
                }
                let (field, value) = node
                    .label
                    .split_once(" = ")
                    .unwrap_or((&node.id, &node.label));
                matches.push((field_name(field), value.to_owned()));
            }
            if edges.len() != matches.len() * 2 {
                return None;
            }
            Pair {
                records: [&first.label, &second.label],
                matches,
            }
        }
        _ => return None,
    };
    (!pair.matches.is_empty()).then_some(pair)
}

// Keep original evidence indices when a shared attribute has two edges or
// an unmatched row precedes the first shared field.
pub(super) fn source_indices(finding: &Finding) -> Vec<usize> {
    match &finding.data {
        Some(FindingData::Table { rows, .. }) => rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| (row.len() == 4 && row[3] == "Shared value").then_some(i))
            .collect(),
        Some(FindingData::Graph { nodes, edges }) => nodes
            .iter()
            .filter_map(|node| edges.iter().position(|edge| edge.to == node.id))
            .collect(),
        _ => Vec::new(),
    }
}

pub(super) fn matching_path(finding: &Finding, mark: usize) -> Option<usize> {
    let FindingData::Graph { edges, .. } = finding.data.as_ref()? else {
        return None;
    };
    let target = &edges.get(mark)?.to;
    source_indices(finding)
        .into_iter()
        .position(|i| &edges[i].to == target)
}

pub(super) fn options(finding: &Finding) -> Vec<(String, String)> {
    pair(finding).map_or_else(Vec::new, |pair| pair.matches)
}

const ACTIVE: &str = "#43E7DF";
const INACTIVE: &str = "#6387AA";

fn choice(node: El, index: usize, label: String, active: bool, kit: &Kit) -> El {
    node.key(format!("studio-link-{index}"))
        .role("button")
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .cursor(Cursor::Pointer)
        .hover(kit.c.hover)
        .press(kit.c.pressed)
        .checked(active)
        .label(label.clone())
        .help(label)
        .on_press_tx(pick(index))
}

fn caption(label: &str, size: f32, color: &str, kit: &Kit) -> El {
    rune::text(label)
        .font(rune::TextStyle {
            size,
            line_height: 20.0,
            ..kit.ty.small
        })
        .color(hex(color))
        .truncate()
}

fn stacked(pair: &Pair<'_>, selected: usize, kit: &Kit) -> El {
    let record = |label: &str| {
        rune::row()
            .h(40.0)
            .w_full()
            .center()
            .child(caption(label, 14.0, "#EEF4FC", kit))
    };
    let mut stack = rune::col()
        .w_full()
        .padding(5.0)
        .child(record(pair.records[0]));
    for (i, (field, value)) in pair.matches.iter().enumerate() {
        let active = i == selected;
        let label = format!("↳   {field}   ·   {value}");
        let node = rune::row()
            .w_full()
            .h(37.0)
            .center()
            .px(6.0)
            .radius(7.0)
            .fill(hex(if active { "#103337" } else { "#0A121D" }))
            .child(caption(
                &label,
                13.0,
                if active { ACTIVE } else { "#EEF4FC" },
                kit,
            ));
        stack = stack.child(choice(node, i, label, active, kit));
    }
    stack.child(record(pair.records[1]))
}

fn arc(a: [f32; 2], b: [f32; 2]) -> Path {
    let mid = (a[0] + b[0]) * 0.5;
    Path::new().move_to(a).cubic_to([mid, a[1]], [mid, b[1]], b)
}

fn diagram(pair: &Pair<'_>, selected: usize, width: f32, kit: &Kit) -> El {
    let spacing = 66.0;
    let span = (pair.matches.len() - 1) as f32 * spacing;
    let height = (span + 94.0).max(194.0);
    let middle = height * 0.5;
    let margin = width * 0.039;
    let node_width = (width * 0.24).min(210.0);
    let center_left = (width - node_width) * 0.5;
    let point = |index: usize| middle - span * 0.5 + spacing * index as f32;
    let node = |x, y: f32, label: &str, ink| {
        rune::row()
            .size(node_width, 45.0)
            .absolute(x, y - 22.5)
            .center()
            .px(6.0)
            .radius(10.0)
            .fill(hex("#142536"))
            .border(1.0, hex(ink))
            .child(caption(label, 15.0, "#D5E1EF", kit))
    };
    let mut lines = Shape::new();
    // Paint the selected path last so its endpoints stay visible.
    for i in (0..pair.matches.len())
        .filter(|&i| i != selected)
        .chain([selected])
    {
        let (weight, color) = if i == selected {
            (3.0, ACTIVE)
        } else {
            (1.5, INACTIVE)
        };
        for path in [
            arc([margin + node_width, middle], [center_left, point(i)]),
            arc(
                [center_left + node_width, point(i)],
                [width - margin - node_width, middle],
            ),
        ] {
            lines = lines.stroke_path(&path, weight, LineCap::Butt, hex(color));
        }
    }
    let mut plot = rune::row()
        .size(width, height)
        .child(
            rune::canvas(lines)
                .size(width, height)
                .absolute(0.0, 0.0)
                .a11y_hidden(),
        )
        .child(node(margin, middle, pair.records[0], ACTIVE))
        .child(node(
            width - margin - node_width,
            middle,
            pair.records[1],
            ACTIVE,
        ));
    for (i, (field, value)) in pair.matches.iter().enumerate() {
        let active = i == selected;
        let button = node(
            center_left,
            point(i),
            value,
            if active { ACTIVE } else { INACTIVE },
        );
        plot = plot.child(choice(button, i, format!("{field}: {value}"), active, kit));
    }
    plot
}

pub(super) fn graph(finding: &Finding, selected: usize, width: f32, kit: &Kit) -> El {
    let Some(pair) = pair(finding) else {
        return rune::col();
    };
    let selected = selected.min(pair.matches.len() - 1);
    rune::col()
        .w_full()
        .radius(10.0)
        .border(1.0, hex("#233348"))
        .fill(hex("#0A121D"))
        .child(if width < 700.0 {
            stacked(&pair, selected, kit)
        } else {
            diagram(&pair, selected, width - 2.0, kit)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fleetworks_contracts::analysis::{GraphEdge, GraphNode, Verification};

    fn finding(data: FindingData) -> Finding {
        let mut finding = Finding::new(
            "Pair".into(),
            "Inspect both rows".into(),
            "Compare attributes".into(),
            Verification::Inferred,
        );
        finding.data = Some(data);
        finding.evidence = vec!["row/1".into(), "row/2".into()];
        finding
    }

    #[test]
    fn only_confirmed_shared_fields_appear_even_when_previews_match() {
        let candidate = finding(FindingData::Table {
            columns: ["Field", "First record", "Second record", "Review"]
                .map(String::from)
                .to_vec(),
            rows: [
                ["id", "A…", "A…", "Different values"],
                ["website", "site.test", "site.test", "Shared value"],
                ["contact", "—", "—", "Missing value"],
            ]
            .map(|row| row.map(String::from).to_vec())
            .to_vec(),
        });
        assert_eq!(
            options(&candidate),
            vec![("Website".into(), "site.test".into())]
        );
    }

    #[test]
    fn a_shared_path_requires_both_memberships() {
        let candidate = |second_kind| {
            finding(FindingData::Graph {
                nodes: [
                    ("attribute/0", "city = Norfolk"),
                    ("row/1", "First"),
                    ("row/2", "Second"),
                ]
                .map(|(id, label)| GraphNode::new(id.into(), label.into()))
                .to_vec(),
                edges: vec![
                    GraphEdge::new(
                        "row/1".into(),
                        "attribute/0".into(),
                        GraphEdgeKind::SharedAttribute,
                    ),
                    GraphEdge::new("row/2".into(), "attribute/0".into(), second_kind),
                ],
            })
        };
        assert_eq!(
            options(&candidate(GraphEdgeKind::SharedAttribute)),
            vec![("City".into(), "Norfolk".into())]
        );
        assert!(options(&candidate(GraphEdgeKind::Candidate)).is_empty());
    }
}
