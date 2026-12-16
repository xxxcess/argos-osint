//! Independently audit the figures in 30 saved Embedded Studio briefs.

use std::collections::BTreeMap;
use std::fmt::Write;

use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::GraphEdgeKind;

use super::*;

const CASES_PER_LENS: usize = 10;
// Retained chart numbers use full precision. The existing product audit uses
// 0.000_500_001 for rounded table numbers. Counts and denominators are exact.
const CHART_TOLERANCE: f64 = 1e-9;
const LINK_FIELDS: [usize; 3] = [2, 3, 4];

struct Case {
    lens: Lens,
    csv: String,
    fields: &'static [&'static str],
    order: Option<&'static str>,
    group: Option<&'static str>,
    target: Option<&'static str>,
}

impl Case {
    fn input(&self) -> (Vec<&str>, Vec<Vec<&str>>) {
        let mut lines = self.csv.lines();
        let headers: Vec<_> = lines.next().unwrap().split(',').collect();
        let rows = lines
            .map(|line| {
                assert!(!line.contains('"'));
                let cells: Vec<_> = line.split(',').collect();
                assert_eq!(cells.len(), headers.len());
                cells
            })
            .collect();
        (headers, rows)
    }
}

fn delivery(variant: usize) -> Case {
    let mut csv = String::from("event_time,carrier,region,shipment_id,delivery_minutes\n");
    let mut id = 0;
    for week in 0..2 {
        for day in 0..7 {
            for (region, carrier, daily, base, shift) in [
                ("North", "A", 3 + variant % 3 + week, 25, 45),
                ("North", "B", 2 + week, 49, 58),
                ("South", "A", 2, 30, 1),
                ("South", "B", 3 - week, 36, 3),
            ] {
                for sample in 0..daily {
                    id += 1;
                    let date = 17 + week * 7 + day;
                    let minutes = base + week * shift + variant + (day + sample) % 4;
                    writeln!(
                        csv,
                        "2026-08-{date},{carrier},{region},D{variant}-{id},{minutes}.5"
                    )
                    .unwrap();
                }
            }
        }
    }
    Case {
        lens: Lens::ChangeInvestigation,
        csv,
        fields: &["event_time", "region", "delivery_minutes", "carrier"],
        order: Some("event_time"),
        group: Some("region"),
        target: Some("delivery_minutes"),
    }
}

fn churn(variant: usize) -> Case {
    let mut csv = String::from(
        "customer_id,snapshot_date,tenure_months,usage_30d,cancellation_date,churn_next_30d\n",
    );
    for row in 0..(24 + variant) {
        let target = usize::from(row % (3 + variant % 3) == 0);
        let cancellation = if target == 1 || row % (8 + variant) == 1 {
            "2026-09-19"
        } else {
            ""
        };
        writeln!(
            csv,
            "C{variant}-{row},2026-08-{:02},{},{},{cancellation},{target}",
            1 + row % 20,
            6 + row * 2 + variant,
            26 + (row * 7 + variant) % 19,
        )
        .unwrap();
    }
    Case {
        lens: Lens::ModelReadiness,
        csv,
        fields: &["tenure_months", "usage_30d", "cancellation_date"],
        order: Some("snapshot_date"),
        group: None,
        target: Some("churn_next_30d"),
    }
}

fn suppliers(variant: usize) -> Case {
    let mut csv = String::from("id,name,address,tax_id,contact_domain\n");
    for (index, (address, tax, domain)) in [
        ("Bay Street", "A", "pier.example"),
        ("Bay Street", "B", "pier.example"),
        ("Oak Street", "C", "mill.example"),
        (
            if variant.is_multiple_of(2) {
                "Oak Avenue"
            } else {
                "Oak Street"
            },
            "C",
            "mill.example",
        ),
        (
            if variant.is_multiple_of(3) {
                "Jetty Road"
            } else {
                "Bay Street"
            },
            "D",
            "jetty.example",
        ),
        ("Hill Road", "E", "cedar.example"),
    ]
    .into_iter()
    .enumerate()
    {
        writeln!(
            csv,
            "S{variant}-{index},Supplier {index},{address},T{variant}-{tax},{domain}"
        )
        .unwrap();
    }
    Case {
        lens: Lens::EntityLinkReview,
        csv,
        fields: &["address", "tax_id", "contact_domain"],
        order: None,
        group: None,
        target: None,
    }
}

