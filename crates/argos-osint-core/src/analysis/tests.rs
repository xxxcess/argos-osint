use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::CoverageMethod;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::FindingProducer;
use fleetworks_contracts::analysis::FindingProvenance;
use fleetworks_contracts::analysis::FindingRole;
use fleetworks_contracts::analysis::GraphEdgeKind;

use super::pca;
use super::run_full_stage;
use super::run_stage;
use super::AnalysisRow;
use super::AnalysisScope;
use super::DatasetRef;
use super::Finding;
use super::FindingData;
use super::FullSource;
use super::Lens;
use super::Source;
use super::Stage;
use super::StageStatus;
use super::Verification;
use super::VerificationReceipt;

fn bind_checkpoint(finding: &mut Finding, scope: &AnalysisScope) {
    finding.provenance = Some(FindingProvenance::new(
        "fixture-owner".to_owned(),
        scope.revision.clone(),
        finding.method.clone(),
        super::scope_roles(scope),
        finding.coverage,
        finding.collected_evidence_ids(),
        FindingProducer::ExplicitRun,
    ));
}

#[test]
fn window_replay_checks_bound_provenance_and_recomputed_values() {
    let (dataset, scope, rows) = fixture();
    let run = |stage, findings: &[Finding]| {
        run_stage(
            stage,
            Lens::Spectrum,
            &scope,
            &dataset,
            &rows,
            Some(rows.len() as u64),
            findings,
        )
    };
    let mut findings = run(Stage::Extract, &[]).findings;
    let verify = |items: &[Finding]| run(Stage::Verify, items).receipt.status;
    assert_eq!(verify(&findings), StageStatus::Complete);
    for finding in &mut findings {
        bind_checkpoint(finding, &scope);
    }
    assert_eq!(verify(&findings), StageStatus::Complete);
    let mut changed = findings.clone();
    changed[0]
        .provenance
        .as_mut()
        .expect("bound checkpoint")
        .revision
        .push_str("-other");
    assert_eq!(verify(&changed), StageStatus::Failed);
    let mut changed = findings.clone();
    changed[0]
        .provenance
        .as_mut()
        .expect("bound checkpoint")
        .evidence_ids
        .push("foreign".to_owned());
    assert_eq!(verify(&changed), StageStatus::Failed);
    findings[0].detail.push_str(" altered");
    assert_eq!(verify(&findings), StageStatus::Failed);
}

#[test]
fn finding_provenance_verifies_canonical_legacy_fallback() {
    let (dataset, scope, rows) = fixture();
    let run = |stage, findings: &[Finding]| {
        run_stage(
            stage,
            Lens::Spectrum,
            &scope,
            &dataset,
            &rows,
            Some(rows.len() as u64),
            findings,
        )
    };
    let mut findings = run(Stage::Extract, &[]).findings;
    for finding in &mut findings {
        finding.coverage = None;
        finding.provenance = Some(finding.resolved_provenance());
    }
    let verify = |items: &[Finding]| run(Stage::Verify, items).receipt.status;
    assert_eq!(verify(&findings), StageStatus::Complete);

    let mut bad_provenance = findings.clone();
    bad_provenance[0]
        .provenance
        .as_mut()
        .expect("legacy provenance")
        .evidence_ids
        .push("foreign".to_owned());
    assert_eq!(verify(&bad_provenance), StageStatus::Failed);

    findings[0].detail.push_str(" altered");
    assert_eq!(verify(&findings), StageStatus::Failed);
}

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
            let coverage = output.receipt.coverage.expect("complete scan coverage");
            assert_eq!(coverage.method, CoverageMethod::FullScan);
            assert_eq!(coverage.rows_examined, 5_000);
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
        for finding in &mut findings {
            bind_checkpoint(finding, &scope);
        }
        let verified = replay.run_stage(Stage::Verify, lens, &findings);
        assert_eq!(verified.receipt.status, StageStatus::Complete);
        assert_eq!(verified.findings[0].verification, Verification::Verified);
        assert_eq!(
            verified.receipt.verification,
            Some(VerificationReceipt::Passed {
                cited_rows: verified.findings[0].evidence.len(),
            })
        );
        findings
            .iter_mut()
            .find(|finding| finding.title == title)
            .expect("stored product")
            .evidence
            .push("another-revision/row".to_owned());
        let rejected = replay.run_stage(Stage::Verify, lens, &findings).receipt;
        assert_eq!(rejected.status, StageStatus::Failed);
        assert_eq!(rejected.verification, Some(VerificationReceipt::Failed));
    }
}

