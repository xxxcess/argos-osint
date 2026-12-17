//! Compare saved distribution marks without combining records or source references.

use super::*;

// Ordered counts and the original finding positions that share them.
type Series<'a> = (Vec<u64>, Vec<(usize, &'a str)>);

fn distribution(finding: &Finding) -> Option<(&str, &ChartData)> {
    let field = finding.title.strip_prefix("Distribution of ")?;
    let chart = finding.chart.as_ref()?;
    (finding.stage == Stage::Extract
        && matches!(chart.kind, ChartKind::Bars | ChartKind::Histogram)
        && !field.is_empty()
        && !chart.marks.is_empty()
        && !chart.unit.is_empty()
        && finding.denominator.is_some())
    .then_some((field, chart))
}

// The most frequent category need not be the same across fields. Align by key,
// rejecting ambiguous labels and bins instead of guessing from rank.
fn aligned(reference: &ChartData, other: &ChartData) -> Option<Vec<u64>> {
    if reference.kind != other.kind
        || reference.unit != other.unit
        || reference.marks.len() != other.marks.len()
    {
        return None;
    }
    let mut used = BTreeSet::new();
    reference
        .marks
        .iter()
        .map(|mark| {
            let (position, candidate) = other.marks.iter().enumerate().find(|(_, item)| {
                item.section == mark.section
                    && item.bounds == mark.bounds
                    && item.denominator == mark.denominator
                    && if reference.kind == ChartKind::Histogram {
                        item.bounds.is_some()
                    } else {
                        item.label == mark.label && !item.label.is_empty()
                    }
            })?;
            if !used.insert(position) {
                return None;
            }
            candidate.value.as_u64()
        })
        .collect()
}

pub(super) fn view(
    candidates: &[(usize, &Finding)],
    selected: usize,
    phase: Phase,
    studio: &StudioView,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    let (_, current) = *candidates.get(selected)?;
    let (_, reference) = distribution(current)?;
    aligned(reference, reference)?;
    let mut groups: Vec<Series<'_>> = Vec::new();
    let mut count = 0;
    for (step, (_, finding)) in candidates.iter().enumerate() {
        if current.method != finding.method
            || current.coverage != finding.coverage
            || current.verification != finding.verification
            || current.denominator != finding.denominator
            || current.lens != finding.lens
        {
            continue;
        }
        let Some((name, chart)) = distribution(finding) else {
            continue;
        };
        let Some(values) = aligned(reference, chart) else {
            continue;
        };
        count += 1;
        if let Some((_, fields)) = groups.iter_mut().find(|(v, _)| *v == values) {
            fields.push((step, name));
        } else {
            groups.push((values, vec![(step, name)]));
        }
    }
    if count < 2 {
        return None;
    }
    let label = if studio.combine_fields {
        "Show individual field".to_owned()
    } else {
        format!("Compare {count} fields")
    };
    let toggle = ActionButton::new(label)
        .key("studio-compare-fields")
        .on_press(|state: &mut State| {
            if let Some(run) = &mut state.analysis.exploration {
                let view = &mut run.studio;
                view.combine_fields = !view.combine_fields;
                view.evidence_opener = None;
                view.selected_mark = None;
                view.filter = None;
                view.show_filters = false;
            }
        })
        .build(kit, preferences, None)
        .expanded(studio.combine_fields);
    if !studio.combine_fields {
        return Some(toggle);
    }
    let max = groups
        .iter()
        .flat_map(|(values, _)| values)
        .copied()
        .max()?
        .max(1);
    let mut body = rune::col().w_full().min_w(0.0).gap(8.0)
        .key("studio-combined-fields")
        .child(rune::row().flex_wrap().gap(6.0).center_y()
            .child(title_label("Compare field distributions", kit)
                .key("analysis-exploration-heading").grow(1.0))
            .child(toggle))
        .child(quiet(
            format!(
                "{count} fields · {} distinct patterns · {}. Matching bars describe displayed counts only. Select a field for its own evidence.",
                groups.len(), reference.unit
            ),
            kit,
        ).wrap_anywhere());
    let ink = |series: usize| {
        use crate::theme;
        theme::hex([theme::ACCENT, theme::MOLTEN_ACCENT, "#BDA5FF", "#85DAB1"][series % 4])
    };
    for (series, (_, fields)) in groups.iter().enumerate() {
        let mut names = rune::row()
            .flex_wrap()
            .center_y()
            .gap(6.0)
            .child(line(format!("Series {}", series + 1), kit).color(ink(series)));
        for &(step, field) in fields {
            names = names.child(
                ActionButton::new(field)
                    .key(format!("studio-series-field-{step}"))
                    .truncate_label()
                    .on_press_tx(move |state: &mut State, tx| {
                        state.select_studio_finding(phase, step, tx);
                        if let Some(run) = &mut state.analysis.exploration {
                            run.studio.combine_fields = false;
                            run.studio.inspect_evidence("studio-compare-fields", tx);
                        }
                    })
                    .build(kit, preferences, None)
                    .max_w(FIELD_ACTION_MAX_WIDTH)
                    .help(field.to_owned()),
            );
        }
        body = body.child(names);
    }
    for (column, mark) in reference.marks.iter().enumerate() {
        body = body.child(section_name(&mark.label, kit).wrap_anywhere());
        for (series, (values, _)) in groups.iter().enumerate() {
            let value = values[column];
            let length = (width - 180.0).max(30.0) * value as f32 / max as f32;
            let row = rune::row()
                .center_y()
                .flex_wrap()
                .gap(6.0)
                .child(quiet(format!("Series {}", series + 1), kit).color(ink(series)))
                .child(
                    rune::el()
                        .w(length)
                        .h(9.0)
                        .radius(4.0)
                        .fill(ink(series))
                        .a11y_hidden(),
                )
                .child(line(value.to_string(), kit));
            body = body.child(row);
        }
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_uses_labels_and_rejects_incompatible_coverage() {
        let mut base = ChartData::new(
            ChartKind::Bars,
            "Records",
            vec![ChartMark::new("A", 7.into()), ChartMark::new("B", 3.into())],
        );
        let mut other = base.clone();
        other.marks.reverse();
        assert_eq!(aligned(&base, &other), Some(vec![7, 3]));
        other.marks[0].value = 8.into();
        assert_eq!(aligned(&base, &other), Some(vec![7, 8]));
        other.marks[0].denominator = Some(30);
        assert_eq!(aligned(&base, &other), None);
        base.marks[0].label = "B".into();
        assert_eq!(aligned(&base, &base), None);
    }
}