fn find<'a>(run: &'a AnalysisRun, stage: Stage, title: &str) -> &'a Finding {
    let findings: Vec<_> = run
        .findings
        .iter()
        .filter(|f| f.stage == stage && f.title == title)
        .collect();
    assert_eq!(findings.len(), 1, "{stage:?} / {title}");
    findings[0]
}

fn table(finding: &Finding) -> &[Vec<String>] {
    let Some(FindingData::Table { rows, .. }) = &finding.data else {
        panic!("missing table for {}", finding.title);
    };
    rows
}

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= CHART_TOLERANCE,
        "expected {expected} ± {CHART_TOLERANCE}, got {actual}"
    );
}

fn count_mark(mark: &ChartMark, index: usize, count: u64, denominator: u64) {
    assert_eq!(mark.count, Some(count), "{} count", mark.label);
    assert_eq!(
        mark.denominator,
        Some(denominator),
        "{} denominator",
        mark.label
    );
    assert_eq!(mark.table_row, Some(index));
}

fn distributions_and_missingness(case: &Case, run: &AnalysisRun) -> BTreeSet<(Stage, String)> {
    let (headers, rows) = case.input();
    let population = rows.len() as u64;
    let mut figures = BTreeSet::new();
    let mut missing = BTreeMap::new();
    for field in case.fields {
        let column = headers.iter().position(|name| name == field).unwrap();
        let values: Vec<_> = rows
            .iter()
            .map(|row| row[column])
            .filter(|cell| !cell.is_empty())
            .collect();
        let present = values.len() as u64;
        missing.insert(*field, population - present);
        // The fixture declares tax_id as an identifier, and date fields do not get a distribution.
        if *field == "tax_id"
            || values
                .iter()
                .all(|cell| chrono::NaiveDate::parse_from_str(cell, "%Y-%m-%d").is_ok())
        {
            continue;
        }
        let title = format!("Distribution of {field}");
        if let Ok(mut numbers) = values
            .iter()
            .map(|cell| cell.parse::<f64>())
            .collect::<Result<Vec<_>, _>>()
        {
            numbers.sort_by(f64::total_cmp);
            let (&min, &max) = numbers.first().zip(numbers.last()).unwrap();
            if min == max {
                continue;
            }
            let finding = find(run, Stage::Extract, &title);
            assert_eq!(finding.denominator, Some(present));
            let chart = finding.chart.as_ref().unwrap();
            assert_eq!(chart.kind, ChartKind::Histogram);
            assert_eq!(chart.x_label.as_deref(), Some(*field));
            assert_eq!((chart.marks.len(), table(finding).len()), (4, 4));
            for (index, mark) in chart.marks.iter().enumerate() {
                let edge = |i: usize| min + (max - min) * i as f64 / 4.0;
                let (lower, upper) = (edge(index), edge(index + 1));
                let count = numbers
                    .iter()
                    .filter(|&&value| {
                        value >= lower && (value < upper || index == 3 && value == upper)
                    })
                    .count() as u64;
                let [actual_lower, actual_upper] = mark.bounds.as_ref().unwrap();
                close(actual_lower.as_f64().unwrap(), lower);
                close(actual_upper.as_f64().unwrap(), upper);
                assert_eq!(mark.value.as_u64(), Some(count));
                count_mark(mark, index, count, present);
                assert_eq!(
                    table(finding)[index],
                    [mark.label.clone(), count.to_string()]
                );
            }
        } else {
            let mut counts = BTreeMap::<&str, u64>::new();
            for value in values {
                *counts.entry(value).or_default() += 1;
            }
            if counts.len() < 2 || counts.len() as u64 == present {
                continue;
            }
            assert!(counts.len() <= 8, "fixture would truncate categories");
            let finding = find(run, Stage::Extract, &title);
            let chart = finding.chart.as_ref().unwrap();
            assert_eq!(chart.kind, ChartKind::Bars);
            assert_eq!(finding.denominator, Some(present));
            assert_eq!(
                (chart.marks.len(), table(finding).len()),
                (counts.len(), counts.len())
            );
            for (index, mark) in chart.marks.iter().enumerate() {
                let count = counts.remove(mark.label.as_str()).unwrap();
                assert_eq!(mark.value.as_u64(), Some(count));
                count_mark(mark, index, count, present);
                assert_eq!(
                    table(finding)[index],
                    [mark.label.clone(), count.to_string()]
                );
            }
            assert!(counts.is_empty());
        }
        assert!(figures.insert((Stage::Extract, title)));
    }
    let finding = find(run, Stage::Vet, "Missing values by field");
    assert_eq!(finding.denominator, Some(population));
    let chart = finding.chart.as_ref().unwrap();
    assert_eq!(chart.kind, ChartKind::Bars);
    assert_eq!(
        (chart.marks.len(), table(finding).len()),
        (missing.len(), missing.len())
    );
    for (index, mark) in chart.marks.iter().enumerate() {
        let count = missing.remove(mark.label.as_str()).unwrap();
        count_mark(mark, index, count, population);
        close(
            mark.value.as_f64().unwrap(),
            100.0 * count as f64 / population as f64,
        );
        assert_eq!(
            table(finding)[index],
            [
                mark.label.clone(),
                count.to_string(),
                population.to_string()
            ]
        );
    }
    assert!(missing.is_empty());
    figures.insert((Stage::Vet, finding.title.clone()));
    figures
}

