//! Ground the selected cloud in the same observations as its source inspector.
//! Only verified, unfilled word sequences are shared between repaints.

mod decoder;

use super::model::{Analysis, Group};
use super::Observation;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Evidence {
    #[default]
    General,
    Present(u64),
    DistinctMinimum(u64),
    Chart {
        finding: usize,
        section: Option<String>,
        unit: String,
        line: bool,
        position: Option<i64>,
    },
    Vigil,
}

fn render(prompt: &str, slots: &[(&str, String)]) -> Option<String> {
    let mut result = String::new();
    for &word in decoder::words(prompt)? {
        if word == "." {
            result.push('.');
            continue;
        }
        if !result.is_empty() {
            result.push(' ');
        }
        if word.bytes().all(|b| b.is_ascii_uppercase()) {
            let (_, value) = slots.iter().find(|(name, _)| *name == word)?;
            result.push_str(value);
        } else {
            result.push_str(word);
        }
    }
    Some(result)
}

fn short(label: &str) -> bool {
    let allowed = |c: char| c.is_alphanumeric() || " _-/".contains(c);
    !label.trim().is_empty() && label.chars().count() <= 20 && label.chars().all(allowed)
}

fn label(row: &Observation) -> Option<String> {
    short(&row.label).then(|| format!("“{}”", row.label))
}

fn column(row: &Observation, other: Option<&Observation>) -> Option<String> {
    let (kind, token, noun, count) = match row.evidence {
        Evidence::Present(n) => ("present", "POPULATED", "populated cell", n),
        Evidence::DistinctMinimum(n) => ("distinct", "DISTINCT", "distinct value", n),
        _ => return None,
    };
    let plural = |n| format!("{n} {noun}{}", if n == 1 { "" } else { "s" });
    let name = label(row).unwrap_or_else(|| "This field".into());
    let mut slots = vec![("FIELD", name), (token, plural(count))];
    if let Some(peer) = other.filter(|r| r.label != row.label) {
        let prior = match (&row.evidence, &peer.evidence) {
            (Evidence::Present(_), Evidence::Present(n)) => Some(plural(*n)),
            (Evidence::DistinctMinimum(_), Evidence::DistinctMinimum(n)) => Some(plural(*n)),
            _ => None,
        };
        if let (Some(name), Some(value)) = (label(peer), prior) {
            slots.extend([("MATCH", name), ("PRIOR", value)]);
            return render(&format!("column {kind} multiple"), &slots);
        }
    }
    render(&format!("column {kind} single"), &slots)
}

fn has_id(row: &Observation) -> bool {
    let id = row.identity.as_deref().unwrap_or_default();
    !id.trim().is_empty()
}

fn number(row: &Observation) -> Option<f64> {
    row.value.filter(|v| v.is_finite() && v.abs() < 9e15)
}

fn change(prompt: &str, prior: f64, value: f64, unit: &str) -> Option<String> {
    let direction = if value > prior {
        "higher"
    } else if value < prior {
        "lower"
    } else {
        "equal"
    };
    let slots = [
        ("VALUE", value.to_string()),
        ("PRIOR", prior.to_string()),
        ("UNIT", unit.to_owned()),
    ];
    render(&format!("{prompt} {direction}"), &slots)
}

fn chart(row: &Observation, other: Option<&Observation>) -> Option<String> {
    let Evidence::Chart {
        finding,
        section,
        unit,
        line,
        position,
    } = &row.evidence
    else {
        return None;
    };
    let value = number(row)?;
    if !short(unit) || value.to_string().len() > 12 {
        return None;
    }
    let mut slots = vec![("VALUE", value.to_string()), ("UNIT", unit.clone())];
    if let Some(peer) = other {
        let Evidence::Chart {
            finding: source,
            section: series,
            unit: measure,
            line: dated,
            position: previous,
        } = &peer.evidence
        else {
            return None;
        };
        if finding != source || section != series || unit != measure || line != dated {
            return None;
        }
        let prior = number(peer)?;
        if prior.to_string().len() > 12 || row.label == peer.label {
            return None;
        }
        if *line {
            if peer.at_ms? >= row.at_ms? || (*previous)?.checked_add(1)? != (*position)? {
                return None;
            }
            return change("chart time", prior, value, unit);
        }
        slots.push(("FIELD", label(row)?));
        slots.push(("MATCH", label(peer)?));
        slots.push(("PRIOR", prior.to_string()));
        return render("chart category compare", &slots);
    }
    render("chart category single", &slots)
}

// Keep the measurement consistent with the one-decimal source inspector.
// Avoid claiming equality or a change hidden by rounding.
fn rate(row: &Observation) -> Option<f64> {
    let value = number(row)?;
    (row.evidence == Evidence::Vigil
        && row.kind == "Interface"
        && value >= 0.
        && value.to_string().len() <= 12
        && format!("{value:.1}").parse::<f64>().ok()? == value)
        .then_some(value)
}

