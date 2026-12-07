use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::GraphEdgeKind;

use super::run_full_stage;
use super::run_stage;
use super::AnalysisRow;
use super::AnalysisScope;
use super::DatasetRef;
use super::Finding;
use super::FindingData;
use super::Lens;
use super::Stage;
use super::StageStatus;
use super::Verification;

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
