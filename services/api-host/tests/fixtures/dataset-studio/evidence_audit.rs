//! Independent expectations for the checked-in, unquoted CSV fixtures.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use anyhow::ensure;
use anyhow::Result;
use chrono::NaiveDate;
use fleetworks_contracts::analysis::AnalysisRequest;
use fleetworks_contracts::analysis::AnalysisResponse;
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::Client;

// These fixture means and contributions use three decimal places in the table.
// Chart numbers retain the floating-point values. Counts and stored half-minute
// totals must match exactly.
const TABLE_TOLERANCE: f64 = 0.000_500_001;
const CHART_TOLERANCE: f64 = 1e-9;

fn records<'a, const N: usize>(
    csv: &'a [u8],
    fields: [&str; N],
) -> impl Iterator<Item = [&'a str; N]> {
    let mut lines = std::str::from_utf8(csv).unwrap().lines();
    assert!(lines.next().unwrap().split(',').eq(fields));
    lines.map(|line| {
        assert!(
            !line.contains('"'),
            "the audit requires unquoted fixture rows"
        );
        line.split(',').collect::<Vec<_>>().try_into().unwrap()
    })
}

fn finding<'a>(run: &'a AnalysisRun, title: &str) -> &'a Finding {
    let mut matches = run
        .findings
        .iter()
        .filter(|finding| finding.stage == Stage::Analyze && finding.title == title);
    let finding = matches.next().unwrap_or_else(|| panic!("missing {title}"));
    assert!(matches.next().is_none(), "duplicate finding {title}");
    finding
}

fn table(finding: &Finding) -> &[Vec<String>] {
    let Some(FindingData::Table { rows, .. }) = &finding.data else {
        panic!("missing evidence table for {}", finding.title);
    };
    rows
}

fn close(actual: f64, expected: f64, tolerance: f64) -> Result<()> {
    ensure!(
        (actual - expected).abs() <= tolerance,
        "expected {expected} ± {tolerance}, got {actual}"
    );
    Ok(())
}

#[derive(Clone, Copy, Default)]
struct Period {
    count: u64,
    half_minutes: u64,
}

impl Period {
    fn add(&mut self, half_minutes: u64) {
        self.count += 1;
        self.half_minutes += half_minutes;
    }

    fn total(self) -> f64 {
        self.half_minutes as f64 / 2.0
    }

    fn mean(self) -> f64 {
        self.total() / self.count as f64
    }
}

pub(super) fn delivery(csv: &[u8], run: &AnalysisRun) {
    let mut regions: BTreeMap<&str, [Period; 2]> = BTreeMap::new();
    let mut north_carriers: BTreeMap<&str, [Period; 2]> = BTreeMap::new();
    let rows = records(
        csv,
        [
            "event_time",
            "carrier",
            "region",
            "shipment_id",
            "delivery_minutes",
        ],
    );
    for [date, carrier, region, _, duration] in rows {
        assert!(("2026-08-17"..="2026-08-30").contains(&date));
        let week = usize::from(date >= "2026-08-24");
        let half_minutes = 2 * duration.strip_suffix(".5").unwrap().parse::<u64>().unwrap() + 1;
        regions.entry(region).or_default()[week].add(half_minutes);
        if region == "North" {
            north_carriers.entry(carrier).or_default()[week].add(half_minutes);
        }
    }
    audit_comparison(finding(run, "Change in mean delivery_minutes"), regions);
    audit_comparison(
        finding(run, "Change in mean delivery_minutes within North"),
        north_carriers,
    );
}