async fn supplier_neighborhood(client: &Client, case: &Case, run: &AnalysisRun) {
    let (headers, csv) = case.input();
    let candidates = find(run, Stage::Analyze, "Candidate pair graph");
    let Some(FindingData::Graph { edges, .. }) = &candidates.data else {
        panic!("missing candidate graph");
    };
    let mut pairs = Vec::new();
    for (index, a) in csv.iter().enumerate() {
        for b in &csv[index + 1..] {
            let shared = LINK_FIELDS
                .iter()
                .filter(|&&column| a[column] == b[column])
                .count();
            if shared > 0 {
                pairs.push((a, b, shared));
            }
        }
    }
    // The number of shared fields is strictly monotone in Jaccard for these complete, three-field fixtures.
    pairs.sort_by_key(|(_, _, shared)| std::cmp::Reverse(*shared));
    let (first, second, _) = pairs[0];
    let edge = &edges[0];
    let first_id = &edge.from;
    let second_id = &edge.to;
    for (id, row) in [(first_id, first), (second_id, second)] {
        let AnalysisResponse::Evidence(saved) = client
            .analysis(AnalysisRequest::Evidence {
                scope: run.scope.clone(),
                row_id: id.clone(),
            })
            .await
            .unwrap()
        else {
            panic!("candidate endpoint unavailable");
        };
        assert_eq!(&saved.id, id);
        assert!(saved
            .values
            .iter()
            .map(Option::as_deref)
            .eq(row.iter().copied().map(Some)));
    }

    let quality = find(run, Stage::Analyze, "Link field quality");
    assert_eq!(quality.denominator, Some(csv.len() as u64));
    let comparison = find(run, Stage::Analyze, "Highest-ranked candidate");
    assert_eq!(comparison.denominator, Some(2));
    assert_eq!(comparison.evidence, [first_id.clone(), second_id.clone()]);
    assert_eq!((table(quality).len(), table(comparison).len()), (3, 3));
    let mut expected = BTreeSet::new();
    let mut neighborhood = BTreeSet::new();
    for (index, column) in LINK_FIELDS.into_iter().enumerate() {
        let field = headers[column];
        let mut occurrences = BTreeMap::<&str, usize>::new();
        for row in &csv {
            *occurrences.entry(row[column]).or_default() += 1;
        }
        let repeated = occurrences.values().filter(|&&count| count > 1).count();
        assert_eq!(
            table(quality)[index],
            [
                field.to_owned(),
                "0".into(),
                "0".into(),
                repeated.to_string()
            ]
        );
        let same = first[column] == second[column];
        assert_eq!(
            table(comparison)[index],
            [
                field,
                first[column],
                second[column],
                if same {
                    "Shared value"
                } else {
                    "Different values"
                }
            ]
        );
        if same {
            let hub = format!("{field} = {}", first[column].to_lowercase());
            for row in csv.iter().filter(|row| row[column] == first[column]) {
                neighborhood.insert(row[0]);
                expected.insert((row[0].to_owned(), hub.clone()));
            }
        }
    }

    let preview = find(
        run,
        Stage::Analyze,
        "Neighborhood of the highest-ranked pair",
    );
    assert_eq!(preview.denominator, Some(neighborhood.len() as u64));
    let Some(FindingData::Graph { nodes, edges }) = &preview.data else {
        panic!("missing neighborhood graph");
    };
    let hubs: BTreeMap<_, _> = nodes
        .iter()
        .filter(|node| node.id.starts_with("attribute/"))
        .map(|node| (&node.id, &node.label))
        .collect();
    let mut records = BTreeMap::new();
    for node in nodes
        .iter()
        .filter(|node| !node.id.starts_with("attribute/"))
    {
        let row_id = node.id.strip_prefix("row/").unwrap();
        let AnalysisResponse::Evidence(saved) = client
            .analysis(AnalysisRequest::Evidence {
                scope: run.scope.clone(),
                row_id: row_id.to_owned(),
            })
            .await
            .unwrap()
        else {
            panic!("neighborhood endpoint unavailable");
        };
        assert_eq!(saved.id, row_id);
        let source_id = saved.values[0].as_ref().unwrap();
        let source = csv.iter().find(|row| row[0] == source_id).unwrap();
        assert!(saved
            .values
            .iter()
            .map(Option::as_deref)
            .eq(source.iter().copied().map(Some)));
        assert!(records.insert(&node.id, source_id.clone()).is_none());
    }
    assert_eq!(nodes.len(), records.len() + hubs.len());
    assert_eq!(records.len(), neighborhood.len());
    assert_eq!(
        hubs.len(),
        expected
            .iter()
            .map(|(_, hub)| hub)
            .collect::<BTreeSet<_>>()
            .len()
    );
    assert_eq!(edges.len(), expected.len());
    for edge in edges {
        assert_eq!(edge.kind, GraphEdgeKind::SharedAttribute);
        assert!(expected.remove(&(records[&edge.from].clone(), hubs[&edge.to].clone())));
    }
    assert!(expected.is_empty());
}