#[test]
fn spectrum_projection_uses_late_rows_and_verifies_across_page_boundaries() {
    let (dataset, scope) = numeric_spectrum_fixture();
    let rows: Vec<_> = (0..5_000)
        .map(|index| {
            let left = index % 4;
            let (left, right) = if index < 4_096 {
                (left, [1, 0, 0, 1][left])
            } else {
                (left * 100, left * 200)
            };
            numeric_spectrum_row(index, left, Some(right.to_string()))
        })
        .collect();
    let scan = |page_size| {
        let mut source =
            FullSource::new_for_lens(&scope, dataset.clone(), Lens::Spectrum).expect("valid scope");
        for page in rows.chunks(page_size) {
            source.observe_page(page).expect("valid page");
        }
        source
    };
    let window = run_stage(
        Stage::Analyze,
        Lens::Spectrum,
        &scope,
        &dataset,
        &rows[..4_096],
        Some(5_000),
        &[],
    );
    assert!(window
        .findings
        .iter()
        .all(|finding| finding.title != "First principal component"));
    let source = scan(64);
    let mut output = source.run_stage(Stage::Analyze, Lens::Spectrum, &[]);
    let projection = output
        .findings
        .iter()
        .find(|finding| finding.title == "First principal component")
        .expect("the correlated suffix produces an eligible projection");
    assert_eq!(projection.denominator, Some(5_000));
    assert_eq!(projection.verification, Verification::Estimated);
    assert_eq!(projection.evidence[0], rows[0].id);
    let Some(FindingData::Table { rows, .. }) = &projection.data else {
        panic!("expected component weights");
    };
    assert_eq!(
        rows.iter().map(|row| row[0].as_str()).collect::<Vec<_>>(),
        ["voltage", "current"],
    );
    let replay = scan(47);
    let verified = replay.run_stage(Stage::Verify, Lens::Spectrum, &output.findings);
    assert_eq!(verified.receipt.status, StageStatus::Complete);
    assert_eq!(verified.findings[0].verification, Verification::Verified);

    let numeric_summary = output.findings.first_mut().expect("numeric summary");
    numeric_summary.limitations =
        vec!["Normalized examples and PCA require a bounded detailed run.".to_owned()];
    let legacy = replay.run_stage(Stage::Verify, Lens::Spectrum, &output.findings[..1]);
    assert_eq!(legacy.receipt.status, StageStatus::Complete);
}

#[test]
fn spectrum_projection_requires_complete_numeric_support_and_keeps_source_scope() {
    let (dataset, scope) = numeric_spectrum_fixture();
    let mut rows: Vec<_> = (0..16)
        .map(|index| numeric_spectrum_row(index, index, Some((index * 100).to_string())))
        .collect();
    let analyze = |rows: &[AnalysisRow]| {
        run_stage(
            Stage::Analyze,
            Lens::Spectrum,
            &scope,
            &dataset,
            rows,
            Some(40),
            &[],
        )
    };
    let output = analyze(&rows);
    let projection = output
        .findings
        .iter()
        .find(|finding| finding.title == "First principal component")
        .expect("scaled copies should share one component");
    assert!(projection.detail.contains("100.0%"));
    assert_eq!(projection.denominator, Some(16));
    assert!(projection
        .limitations
        .iter()
        .any(|limit| limit.contains("16 of 40")));

    rows[15].values[6] = Some("unavailable".to_owned());
    assert!(analyze(&rows)
        .findings
        .iter()
        .all(|finding| finding.title != "First principal component"));
    for row in &mut rows[8..] {
        row.values[6] = None;
    }
    let sparse = analyze(&rows);
    assert!(sparse
        .findings
        .iter()
        .all(|finding| finding.title != "First principal component"));
    assert!(sparse
        .findings
        .iter()
        .any(|finding| finding.title == "Normalized feature preview"));
}