fn interface(row: &Observation, other: Option<&Observation>) -> Option<String> {
    let value = rate(row)?;
    if let Some(peer) = other {
        let id = row.identity.as_deref()?;
        if id.trim().is_empty() || peer.identity.as_deref()? != id || peer.at_ms? >= row.at_ms? {
            return None;
        }
        return change("watch rate", rate(peer)?, value, "B/s");
    }
    render("watch rate single", &[("VALUE", value.to_string())])
}

fn band(group: &Group<'_>, row: &Observation) -> Option<String> {
    let (axis, side) = match group.key.split_once('/')? {
        ("Gap", tail) => ("timing", tail),
        ("Value", tail) => ("value", tail),
        _ => return None,
    };
    let direction = if side.starts_with("above/") {
        "high"
    } else {
        "low"
    };
    let count = group.members.len();
    let subject = match (&row.evidence, count) {
        (_, 1) => format!("point {axis}"),
        (Evidence::Present(_), _) => "column present".into(),
        (Evidence::DistinctMinimum(_), _) => "column distinct".into(),
        _ => format!("group {axis}"),
    };
    let key = format!("{subject} {direction}");
    render(&key, &[("COUNT", count.to_string())])
}

fn group_summary(group: &Group<'_>, row: &Observation, total: usize) -> Option<String> {
    let count = group.members.len();
    let mut slots = vec![("COUNT", count.to_string()), ("TOTAL", total.to_string())];
    if group.key.starts_with("id/") {
        return render("group identity many", &slots);
    }
    let many = count > 1;
    let size = if many { "many" } else { "one" };
    if row.evidence == Evidence::Vigil && group.key.starts_with("kind/") {
        let (single, plural) = match row.kind.as_str() {
            "Send attempt" => ("a send attempt", "send attempts"),
            "File revision" => ("a file revision", "file revisions"),
            "Removal" => ("a removal", "removals"),
            "Interface" => ("an interface sample", "interface samples"),
            "Socket" => ("a socket record", "socket records"),
            "Lookup" => ("a lookup", "lookups"),
            _ => return None,
        };
        let kind = if many { plural } else { single };
        slots.push(("KIND", kind.into()));
        return render(&format!("watch records {size}"), &slots);
    }
    render(&format!("group records {size}"), &slots)
}

// A chart click or pin changes the focus independently of similarity rank.
// Use only the explicit pair or, for a line, its unique preceding bucket.
pub(super) fn focused(a: &Analysis<'_>, session: &super::Session) -> Option<String> {
    if a.expired || a.missing_match(session.inspected.as_deref()) {
        return None;
    }
    if session.pinned.is_none()
        && (session.inspected.is_some() || session.selected_id().is_none())
    {
        return explain(a, session.inspected.as_ref());
    }
    let row = match session.inspected.as_ref() {
        Some(id) => a.samples.iter().find(|x| &x.row.id == id)?.row,
        None => a.seed?.row,
    };
    let mut peer = session.pinned.as_ref().and_then(|id| {
        a.samples
            .iter()
            .map(|x| x.row)
            .find(|p| &p.id == id && p.id != row.id && super::traversal::same_series(row, p))
    });
    if session.pinned.is_none() && matches!(row.evidence, Evidence::Chart { line: true, .. }) {
        let mut adjacent = a.samples.iter().map(|x| x.row).filter(|p| {
            super::traversal::same_series(row, p)
                && matches!(
                    (&row.evidence, &p.evidence),
                    (
                        Evidence::Chart { position: Some(now), .. },
                        Evidence::Chart { position: Some(prev), .. },
                    ) if prev.checked_add(1) == Some(*now)
                )
        });
        peer = adjacent.next();
        if adjacent.next().is_some() {
            peer = None;
        }
    }
    match row.evidence {
        Evidence::Chart { .. } => chart(row, peer).or_else(|| chart(row, None)),
        Evidence::Vigil => interface(row, peer).or_else(|| interface(row, None)),
        Evidence::Present(_) | Evidence::DistinctMinimum(_) => column(row, peer),
        Evidence::General => None,
    }
    .or_else(|| group_summary(a.groups.get(a.active)?, row, a.count))
}

pub(super) fn explain(a: &Analysis<'_>, inspected: Option<&String>) -> Option<String> {
    if a.expired || a.missing_match(inspected.map(String::as_str)) {
        return None;
    }
    let row = a.seed?.row;
    let group = a.groups.get(a.active)?;
    if inspected.is_none() {
        if let Some(summary) = band(group, row) {
            return Some(summary);
        }
    }
    let index = a.selection(inspected);
    let peer = a.matches.get(index).map(|m| m.sample.row);
    let description = match row.evidence {
        Evidence::Present(_) | Evidence::DistinctMinimum(_) => column(row, peer),
        Evidence::Chart { .. } => chart(row, peer),
        Evidence::Vigil => interface(row, peer),
        Evidence::General => None,
    };
    if description.is_some() {
        return description;
    }
    if let Some(other) = peer.filter(|_| inspected.is_some()) {
        let prompt = if row.kind != other.kind {
            "pair category related"
        } else if row.identity == other.identity && has_id(row) {
            "pair identity same"
        } else {
            "pair category same"
        };
        return render(prompt, &[]);
    }
    group_summary(group, row, a.count)
}