fn audit_comparison(finding: &Finding, groups: BTreeMap<&str, [Period; 2]>) {
    let mut total = [Period::default(); 2];
    let mut contributions = BTreeMap::new();
    for periods in groups.values() {
        for (combined, period) in total.iter_mut().zip(periods) {
            combined.count += period.count;
            combined.half_minutes += period.half_minutes;
        }
    }
    assert_eq!(finding.denominator, Some(total[0].count + total[1].count));
    let mut net = (0.0, 0.0);
    for (label, [before, after]) in groups {
        let before_share = before.count as f64 / total[0].count as f64;
        let after_share = after.count as f64 / total[1].count as f64;
        // Separate the movement at the old and new shares, then average.
        let change_at_old_share = before_share * (after.mean() - before.mean());
        let change_at_new_share = after_share * (after.mean() - before.mean());
        let within = (change_at_old_share + change_at_new_share) / 2.0;
        let weighted_difference = after_share * after.mean() - before_share * before.mean();
        let mix = weighted_difference - within;
        net.0 += within;
        net.1 += mix;
        contributions.insert(label, ([before, after], within, mix));
    }
    contributions.insert("All eligible groups", (total, net.0, net.1));
    let chart = finding.chart.as_ref().unwrap();
    assert_eq!(
        chart.comparison_labels.as_ref().unwrap(),
        &["2026-08-17".to_owned(), "2026-08-24".to_owned()]
    );
    let rows = table(finding);
    assert_eq!(rows.len(), contributions.len());
    assert_eq!(chart.marks.len(), rows.len());
    for (index, (row, mark)) in rows.iter().zip(&chart.marks).enumerate() {
        let [label, earlier, later, earlier_count, later_count, within, mix, contribution, earlier_total, later_total] =
            row.as_slice()
        else {
            panic!("unexpected weekly comparison columns");
        };
        let ([before, after], expected_within, expected_mix) =
            contributions.remove(label.as_str()).unwrap();
        assert_eq!(
            earlier_count.parse::<u64>().unwrap(),
            before.count,
            "{label}"
        );
        assert_eq!(later_count.parse::<u64>().unwrap(), after.count, "{label}");
        for (actual, expected) in [
            (earlier, before.mean()),
            (later, after.mean()),
            (within, expected_within),
            (mix, expected_mix),
            (contribution, expected_within + expected_mix),
        ] {
            close(actual.parse().unwrap(), expected, TABLE_TOLERANCE)
                .unwrap_or_else(|error| panic!("{} / {label}: {error}", finding.title));
        }
        assert_eq!(earlier_total.parse::<f64>().unwrap(), before.total());
        assert_eq!(later_total.parse::<f64>().unwrap(), after.total());
        assert_eq!(&mark.label, label);
        assert_eq!(mark.table_row, Some(index));
        assert_eq!(mark.count, Some(before.count + after.count));
        close(mark.value.as_f64().unwrap(), after.mean(), CHART_TOLERANCE).unwrap();
        close(
            mark.comparison.as_ref().unwrap().as_f64().unwrap(),
            before.mean(),
            CHART_TOLERANCE,
        )
        .unwrap();
    }
}

pub(super) fn churn(csv: &[u8], run: &AnalysisRun) {
    let mut by_target = BTreeMap::<&str, (u64, u64, u64)>::new();
    let mut scanned = 0;
    let rows = records(
        csv,
        [
            "customer_id",
            "snapshot_date",
            "tenure_months",
            "usage_30d",
            "cancellation_date",
            "churn_next_30d",
        ],
    );
    for [_, snapshot, _, _, cancellation, target] in rows {
        let snapshot = NaiveDate::parse_from_str(snapshot, "%Y-%m-%d").unwrap();
        assert!(!target.is_empty());
        let (populated, rows, future) = by_target.entry(target).or_default();
        scanned += 1;
        *rows += 1;
        if !cancellation.is_empty() {
            *populated += 1;
            let cancellation = NaiveDate::parse_from_str(cancellation, "%Y-%m-%d").unwrap();
            *future += u64::from(cancellation > snapshot);
        }
    }
    let target = finding(run, "Target coverage and holdout");
    assert_eq!(target.denominator, Some(scanned));
    let target_rows = table(target);
    assert_eq!(target_rows.len(), 3);
    assert_eq!(target.chart.as_ref().unwrap().marks.len(), 3);
    for (index, (label, expected)) in [
        ("Target and split keys present", scanned),
        ("Target present, split key missing or invalid", 0),
        ("Target missing", 0),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(target_rows[index], [label.to_owned(), expected.to_string()]);
        let mark = &target.chart.as_ref().unwrap().marks[index];
        assert_eq!(mark.label, label);
        assert_eq!(mark.value.as_u64(), Some(expected));
        assert_eq!(mark.count, Some(expected));
        assert_eq!(mark.table_row, Some(index));
    }

    let leakage = finding(run, "Features unavailable at prediction time");
    let finding_rows = table(leakage);
    let chart = leakage.chart.as_ref().unwrap();
    assert_eq!(leakage.denominator, Some(scanned));
    assert_eq!(chart.marks.len(), by_target.len());
    assert_eq!(finding_rows.len(), 1 + by_target.len());
    let all_populated: u64 = by_target.values().map(|(populated, _, _)| populated).sum();
    let all_future: u64 = by_target.values().map(|(_, _, future)| future).sum();
    for (index, (label, (populated, total, _))) in
        std::iter::once(("All scanned rows", (all_populated, scanned, all_future)))
            .chain(by_target)
            .enumerate()
    {
        assert_eq!(
            finding_rows[index],
            [
                "cancellation_date".to_owned(),
                label.to_owned(),
                populated.to_string(),
                total.to_string(),
                all_future.to_string(),
            ]
        );
        if index > 0 {
            let mark = &chart.marks[index - 1];
            assert_eq!(mark.label, label);
            assert_eq!(mark.table_row, Some(index));
            audit_rate(mark, populated, total).unwrap();
            let mut wrong = mark.clone();
            wrong.denominator = Some(scanned);
            assert!(audit_rate(&wrong, populated, total).is_err());
        }
    }
    assert_eq!(
        finding(run, "Evaluation eligibility").verification,
        Verification::Unsupported
    );
}

