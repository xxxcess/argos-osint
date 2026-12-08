use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::GraphEdgeKind;

use super::run_full_stage;
use super::run_stage;
use super::AnalysisRow;
use super::AnalysisScope;
use super::DatasetRef;
use super::Finding;
use super::FindingData;
use super::FullSource;
use super::Lens;
use super::Stage;
use super::StageStatus;
use super::Verification;

#[test]
fn full_source_products_include_the_suffix_and_verify_their_stored_evidence() {
    let (dataset, scope, _) = fixture();
    let scan = |page_size| {
        let mut scan = FullSource::new(&scope, dataset.clone()).expect("valid pinned scope");
        for start in (0..5_000).step_by(page_size) {
            let page: Vec<_> = (start..(start + page_size).min(5_000))
                .map(|index| {
                    let (day, amount) = if index < 4_096 {
                        ("2026-08-17", "10")
                    } else {
                        ("2026-08-24", "50")
                    };
                    AnalysisRow::new(
                        format!("csv/{index}"),
                        ["North", day, amount, "delivered"]
                            .map(|value| Some(value.to_owned()))
                            .into(),
                    )
                })
                .collect();
            scan.observe_page(&page).expect("valid stored page");
        }
        scan
    };
    let source = scan(64);
    let replay = scan(47);
    for (lens, title, expected_row) in [
        (
            Lens::Pulse,
            "Weekly trend",
            vec!["North", "2026-08-24", "904", "904", "50.000"],
        ),
        (
            Lens::Ensemble,
            "Group comparison",
            vec!["North", "5000", "5000", "17.232"],
        ),
    ] {
        let mut findings = Vec::new();
        for stage in Stage::ALL
            .into_iter()
            .take_while(|stage| *stage < Stage::Verify)
        {
            let output = source.run_stage(stage, lens, &findings);
            assert_eq!(output.receipt.rows_read, 5_000);
            assert_eq!(output.receipt.rows_total, Some(5_000));
            findings.extend(output.findings);
        }
        let result = findings
            .iter()
            .find(|finding| finding.title == title)
            .expect("full-source product");
        let Some(FindingData::Table { rows, .. }) = &result.data else {
            panic!("expected a product table");
        };
        assert_eq!(rows[0], expected_row);
        let chart = result.chart.as_ref().expect("full-source product chart");
        let first_row = chart
            .marks
            .iter()
            .find(|mark| mark.table_row == Some(0))
            .expect("chart mark references the newest/source aggregate row");
        assert_eq!(
            first_row.count,
            if lens == Lens::Pulse {
                Some(904)
            } else {
                Some(5_000)
            }
        );
        assert!(first_row
            .evidence
            .iter()
            .all(|id| result.evidence.contains(id)));
        if lens == Lens::Pulse {
            assert_eq!(chart.kind, ChartKind::Line);
            assert!(first_row.evidence.iter().any(|id| id == "csv/4096"));
        }
        let verified = replay.run_stage(Stage::Verify, lens, &findings);
        assert_eq!(verified.receipt.status, StageStatus::Complete);
        assert_eq!(verified.findings[0].verification, Verification::Verified);
        findings
            .iter_mut()
            .find(|finding| finding.title == title)
            .expect("stored product")
            .evidence
            .push("another-revision/row".to_owned());
        assert_eq!(
            replay
                .run_stage(Stage::Verify, lens, &findings)
                .receipt
                .status,
            StageStatus::Failed,
        );
    }
}