async fn audit(client: &Client, case: &Case, run: &AnalysisRun) -> usize {
    let (_, rows) = case.input();
    let count = rows.len() as u64;
    assert_eq!(run.lens, case.lens);
    for stage in [Stage::Analyze, Stage::Verify, Stage::Publish] {
        let receipt = run
            .receipts
            .iter()
            .find(|receipt| receipt.stage == stage)
            .unwrap();
        assert_eq!(receipt.status, StageStatus::Complete, "{stage:?}");
        assert_eq!(
            (receipt.rows_read, receipt.rows_total),
            (count, Some(count))
        );
        if stage == Stage::Verify {
            assert!(matches!(
                receipt.verification,
                Some(VerificationReceipt::Passed { .. })
            ));
        }
    }
    let mut expected = distributions_and_missingness(case, run);
    let titles: &[&str] = match case.lens {
        Lens::ChangeInvestigation => {
            evidence_audit::delivery(case.csv.as_bytes(), run);
            &[
                "Change in mean delivery_minutes",
                "Change in mean delivery_minutes within North",
            ]
        }
        Lens::ModelReadiness => {
            evidence_audit::churn(case.csv.as_bytes(), run);
            &[
                "Target coverage and holdout",
                "Features unavailable at prediction time",
            ]
        }
        Lens::EntityLinkReview => {
            evidence_audit::suppliers(client, case.csv.as_bytes(), run).await;
            supplier_neighborhood(client, case, run).await;
            &[
                "Ranked record pairs",
                "Candidate pair graph",
                "Neighborhood of the highest-ranked pair",
            ]
        }
        _ => unreachable!(),
    };
    expected.extend(
        titles
            .iter()
            .map(|title| (Stage::Analyze, (*title).to_owned())),
    );
    let mut actual = BTreeSet::new();
    for finding in &run.findings {
        if finding.chart.is_some() || matches!(&finding.data, Some(FindingData::Graph { .. })) {
            assert!(
                actual.insert((finding.stage, finding.title.clone())),
                "duplicate figure {}",
                finding.title
            );
        }
    }
    assert_eq!(actual, expected, "unreviewed or absent chart or graph");
    actual.len()
}