fn audit_rate(mark: &ChartMark, populated: u64, total: u64) -> Result<()> {
    ensure!(
        mark.denominator == Some(total),
        "invalid denominator for {}",
        mark.label
    );
    ensure!(
        mark.count == Some(populated),
        "invalid numerator for {}",
        mark.label
    );
    close(
        mark.value.as_f64().unwrap(),
        100.0 * populated as f64 / total as f64,
        CHART_TOLERANCE,
    )
}

const SUPPLIER_FIELDS: [&str; 5] = ["id", "name", "address", "tax_id", "contact_domain"];
const LINK_COLUMNS: [usize; 3] = [2, 3, 4];

pub(super) async fn suppliers(client: &Client, csv: &[u8], run: &AnalysisRun) {
    let source: Vec<_> = records(csv, SUPPLIER_FIELDS).collect();
    let mut expected = BTreeMap::new();
    for (index, left) in source.iter().enumerate() {
        for right in &source[index + 1..] {
            let shared: Vec<_> = LINK_COLUMNS
                .iter()
                .copied()
                .filter(|&column| left[column] == right[column])
                .map(|column| SUPPLIER_FIELDS[column])
                .collect();
            if !shared.is_empty() {
                // These fixture attributes are all populated. Each differing
                // field supplies two distinct terms to the union.
                let similarity = shared.len() as f64 / (6 - shared.len()) as f64;
                expected.insert([left[0], right[0]], (similarity, shared.join(", ")));
            }
        }
    }

    let graph = finding(run, "Candidate pair graph");
    assert_eq!(graph.verification, Verification::Inferred);
    let Some(FindingData::Graph { nodes, edges }) = &graph.data else {
        panic!("expected published candidate pair graph");
    };
    assert_eq!(graph.denominator, Some(expected.len() as u64));
    assert_eq!(edges.len(), expected.len());
    let mut stored = BTreeMap::new();
    for node in nodes {
        let AnalysisResponse::Evidence(row) = client
            .analysis(AnalysisRequest::Evidence {
                scope: run.scope.clone(),
                row_id: node.id.clone(),
            })
            .await
            .unwrap()
        else {
            panic!("candidate endpoint {} did not resolve", node.id);
        };
        assert_eq!(row.id, node.id);
        let fixture = source
            .iter()
            .find(|record| Some(record[0]) == row.values[0].as_deref())
            .unwrap();
        assert!(row
            .values
            .iter()
            .map(Option::as_deref)
            .eq(fixture.iter().copied().map(Some)));
        assert!(stored.insert(node.id.as_str(), fixture).is_none());
    }
    let endpoints = |first: &str, second: &str| {
        let mut ids = [stored[first][0], stored[second][0]];
        ids.sort_unstable();
        ids
    };
    let mut links = BTreeSet::new();
    let mut conflicting = 0;
    for edge in edges {
        let left = stored[edge.from.as_str()];
        let right = stored[edge.to.as_str()];
        audit_link(edge.kind, left, right).unwrap();
        if left[3] != right[3] {
            conflicting += 1;
            assert!(audit_link(GraphEdgeKind::Recorded, left, right).is_err());
        }
        assert!(links.insert(endpoints(&edge.from, &edge.to)));
    }
    assert!(
        conflicting > 0,
        "fixture must contain ranked pairs with conflicting tax IDs"
    );
    assert_eq!(links, expected.keys().copied().collect());

    let ranked = finding(run, "Ranked record pairs");
    assert_eq!(ranked.denominator, Some(expected.len() as u64));
    assert_eq!(ranked.verification, Verification::Inferred);
    let chart = ranked.chart.as_ref().unwrap();
    let rows = table(ranked);
    assert_eq!(rows.len(), expected.len());
    assert_eq!(chart.marks.len(), rows.len());
    for (index, (row, mark)) in rows.iter().zip(&chart.marks).enumerate() {
        let [first, second, ratio, shared_fields] = row.as_slice() else {
            panic!("unexpected ranked pair columns");
        };
        let (similarity, expected_shared) = expected.remove(&endpoints(first, second)).unwrap();
        assert_eq!(shared_fields, &expected_shared);
        close(ratio.parse().unwrap(), similarity, TABLE_TOLERANCE).unwrap();
        close(mark.value.as_f64().unwrap(), similarity, CHART_TOLERANCE).unwrap();
        assert_eq!(mark.table_row, Some(index));
        assert_eq!(mark.evidence.as_slice(), &[first.clone(), second.clone()]);
    }
}

fn audit_link(kind: GraphEdgeKind, left: &[&str; 5], right: &[&str; 5]) -> Result<()> {
    ensure!(left[0] != right[0], "a supplier cannot be linked to itself");
    ensure!(
        left[3] == right[3] || kind == GraphEdgeKind::Candidate,
        "conflicting tax IDs cannot be published as a confirmed link"
    );
    ensure!(
        kind == GraphEdgeKind::Candidate,
        "expected a review candidate"
    );
    Ok(())
}