#[test]
fn distribution_charts_retain_exact_bin_counts_and_evidence() {
    let (mut dataset, mut scope, _) = fixture();
    dataset.fields = ["duration", "carrier", "shipment_id"]
        .map(str::to_owned)
        .into();
    scope = AnalysisScope::new(scope.dataset, scope.revision);
    let rows: Vec<_> = [0, 1, 2, 3, 4, 4]
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let label = if index < 4 { "Atlas" } else { "Boreal" };
            AnalysisRow::new(
                format!("csv/{index}"),
                [value.to_string(), label.to_owned(), index.to_string()]
                    .map(Some)
                    .into(),
            )
        })
        .collect();
    let total = Some(rows.len() as u64);
    let mut output = run_stage(
        Stage::Extract,
        Lens::Spectrum,
        &scope,
        &dataset,
        &rows,
        total,
        &[],
    );
    let charts: Vec<_> = output
        .findings
        .iter()
        .filter_map(|finding| finding.chart.as_ref())
        .collect();
    assert_eq!(charts.len(), 2, "shipment identifiers use the column table");
    assert_eq!(charts[0].kind, ChartKind::Histogram);
    assert_eq!(charts[0].x_label.as_deref(), Some("duration"));
    let counts: Vec<_> = charts[0]
        .marks
        .iter()
        .map(|mark| mark.value.as_u64())
        .collect();
    assert_eq!(counts, [Some(1), Some(1), Some(1), Some(3)]);
    assert_eq!(charts[0].marks[3].evidence, ["csv/3"]);
    assert_eq!(charts[1].kind, ChartKind::Bars);
    assert_eq!(charts[1].marks[0].count, Some(4));
    assert_eq!(charts[1].marks[0].denominator, Some(6));
    let verified = run_stage(
        Stage::Verify,
        Lens::Spectrum,
        &scope,
        &dataset,
        &rows,
        total,
        &output.findings,
    );
    assert_eq!(verified.receipt.status, StageStatus::Complete);
    let chart = output
        .findings
        .iter_mut()
        .find_map(|finding| finding.chart.as_mut())
        .unwrap();
    chart.marks[3].value = 4_u64.into();
    let rejected = run_stage(
        Stage::Verify,
        Lens::Spectrum,
        &scope,
        &dataset,
        &rows,
        total,
        &output.findings,
    );
    assert_eq!(rejected.receipt.status, StageStatus::Failed);
}

fn fixture() -> (DatasetRef, AnalysisScope, Vec<AnalysisRow>) {
    let key = DatasetKey::Csv {
        id: "source".to_owned(),
    };
    let dataset = DatasetRef::new(
        key.clone(),
        "Synthetic records".to_owned(),
        "revision".to_owned(),
        ["group", "step", "amount", "outcome"]
            .map(str::to_owned)
            .into(),
    );
    let mut scope = AnalysisScope::new(key, dataset.revision.clone());
    scope.group_field = Some("group".to_owned());
    scope.order_field = Some("step".to_owned());
    scope.target_field = Some("amount".to_owned());
    let rows = (0..30)
        .map(|index| {
            let values = [
                "group-a".to_owned(),
                (index + 1).to_string(),
                (index * 10).to_string(),
                if index % 2 == 0 { "ok" } else { "fail" }.to_owned(),
            ];
            AnalysisRow::new(
                format!("csv/{index}"),
                values.into_iter().map(Some).collect(),
            )
        })
        .collect();
    (dataset, scope, rows)
}

#[test]
fn full_run_fans_out_with_one_profile_and_verifies_every_lens() {
    let (dataset, scope, rows) = fixture();
    let total = Some(rows.len() as u64);
    let mut findings = Vec::new();
    for stage in Stage::ALL {
        let output = run_full_stage(stage, &scope, &dataset, &rows, total, &findings);
        assert_eq!(
            output.receipt.status,
            StageStatus::Complete,
            "{stage:?}: {:?}",
            output.receipt.detail
        );
        findings.extend(output.findings);
    }
    assert_eq!(
        findings
            .iter()
            .filter(|finding| finding.title == "Column profile")
            .count(),
        1
    );
    assert!(findings
        .iter()
        .any(|finding| finding.lens == Some(Lens::Pulse)
            && finding.verification == Verification::Estimated));
    assert!(findings.iter().any(|finding| {
        finding.lens == Some(Lens::Spectrum)
            && finding.title == "First principal component"
            && finding.detail.contains("100.0%")
    }));
    assert!(findings
        .iter()
        .any(|finding| finding.lens == Some(Lens::Oracle)
            && finding.verification == Verification::Unsupported));
    for lens in Lens::ALL {
        assert!(
            findings.iter().any(|finding| finding.lens == Some(lens)
                && finding.stage == Stage::Verify
                && finding.verification == Verification::Verified),
            "{lens:?} lacks verification"
        );
    }
}

