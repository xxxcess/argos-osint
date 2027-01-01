//! Synthetic publication from the NOAA Seattle snapshot via Vega Datasets.
//! Only the native example and tests embed the public observations.

use std::collections::BTreeSet;

use super::*;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

impl State {
    /// Open one view of a synthetic response, restricted to native fixture states.
    pub fn seed_weather_fixture(&mut self, view: &str, csv: &str) -> bool {
        if !self.fixture {
            return false;
        }
        let family = match view {
            "overview" | "discovery" => None,
            "atlas" => Some(ProductFamily::Atlas),
            "pulse" => Some(ProductFamily::Pulse),
            "frontier" => Some(ProductFamily::Frontier),
            "synthesis" => Some(ProductFamily::Synthesis),
            _ => return false,
        };
        let Some(studio) = weather_case(csv, view == "discovery") else {
            return false;
        };
        self.prepare_analysis_fixture();
        if !self.seed_exploration_case("studio-products", Some(studio)) {
            return false;
        }
        let discovery = if view == "discovery" {
            let Some((_, pin)) = self.studio_discovery() else {
                return false;
            };
            Some((pin, Default::default()))
        } else {
            None
        };
        let Some(exploration) = &mut self.analysis.exploration else {
            return false;
        };
        exploration.studio.discovery = discovery;
        exploration.studio.product_family = family;
        exploration.studio.product_overview = family.is_none();
        true
    }
}

