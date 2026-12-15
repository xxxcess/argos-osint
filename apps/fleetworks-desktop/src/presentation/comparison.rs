//! Synchronized measures for a single authorized series. No cross-source joins.
use fleetworks_contracts::analysis::{ChartData, ChartKind};

pub(crate) const MAX_MARKS: usize = 32;

/// Only expose a second measure when every mark has a comparable saved count.
/// Counts on averages, forecasts and other scores can mean different things.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Comparison {
    Periods,
    Rate,
}

impl Comparison {
    pub(crate) fn guidance(self, counts: bool) -> (&'static str, &'static str) {
        match (self, counts) {
            (Self::Periods, false) => ("Compare record counts", "Read each pair from the earlier value to the later one. Check how many records support each pair."),
            (Self::Periods, true) => ("Compare periods", "Counts include both periods. More observations do not imply a larger change."),
            (Self::Rate, false) => ("Compare counts", "Each percentage uses its own eligible total. Compare counts to see how many records met the condition."),
            (Self::Rate, true) => ("Compare rates", "These are matching records. A larger group can have more matches even when a smaller share qualifies."),
        }
    }
}

pub(crate) fn percentage_bars(data: &ChartData) -> bool {
    data.kind == ChartKind::Bars
        && (data.unit.ends_with("(%)")
            || data.unit == "%"
            || data.unit.eq_ignore_ascii_case("percent"))
}

pub(crate) fn comparison(data: &ChartData) -> Option<Comparison> {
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
pub(crate) fn count_chart(data: &ChartData) -> Option<ChartData> {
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

#[cfg(test)]
mod comparison_tests {
    use super::*;
    use fleetworks_contracts::analysis::ChartMark;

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