#[test]
fn verification_rejects_altered_calculation_or_foreign_evidence() {
    let (dataset, scope, rows) = fixture();
    let total = Some(rows.len() as u64);
    let mut findings = run_stage(
        Stage::Extract,
        Lens::Spectrum,
        &scope,
        &dataset,
        &rows,
        total,
        &[],
    )
    .findings;
    let status = |findings: &[Finding]| {
        run_stage(
            Stage::Verify,
            Lens::Spectrum,
            &scope,
            &dataset,
            &rows,
            total,
            findings,
        )
        .receipt
        .status
    };
    assert_eq!(status(&findings), StageStatus::Complete);
    findings[0].evidence.push("another-revision".to_owned());
    assert_eq!(status(&findings), StageStatus::Failed);
    findings[0].evidence.pop();
    findings[0].detail.push_str(" altered");
    assert_eq!(status(&findings), StageStatus::Failed);
}

#[test]
fn bbk_activity_edges_use_canonical_rows_and_do_not_merge_with_derived_edges() {
    let key = DatasetKey::Bbk {
        session_id: Some("session".to_owned()),
    };
    let dataset = DatasetRef::new(
        key.clone(),
        "BBK session".to_owned(),
        "revision".to_owned(),
        ["unit", "turn", "controller"].map(str::to_owned).into(),
    );
    let scope = AnalysisScope::new(key, dataset.revision.clone());
    let rows = [
        AnalysisRow::new(
            "turn-1-knight".to_owned(),
            ["Knight", "1", "human"]
                .map(|value| Some(value.to_owned()))
                .into(),
        ),
        AnalysisRow::new(
            "turn-1-banner".to_owned(),
            ["Banner", "1", "human"]
                .map(|value| Some(value.to_owned()))
                .into(),
        ),
    ];
    let output = run_stage(
        Stage::Organize,
        Lens::Nexus,
        &scope,
        &dataset,
        &rows,
        Some(2),
        &[],
    );
    let edge_kinds: Vec<Vec<GraphEdgeKind>> = output
        .findings
        .iter()
        .filter_map(|finding| {
            let Some(FindingData::Graph { edges, .. }) = &finding.data else {
                return None;
            };
            Some(edges.iter().map(|edge| edge.kind).collect())
        })
        .collect();
    assert_eq!(edge_kinds.len(), 2);
    assert_eq!(edge_kinds[0], vec![GraphEdgeKind::Recorded; 2]);
    assert!(edge_kinds[1]
        .iter()
        .all(|kind| *kind == GraphEdgeKind::SharedAttribute));
}

#[test]
fn forecast_requires_known_whole_scope_and_explicit_order() {
    let (dataset, mut scope, rows) = fixture();
    let sampled = run_stage(
        Stage::Analyze,
        Lens::Pulse,
        &scope,
        &dataset,
        &rows,
        Some(100),
        &[],
    );
    assert!(sampled
        .findings
        .iter()
        .any(|finding| finding.verification == Verification::Unsupported));
    assert!(!sampled
        .findings
        .iter()
        .any(|finding| finding.verification == Verification::Estimated));
    scope.order_field = None;
    let unordered = run_stage(
        Stage::Analyze,
        Lens::Pulse,
        &scope,
        &dataset,
        &rows,
        Some(30),
        &[],
    );
    assert_eq!(unordered.receipt.status, StageStatus::Skipped);
}