fn numeric_spectrum_fixture() -> (DatasetRef, AnalysisScope) {
    let (mut dataset, mut scope, _) = fixture();
    dataset.fields = [
        "asset_id",
        "category_code",
        "position",
        "series",
        "later",
        "voltage",
        "current",
    ]
    .map(str::to_owned)
    .into();
    scope.order_field = Some("position".to_owned());
    scope.group_field = Some("series".to_owned());
    scope.target_field = Some("later".to_owned());
    (dataset, scope)
}

fn numeric_spectrum_row(index: usize, voltage: usize, current: Option<String>) -> AnalysisRow {
    let mut values = [
        (1_000 + index).to_string(),
        (index % 3).to_string(),
        index.to_string(),
        (index % 5).to_string(),
        (voltage * 2).to_string(),
        voltage.to_string(),
    ]
    .map(Some)
    .to_vec();
    values.push(current);
    AnalysisRow::new(format!("csv/{index}"), values)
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
    assert!(!findings.iter().any(|finding| {
        finding.lens == Some(Lens::Spectrum) && finding.title == "First principal component"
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
fn spectrum_replays_a_legacy_projection_without_reusing_it_for_new_findings() {
    let (dataset, scope, rows) = fixture();
    let total = Some(rows.len() as u64);
    let source = Source {
        scope: &scope,
        dataset: &dataset,
        rows: &rows,
        total_rows: total,
        fields: (0..dataset.fields.len()).collect(),
    };
    let legacy = pca::legacy_first_component(&source, &[1, 2])
        .expect("legacy method included numeric role fields")
        .with_stage(Stage::Analyze);
    let output = run_stage(
        Stage::Verify,
        Lens::Spectrum,
        &scope,
        &dataset,
        &rows,
        total,
        &[legacy],
    );
    assert_eq!(output.receipt.status, StageStatus::Complete);
    assert_eq!(output.findings[0].verification, Verification::Verified);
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
    let mut scope = AnalysisScope::new(key, dataset.revision.clone());
    scope.fields = ["controller", "turn", "unit"].map(str::to_owned).into();
    scope.group_field = Some("controller".to_owned());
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
    let run = |stage, upstream: &[Finding]| {
        run_stage(
            stage,
            Lens::Nexus,
            &scope,
            &dataset,
            &rows,
            Some(2),
            upstream,
        )
    };
    let output = run(Stage::Organize, &[]);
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

    let mut findings = output.findings;
    for finding in &mut findings {
        let provenance = finding.provenance.as_mut().unwrap();
        provenance.owner = "fixture-owner".to_owned();
        assert_eq!(provenance.producer, FindingProducer::DeterministicAnalysis);
        assert_eq!(provenance.coverage, finding.coverage);
    }
    assert_eq!(
        findings[0].resolved_provenance().roles,
        ["unit", "turn"].map(|role| FindingRole::new(role.into(), role.into()))
    );
    assert_eq!(
        findings[1].resolved_provenance().roles,
        ["unit", "turn", "controller"]
            .map(|field| FindingRole::new("attribute".into(), field.into()))
    );
    assert_eq!(
        run(Stage::Verify, &findings).receipt.status,
        StageStatus::Complete
    );

    let mut legacy = findings.clone();
    for finding in &mut legacy {
        bind_checkpoint(finding, &scope);
    }
    assert_eq!(
        run(Stage::Verify, &legacy).receipt.status,
        StageStatus::Complete
    );

    let mut altered = findings.clone();
    altered[0].provenance.as_mut().unwrap().roles.reverse();
    assert_eq!(
        run(Stage::Verify, &altered).receipt.status,
        StageStatus::Failed
    );
    altered[0].provenance = findings[0].provenance.clone();
    altered[0].provenance.as_mut().unwrap().producer = FindingProducer::MiniLmTextEmbedding;
    assert_eq!(
        run(Stage::Verify, &altered).receipt.status,
        StageStatus::Failed
    );

    let mut without_provenance = findings.clone();
    for finding in &mut without_provenance {
        finding.provenance = None;
    }
    super::identify_findings("nexus-job", &mut findings).unwrap();
    super::identify_findings("nexus-job", &mut without_provenance).unwrap();
    assert_eq!(findings[0].id, without_provenance[0].id);
    assert!(findings[0].provenance.is_some());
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

#[test]
fn mixed_batch_matches_pulse_beyond_row_and_byte_limits() {
    let (dataset, scope, _) = fixture();
    for (count, width) in [(48_000, 1), (260, 65_536)] {
        let mut scan = FullSource::new(&scope, dataset.clone()).unwrap();
        let mut standalone =
            FullSource::new_for_lens(&scope, dataset.clone(), Lens::Pulse).unwrap();
        let mut window = Vec::new();
        let mut bytes = 0;
        for index in 0..count {
            let (date, amount) = if index == count - 1 {
                ("2026-08-24", "80")
            } else {
                ("2026-08-17", "10")
            };
            let row = AnalysisRow::new(
                format!("csv/{index}"),
                vec![
                    Some("North".into()),
                    (index != 0).then(|| date.to_owned()),
                    Some(amount.into()),
                    Some("x".repeat(width)),
                ],
            );
            scan.observe_page(std::slice::from_ref(&row)).unwrap();
            standalone.observe_page(std::slice::from_ref(&row)).unwrap();
            bytes += row.id.len() + row.values.iter().flatten().map(String::len).sum::<usize>();
            if window.len() < super::MAX_ANALYSIS_ROWS && bytes <= super::MAX_ANALYSIS_BYTES {
                window.push(row);
            }
        }
        assert_eq!(window.len(), if width == 1 { 4096 } else { 255 });
        let mut findings = Vec::new();
        for stage in Stage::ALL {
            let output = super::run_mixed_stage(stage, &scope, &dataset, &window, &scan, &findings);
            assert_ne!(
                output.receipt.status,
                StageStatus::Failed,
                "{stage:?}: {:?}",
                output.findings
            );
            findings.extend(output.findings);
        }
        let mut trend = findings
            .iter()
            .find(|finding| finding.title == "Weekly trend")
            .unwrap()
            .clone();
        assert_eq!(trend.lens.take(), Some(Lens::Pulse));
        assert_eq!(
            trend,
            standalone
                .run_stage(Stage::Analyze, Lens::Pulse, &[])
                .findings[0]
        );
        assert_eq!(trend.denominator, Some(count - 1));
        assert!(trend.evidence.contains(&format!("csv/{}", count - 1)));
        assert_eq!(trend.coverage.unwrap().rows_examined, count);
        let detailed = findings
            .iter()
            .find(|finding| finding.lens == Some(Lens::Oracle))
            .unwrap();
        let input = detailed.coverage.unwrap();
        assert_eq!(input.method, CoverageMethod::Window);
        assert_eq!(input.rows_examined, window.len() as u64);
        assert_eq!(input.total_rows, Some(count));
    }
}

#[test]
fn distribution_labels_reproduce_exact_ranges_and_counts() {
    for base in [1.0, 100_000.0, -100_000.0, 0.000_001] {
        let values = [
            base,
            base + 0.0001,
            base + 0.0002,
            base + 0.0003,
            base + 0.0004,
        ];
        let chart =
            super::profile::histogram("amount", values.iter().map(|&x| (x, 1, "example")), 5)
                .unwrap();
        let mut total = 0;
        for (i, mark) in chart.marks.iter().enumerate() {
            let (lower, upper) = mark.label[1..mark.label.len() - 1]
                .split_once(", ")
                .unwrap();
            let low: f64 = lower.parse().unwrap();
            let high: f64 = upper.parse().unwrap();
            let bounds = mark.bounds.as_ref().unwrap();
            assert_eq!(
                [Some(low), Some(high)],
                [bounds[0].as_f64(), bounds[1].as_f64()],
                "{}",
                mark.label
            );
            assert!(low < high);
            let closed = i + 1 == chart.marks.len();
            assert!(mark.label.ends_with(if closed { ']' } else { ')' }));
            let expected = values
                .iter()
                .filter(|&&x| x >= low && (x < high || (closed && x == high)))
                .count() as u64;
            assert_eq!(mark.count, Some(expected));
            assert_eq!(mark.value.as_u64(), Some(expected));
            assert_eq!(mark.denominator, Some(5));
            total += expected;
        }
        assert_eq!(total, 5);
    }
}

#[test]
fn distribution_labels_distinguish_colliding_category_previews() {
    let common = "é".repeat(80);
    let a = format!("{common}a");
    let b = format!("{common}b");
    for (left, right) in [(a.as_str(), b.as_str()), ("A B", "A\tB")] {
        let chart =
            super::profile::category_chart([(left, 2, Some("a")), (right, 3, Some("b"))], 5, 2)
                .unwrap();
        assert_ne!(chart.marks[0].label, chart.marks[1].label);
        assert_eq!(chart.marks[0].evidence, ["b"]);
        assert_eq!(chart.marks[1].evidence, ["a"]);
        assert_eq!(chart.marks[0].count, Some(3));
        assert_eq!(chart.marks[1].count, Some(2));
    }
}

#[test]
fn mixed_analysis_replays_forecast_and_rejects_a_substituted_producer() {
    let (mut dataset, mut scope, _) = fixture();
    dataset.fields = vec!["step".into(), "amount".into()];
    scope.group_field = None;
    let rows: Vec<_> = (0..120)
        .map(|index| {
            let value = [3, 5, 8, 5, 2, 1][index % 6];
            AnalysisRow::new(
                format!("row-{index}"),
                vec![Some(index.to_string()), Some(value.to_string())],
            )
        })
        .collect();
    let mut scan = FullSource::new(&scope, dataset.clone()).unwrap();
    for page in rows.chunks(17) {
        scan.observe_page(page).unwrap();
    }
    let analyze = |window: &[AnalysisRow]| {
        super::run_mixed_stage(Stage::Analyze, &scope, &dataset, window, &scan, &[]).findings
    };
    let forecast = |finding: &Finding| {
        finding.lens == Some(Lens::Pulse)
            && matches!(finding.provenance.as_ref().map(|p| &p.producer), Some(FindingProducer::NeuralAnalysis {model, sha256}) if model == "pulse-mlp-v1" && sha256.len() == 64)
    };
    assert!(!analyze(&rows[..119]).iter().any(forecast));
    let mut findings = analyze(&rows);
    super::identify_findings("job", &mut findings).unwrap();
    let index = findings.iter().position(forecast).unwrap();
    let verify = |saved: &[Finding]| {
        super::run_mixed_stage(Stage::Verify, &scope, &dataset, &rows, &scan, saved)
            .receipt
            .status
    };
    let mut saved: Vec<Finding> =
        serde_json::from_slice(&serde_json::to_vec(&findings).unwrap()).unwrap();
    assert_eq!(verify(&findings), StageStatus::Complete, "prior to storage");
    for (old, new) in findings.iter().zip(&saved) {
        assert_eq!(old, new, "{}", old.title);
    }
    assert_eq!(verify(&saved), StageStatus::Complete);
    saved[index].provenance.as_mut().unwrap().producer = FindingProducer::ExplicitRun;
    assert_eq!(verify(&saved), StageStatus::Failed);
    saved[index].provenance = None;
    assert_eq!(verify(&saved), StageStatus::Failed);
}

#[test]
fn resolve_replays_learned_pairs_without_claiming_identity() {
    let (mut dataset, mut scope, _) = fixture();
    dataset.fields = vec!["left".into(), "right".into()];
    scope = AnalysisScope::new(scope.dataset, scope.revision);
    let rows: Vec<_> = (0..192)
        .map(|index| {
            let left = index / 2 % 4;
            let right = index % 2 * 2 + left % 2;
            AnalysisRow::new(
                format!("csv/{index}"),
                vec![Some(format!("r{left}")), Some(format!("s{right}"))],
            )
        })
        .collect();
    let compute = |stage, saved: &[Finding]| {
        run_stage(
            stage,
            Lens::Resolve,
            &scope,
            &dataset,
            &rows,
            Some(192),
            saved,
        )
    };
    let mut findings = compute(Stage::Analyze, &[]).findings;
    let index = findings
        .iter()
        .position(|f| {
            matches!(
                f.provenance.as_ref().map(|p| &p.producer),
                Some(FindingProducer::NeuralAnalysis { .. })
            )
        })
        .unwrap();
    assert_eq!(findings[index].verification, Verification::Inferred);
    assert_eq!(
        compute(Stage::Verify, &findings).receipt.status,
        StageStatus::Complete
    );
    findings[index].evidence.push("unrelated-row".into());
    assert_eq!(
        compute(Stage::Verify, &findings).receipt.status,
        StageStatus::Failed
    );
}
