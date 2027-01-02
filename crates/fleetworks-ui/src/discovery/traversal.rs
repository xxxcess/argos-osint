//! Visual navigation over the same bounded, unique observations as retrieval.
//! A pinned observation is an explicit reference, never a training example.
use super::model::Analysis;
use super::{Evidence, Observation, Session, TrailStop};

pub(super) fn trail(a: &Analysis<'_>, s: &Session) -> Vec<TrailStop> {
    let mut result = Vec::new();
    let mut previous = (&s.path, &s.inspected);
    for (index, step) in s.undo.iter().enumerate().rev() {
        let prior = previous.0;
        if prior.group == step.path.group
            && prior.seed.as_ref().filter(|_| prior.custom)
                == step.path.seed.as_ref().filter(|_| step.path.custom)
            && previous.1 == &step.inspected
        {
            continue;
        }
        previous = (&step.path, &step.inspected);
        let id = step
            .inspected
            .as_ref()
            .or_else(|| step.path.seed.as_ref().filter(|_| step.path.custom));
        let (label, detail) = if let Some(id) = id {
            let Some(row) = a.samples.iter().find(|x| &x.row.id == id).map(|x| x.row) else {
                continue;
            };
            (row.label.clone(), row.detail.clone())
        } else if let Some(group) = &step.path.group {
            let Some(g) = a.group(group) else {
                continue;
            };
            (g.name.clone(), format!("{} observations", g.members.len()))
        } else {
            ("Overview".into(), format!("{} observations", a.count))
        };
        result.push(TrailStop {
            index,
            label,
            detail,
        });
        if result.len() == 2 {
            break;
        }
    }
    result.reverse();
    result
}

pub(super) fn same_series(a: &Observation, b: &Observation) -> bool {
    if a.kind != b.kind {
        return false;
    }
    match (&a.evidence, &b.evidence) {
        (Evidence::Present(_), Evidence::Present(_))
        | (Evidence::DistinctMinimum(_), Evidence::DistinctMinimum(_)) => true,
        (
            Evidence::Chart {
                finding,
                section,
                unit,
                line,
                ..
            },
            Evidence::Chart {
                finding: other,
                section: group,
                unit: units,
                line: dated,
                ..
            },
        ) => finding == other && section == group && unit == units && line == dated,
        (Evidence::Vigil, Evidence::Vigil) => {
            a.kind == "Interface"
                && a.identity == b.identity
                && a.identity.as_ref().is_some_and(|x| !x.trim().is_empty())
                && a.at_ms.is_some()
                && b.at_ms.is_some()
        }
        _ => false,
    }
}

pub(super) fn unit(row: &Observation) -> &str {
    match &row.evidence {
        Evidence::Present(_) => "populated cells",
        Evidence::DistinctMinimum(_) => "distinct values · lower bounds",
        Evidence::Vigil => "B/s",
        Evidence::Chart { unit, .. } => unit,
        Evidence::General => "",
    }
}

pub(super) fn value(row: &Observation) -> Option<f64> {
    match row.evidence {
        Evidence::Present(n) | Evidence::DistinctMinimum(n) => (n < 1 << 53).then_some(n as f64),
        Evidence::General => None,
        Evidence::Vigil => row
            .value
            .filter(|v| *v >= 0.0 && *v < 9e15)
            .map(|v| (v * 10.).round() / 10.),
        Evidence::Chart { .. } => row.value.filter(|v| v.is_finite() && v.abs() < 9e15),
    }
}

pub(super) fn show(row: &Observation) -> String {
    match (value(row), &row.evidence) {
        (Some(n), Evidence::DistinctMinimum(_)) => format!("≥{n}"),
        (Some(n), Evidence::Vigil) => format!("{n:.1}"),
        (Some(n), _) => n.to_string(),
        _ => "Unavailable".to_owned(),
    }
}

pub(super) fn series<'a>(a: &Analysis<'a>, row: &Observation) -> Vec<&'a Observation> {
    // An interface record can have a timestamp but no rate. Keep its slot
    // for navigation even while replay is focused on that missing reading.
    let retain_gaps = matches!(row.evidence, Evidence::Vigil);
    if !retain_gaps && value(row).is_none() {
        return Vec::new();
    }
    let mut points: Vec<_> = a
        .samples
        .iter()
        .filter(|x| same_series(row, x.row) && (retain_gaps || value(x.row).is_some()))
        .collect();
    // Keep the source order for categories, including repeated labels.
    points.sort_by_key(|x| match x.row.evidence {
        Evidence::Chart { position, .. } => (x.row.at_ms, position, x.source_index),
        _ => (x.row.at_ms, None, x.source_index),
    });
    points.into_iter().map(|x| x.row).collect()
}

pub(super) fn comparison(row: &Observation, pin: &Observation) -> Option<String> {
    if row.id == pin.id || !same_series(row, pin) {
        return None;
    }
    let delta = value(row)? - value(pin)?;
    let before = show(pin);
    let current = show(row);
    if matches!(row.evidence, Evidence::DistinctMinimum(_)) {
        return Some(format!(
            "{before} vs {current} distinct · lower bounds only"
        ));
    }
    let amount = if delta == 0. {
        "0".to_owned()
    } else if delta.abs() < 0.001 {
        format!("{delta:+.2e}")
    } else {
        let signed = format!("{delta:+.3}");
        signed
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    };
    Some(format!(
        "{before} → {current} {} · difference {amount}",
        unit(row)
    ))
}