#[tokio::test]
#[ignore = "30-publication Embedded EVD-2 evidence run"]
async fn audit_thirty_mixed_saved_briefs() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let state_dir = home.path().join("state");
    let start = || async {
        Arc::new(
            LocalIpcClient::spawn_command(
                spawn_local_ipc_command(&state_dir),
                "evd2-mixed-briefs",
                "1.0.0",
            )
            .await
            .unwrap(),
        )
    };
    let ipc = start().await;
    let base = Client::from_local_ipc(Arc::clone(&ipc));
    let registration =
        register_analysis_workstation(&base, "evd2-brief-registration", "evd2-brief-installation")
            .await;
    let client = base.with_registered_context(&registration).unwrap();
    let mut saved = Vec::new();
    let mut unique_jobs = BTreeSet::new();
    let mut unique_revisions = BTreeSet::new();
    for variant in 0..CASES_PER_LENS {
        for case in [delivery(variant), churn(variant), suppliers(variant)] {
            let label = format!("evd2-{}", saved.len());
            let path = data.path().join(format!("{label}.csv"));
            tokio::fs::write(&path, case.csv.as_bytes()).await.unwrap();
            let dataset = client
                .upload_analysis_csv(
                    tokio::fs::File::open(&path).await.unwrap(),
                    label.clone(),
                    CsvDelimiter::Comma,
                )
                .await
                .unwrap();
            assert_eq!(dataset.row_count, Some(case.input().1.len() as u64));
            assert!(unique_revisions.insert(dataset.revision.clone()));
            let mut scope = AnalysisScope::new(dataset.key, dataset.revision);
            scope.fields = case
                .fields
                .iter()
                .map(|field| (*field).to_owned())
                .collect();
            scope.order_field = case.order.map(str::to_owned);
            scope.group_field = case.group.map(str::to_owned);
            scope.target_field = case.target.map(str::to_owned);
            let queued = analysis_run(
                &client,
                AnalysisRequest::Run {
                    scope,
                    lens: case.lens,
                    mode: RunMode::Continue,
                    request_id: label,
                },
            )
            .await;
            let run =
                await_analysis_with_timeout(&client, &queued.job_id, Duration::from_secs(90)).await;
            assert!(unique_jobs.insert(run.job_id.clone()));
            saved.push((case, run));
        }
    }
    assert_eq!(saved.len(), 30);
    drop(client);
    drop(base);
    assert!(ipc.shutdown("evd2-restart").await.unwrap().checkpointed);

    let reopened = start().await;
    assert_ne!(
        ipc.ready_snapshot().unwrap().instance_id,
        reopened.ready_snapshot().unwrap().instance_id
    );
    let base = Client::from_local_ipc(Arc::clone(&reopened));
    let client = base.with_registered_context(&registration).unwrap();
    let mut figures = 0;
    for (case, before) in &saved {
        let AnalysisResponse::Latest(Some(after)) = client
            .analysis(AnalysisRequest::Latest {
                scope: before.scope.clone(),
                lens: before.lens,
            })
            .await
            .unwrap()
        else {
            panic!("missing saved publication {}", before.job_id);
        };
        assert_eq!(&after, before);
        figures += audit(&client, case, &after).await;
    }
    drop(client);
    drop(base);
    assert!(
        reopened
            .shutdown("evd2-verified")
            .await
            .unwrap()
            .checkpointed
    );
    eprintln!("EVD-2 briefs={} charts_and_graphs={figures} exact_counts=true table_abs_tolerance=0.000500001 chart_abs_tolerance={CHART_TOLERANCE}", saved.len());
}