fn weather_case(csv: &str, discovery: bool) -> Option<StudioCase> {
    // The pinned weather snapshot contains five unquoted, non-null columns.
    let mut lines = csv.lines();
    let fields: Vec<_> = lines.next()?.split(',').collect();
    if fields != ["date", "precipitation", "temp_max", "temp_min", "wind"] {
        return None;
    }
    let mut distinct = vec![BTreeSet::new(); fields.len()];
    let mut wet = [0_u64; 12];
    let mut totals = [0_u64; 12];
    let mut quarters = [[0_u64; 4]; 2];
    let mut compared_rows = 0;
    let mut links = BTreeSet::new();
    let mut december = Vec::new();
    let mut rain = Vec::new();
    for line in lines {
        let values: Vec<_> = line.split(',').collect();
        if values.len() != fields.len() || values.contains(&"") {
            return None;
        }
        for (set, value) in distinct.iter_mut().zip(&values) {
            set.insert(*value);
        }
        let year = values[0].get(..4)?;
        let month = values[0].get(5..7)?.parse::<usize>().ok()?.checked_sub(1)?;
        let mm = values[1].parse::<f64>().ok()?;
        *totals.get_mut(month)? += 1;
        if mm > 0.0 {
            wet[month] += 1;
            if discovery && year == "2015" && month == 11 {
                let mut mark = ChartMark::new(values[0], serde_json::Number::from_f64(mm)?);
                mark.position = Some(values[0].get(8..10)?.parse::<i64>().ok()? - 1);
                mark.table_row = Some(december.len());
                december.push(values.iter().map(|s| (*s).to_owned()).collect());
                rain.push(mark);
            }
        }
        if let Some(index) = ["2014", "2015"].iter().position(|&y| y == year) {
            compared_rows += 1;
            quarters[index][month / 3] += u64::from(mm > 0.0);
        }
        if mm >= 30.0 {
            links.insert((year, month));
        }
    }
    let rows = totals.iter().sum();
    let source = dataset(
        DatasetKey::Csv {
            id: "studio-products".into(),
        },
        "Seattle weather · 2012–15",
        "fixture-f5ae7dee",
        &fields,
        rows,
    );
    let mut profile = profile_fixture(&source, false);
    for (field, values) in profile.columns.iter_mut().zip(distinct) {
        field.distinct_at_least = values.len() as u64;
        if field.name == "date" {
            field.temporal = rows;
        } else {
            field.numeric = rows;
        }
    }

    let lens = Lens::ChangeInvestigation;
    let observed = |id: &str, title: &str, detail: &str, method: &str, denominator| {
        let mut finding = Finding::new(
            title.into(),
            detail.into(),
            method.into(),
            Verification::Observed,
        )
        .with_stage(Stage::Analyze);
        finding.id = Some(format!("weather-{id}"));
        finding.lens = Some(lens);
        finding.denominator = Some(denominator);
        finding.coverage = Some(AnalysisCoverage::new(
            CoverageMethod::FullScan,
            rows,
            Some(rows),
        ));
        finding
    };
    let mut monthly = observed(
        "monthly",
        "Wet days by month",
        &format!(
            "Across four years, July had {} wet days and December had {}.",
            wet[6], wet[11]
        ),
        "Count days with precipitation above 0 mm by calendar month.",
        rows,
    );
    let marks = MONTHS
        .iter()
        .enumerate()
        .map(|(index, &month)| {
            let mut mark = ChartMark::new(month, wet[index].into());
            mark.position = Some(index as i64);
            mark.count = Some(wet[index]);
            mark.denominator = Some(totals[index]);
            mark
        })
        .collect();
    let mut chart = ChartData::new(ChartKind::Line, "days", marks);
    chart.x_label = Some("Month".into());
    monthly.chart = Some(chart);

    let mut heavy = observed(
        "heavy",
        "Days with at least 30 mm",
        "A link marks a month with at least one heavy precipitation day in that year.",
        "Group daily precipitation of 30 mm or more by year and month.",
        rows,
    );
    let mut labels = BTreeSet::new();
    let edges = links
        .into_iter()
        .map(|(year, month)| {
            labels.extend([year, MONTHS[month]]);
            GraphEdge::new(year.into(), MONTHS[month].into(), GraphEdgeKind::Recorded)
        })
        .collect();
    let nodes = labels
        .into_iter()
        .map(|label| GraphNode::new(label.into(), label.into()))
        .collect();
    heavy.data = Some(FindingData::Graph { nodes, edges });

    let mut paired = observed(
        "quarters",
        "Wet days by quarter",
        &format!(
            "Q4 had {} wet days in 2014 and {} in 2015.",
            quarters[0][3], quarters[1][3]
        ),
        "Count days with precipitation above 0 mm in each quarter.",
        compared_rows,
    );
    let marks = (0..4)
        .map(|index| {
            let mut mark = ChartMark::new(format!("Q{}", index + 1), quarters[1][index].into());
            mark.comparison = Some(quarters[0][index].into());
            mark
        })
        .collect();
    let mut chart = ChartData::new(ChartKind::Paired, "days", marks);
    chart.comparison_labels = Some(["2014".into(), "2015".into()]);
    chart.x_label = Some("Quarter".into());
    paired.chart = Some(chart);

    let mut findings = vec![monthly, heavy, paired];
    if discovery {
        let mut daily = observed(
            "daily",
            "Wet days in December 2015",
            "Compare rainfall and the time between wet days.",
            "Keep December 2015 days with precipitation above 0 mm.",
            rain.len() as u64,
        );
        let mut chart = ChartData::new(ChartKind::Line, "mm", rain);
        chart.x_label = Some("Wet day".into());
        daily.chart = Some(chart);
        daily.data = Some(FindingData::Table {
            columns: source.fields.clone(),
            rows: december,
        });
        findings.push(daily);
    }

    Some(StudioCase {
        source,
        profile,
        lens,
        findings,
        reason: "Daily precipitation supports monthly and quarterly comparisons.",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::exploration::{published_snapshot, stage_findings};

    #[test]
    fn weather_views_share_one_eligible_publication() {
        let csv = include_str!("../../../../../tools/dataset-evaluation/snapshots/weather.csv");
        for view in ["overview", "atlas", "pulse", "frontier", "synthesis"] {
            let mut state = State::fixture();
            assert!(state.seed_weather_fixture(view, csv));
            let exploration = state.analysis.exploration.as_ref().unwrap();
            assert_eq!(exploration.studio.product_overview, view == "overview");
            let snapshot = exploration.snapshot.as_ref().unwrap();
            assert!(published_snapshot(snapshot));
            let findings = stage_findings(snapshot, Phase::Publish);
            assert_eq!(findings.len(), 3);
            assert_eq!(snapshot.context.rows_profiled, 1461);
            let line = findings[0].1.chart.as_ref().unwrap();
            assert_eq!(line.marks.len(), 12);
            assert_eq!(line.marks[6].value.as_u64(), Some(11));
            let Some(FindingData::Graph { nodes, edges }) = &findings[1].1.data else {
                panic!("expected year and month links");
            };
            assert_eq!(edges.len(), 15);
            assert!(edges.iter().all(|edge| edge.kind == GraphEdgeKind::Recorded
                && nodes.iter().any(|node| node.id == edge.from)
                && nodes.iter().any(|node| node.id == edge.to)));
            let paired = findings[2].1.chart.as_ref().unwrap();
            assert_eq!(
                paired.marks[0].comparison.as_ref().unwrap().as_u64(),
                Some(52)
            );
            assert_eq!(paired.marks[0].value.as_u64(), Some(47));
        }
    }
}
