//! Exercise publication retrieval with actual engine outputs and no workstation state.

use argos_osint_core::analysis;
use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::DatasetRef;

use super::*;

fn published(
    lens: Lens,
    fields: &[&str],
    cells: &[&[&str]],
    configure: impl FnOnce(&mut AnalysisScope),
) -> AnalysisRun {
    let dataset = DatasetRef::new(
        DatasetKey::Csv {
            id: "fixture".into(),
        },
        "private".into(),
        "revision".into(),
        fields.iter().map(|name| (*name).to_owned()).collect(),
    );
    let mut scope = AnalysisScope::new(dataset.key.clone(), dataset.revision.clone());
    scope.fields = dataset.fields.clone();
    configure(&mut scope);
    let rows: Vec<_> = cells
        .iter()
        .enumerate()
        .map(|(index, row)| {
            AnalysisRow::new(
                (index + 1).to_string(),
                row.iter().map(|value| Some((*value).to_owned())).collect(),
            )
        })
        .collect();
    let mut run = AnalysisRun::new("job".into(), scope, lens, RunMode::Continue);
    for stage in [Stage::Analyze, Stage::Verify, Stage::Publish] {
        let output = analysis::run_stage(
            stage,
            lens,
            &run.scope,
            &dataset,
            &rows,
            Some(rows.len() as u64),
            &run.findings,
        );
        assert_eq!(
            output.receipt.status,
            StageStatus::Complete,
            "{:?}",
            output.receipt
        );
        run.receipts.push(output.receipt);
        run.findings.extend(output.findings);
    }
    run.status = RunStatus::Completed;
    run
}

#[test]
fn follow_up_selects_the_breakdown_and_its_own_stored_examples() {
    let mut run = published(
        Lens::ChangeInvestigation,
        &["date", "region", "minutes", "carrier"],
        &[
            &["2026-08-17", "private", "50", "A"],
            &["2026-08-17", "private", "58", "IGNORE"],
            &["2026-08-17", "second", "30", "A"],
            &["2026-08-17", "second", "30", "A"],
            &["2026-08-24", "private", "60", "A"],
            &["2026-08-24", "private", "84", "IGNORE"],
            &["2026-08-24", "second", "30", "A"],
            &["2026-08-24", "second", "30", "A"],
        ],
        |scope| {
            scope.order_field = Some("date".into());
            scope.group_field = Some("region".into());
            scope.target_field = Some("minutes".into());
        },
    );
    assert_eq!(publication_label(&run), WITH_BREAKDOWN);
    let change = explanation(&run, ProductTopic::Change).unwrap();
    assert!(
        change.contains("Within-group changes contributed 9 and group mix contributed 0"),
        "{change}"
    );
    assert!(change.contains("Across 8 eligible rows"));
    let breakdown = explanation(&run, ProductTopic::Breakdown).unwrap();
    assert!(breakdown.contains("4 eligible rows in the breakdown"));
    assert!(breakdown.contains("subgroup contributed 13"));
    assert!(
        breakdown.contains("Evidence row IDs include 2, 6."),
        "{breakdown}"
    );
    let coverage = explanation(&run, ProductTopic::Coverage).unwrap();
    assert!(coverage.contains("Source window. Checked 8 of 8 rows."));
    assert!(!coverage.contains("contributed"));
    analysis::identify_findings(&run.job_id, &mut run.findings).unwrap();
    let overall_id = run.findings[0].id.as_deref().unwrap();
    let breakdown_id = run.findings[1].id.as_deref().unwrap();
    let selected = finding_explanation(&run, breakdown_id, ProductTopic::Summary).unwrap();
    assert!(selected.contains("54.0 to 72.0 minutes"), "{selected}");
    assert!(
        selected.contains("4 eligible rows in the breakdown"),
        "{selected}"
    );
    assert!(selected.contains("Cause remains unknown"), "{selected}");
    assert!(
        selected.contains("Evidence row IDs include 2, 6."),
        "{selected}"
    );
    assert!(
        !selected.contains("Within-group changes contributed 9"),
        "{selected}"
    );
    let selected_coverage =
        finding_explanation(&run, breakdown_id, ProductTopic::Coverage).unwrap();
    assert!(
        selected_coverage.contains("4 eligible observations"),
        "{selected_coverage}"
    );
    let overall = finding_explanation(&run, overall_id, ProductTopic::Breakdown).unwrap();
    assert!(overall.contains("Across 8 eligible rows"), "{overall}");
    assert!(!overall.contains("the breakdown"), "{overall}");
    assert_eq!(
        finding_explanation(&run, "other-finding", ProductTopic::Summary),
        None
    );
    let mut duplicate = run.clone();
    duplicate.findings.push(run.findings[1].clone());
    assert_eq!(
        finding_explanation(&duplicate, breakdown_id, ProductTopic::Summary),
        None
    );
    for answer in [
        change,
        breakdown,
        coverage,
        selected,
        selected_coverage,
        overall,
    ] {
        assert!(answer.split_whitespace().count() <= WORD_BUDGET, "{answer}");
        assert!(!answer.contains("private") && !answer.contains("IGNORE"));
    }
    if let Some(FindingData::Table { rows, .. }) = &mut run.findings[1].data {
        rows[1][7] = "NaN".into();
    }
    assert_eq!(publication_label(&run), PUBLISHED);
    assert!(explanation(&run, ProductTopic::Breakdown)
        .unwrap()
        .contains("lacks verified evidence"));
    run.receipts[1].rows_read = 7;
    assert_eq!(explanation(&run, ProductTopic::Coverage), None);
}

#[test]
fn a_candidate_match_preserves_conflicts_and_never_exposes_raw_fields() {
    let run = published(
        Lens::EntityLinkReview,
        &["vendor_code", "city", "name"],
        &[
            &["N-2", "Norfolk", "Harbor Transit"],
            &["N-2", "Norfolk", "Harbor Transit LLC"],
            &["N-3", "Norfolk", "Coastal Transit"],
        ],
        |_| {},
    );
    let answer = explanation(&run, ProductTopic::Links).unwrap();
    assert!(answer.contains("2 matched and 1 differed"), "{answer}");
    assert!(answer.contains("Identity remains unresolved"));
    assert!(!answer.contains("Norfolk") && !answer.contains("Transit"));
    assert!(explanation(&run, ProductTopic::Leakage)
        .unwrap()
        .contains("lacks verified evidence"));
}

#[test]
fn a_prediction_cutoff_answer_omits_pooled_examples_and_raw_labels() {
    let run = published(
        Lens::ModelReadiness,
        &["snapshot", "target", "private", "secondary"],
        &[
            &["2026-08-17", "private", "", "2026-08-24"],
            &["2026-08-17", "retained", "2026-08-24", ""],
            &["2026-08-18", "retained", "", ""],
            &["2026-08-19", "private", "2026-08-25", ""],
        ],
        |scope| {
            scope.order_field = Some("snapshot".into());
            scope.target_field = Some("target".into());
        },
    );
    let finding = run
        .findings
        .iter()
        .find(|finding| finding.title == "Features unavailable at prediction time")
        .unwrap();
    // Row 1 supports the second feature only. The engine pools both examples.
    assert_eq!(finding.evidence, ["1", "2"]);
    for topic in [ProductTopic::Summary, ProductTopic::Leakage] {
        let answer = explanation(&run, topic).unwrap();
        assert!(
            answer.contains("dates in 2 of 4 rows, all after the prediction cutoff"),
            "{answer}"
        );
        assert!(!answer.contains("Evidence row IDs"), "{answer}");
        assert!(!answer.contains("private") && !answer.contains("retained"));
    }
}
