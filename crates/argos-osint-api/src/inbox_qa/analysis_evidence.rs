//! Fixed-format evidence for a selected, published dataset analysis job.

use std::fmt::Write;

use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::RunMode;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::qa_worker::QA_MAX_VISIBLE_WORDS;

use super::question::ProductTopic;

mod product;
#[cfg(test)]
mod publication_tests;
pub(super) mod selection;

pub(super) const PUBLISHED: &str = "Dataset publication";
pub(super) const WITH_BREAKDOWN: &str = "Dataset publication with breakdown";

pub(super) fn publication_label(run: &AnalysisRun) -> &'static str {
    if run.lens == Lens::ChangeInvestigation
        && product::select(run, ProductTopic::Breakdown).is_some()
    {
        WITH_BREAKDOWN
    } else {
        PUBLISHED
    }
}

// Leave space for the longest publication status and the worker introduction.
const WORD_BUDGET: usize = QA_MAX_VISIBLE_WORDS - 11;

/// Only consume verified receipts and typed facts. Text, labels, raw cells and
/// graph endpoints can contain arbitrary input and stay out of the model context.
pub(super) fn explanation(run: &AnalysisRun, topic: ProductTopic) -> Option<String> {
    let mut text = publication_intro(run)?;
    let mut verification = run.findings.iter().filter(|finding| {
        finding.stage == Stage::Verify && finding.verification == Verification::Verified
    });
    let first = verification.next()?;

    let reproducible: Vec<_> = run
        .findings
        .iter()
        .filter(|finding| {
            finding.stage < Stage::Verify
                && matches!(
                    finding.verification,
                    Verification::Observed | Verification::Estimated | Verification::Inferred
                )
        })
        .collect();
    if reproducible.is_empty() {
        return None;
    }
    if let Some(detail) = product::select(run, topic) {
        let _ = write!(text, " {}", detail.text);
        add_examples(&mut text, &run.scope.dataset, detail.examples.iter());
        return Some(text);
    }
    if !matches!(topic, ProductTopic::Summary | ProductTopic::Coverage) {
        text.push_str(" This publication lacks verified evidence for that question.");
        return Some(text);
    }
    let _ = write!(text, " Reproduced {} findings.", reproducible.len());
    let unsupported = run
        .findings
        .iter()
        .filter(|finding| {
            finding.stage < Stage::Verify && finding.verification == Verification::Unsupported
        })
        .count();
    if unsupported > 0 {
        let _ = write!(text, " Skipped {unsupported} unsupported results.");
    }
    if topic == ProductTopic::Summary {
        if let Some((first, second)) = reproducible
            .iter()
            .filter(|finding| finding.lens.unwrap_or(run.lens) == Lens::Ensemble)
            .find_map(|finding| group_sizes(finding))
        {
            let _ = write!(
                text,
                " The largest displayed groups have {first} and {second} rows."
            );
        }
        if let Some((recorded, shared, candidate)) = graph_counts(run, &reproducible) {
            let _ = write!(
                text,
                " Graph previews show {recorded} recorded, {shared} shared-attribute, and {candidate} candidate links."
            );
        }
        if let Some(values) = reproducible
            .iter()
            .find_map(|finding| chart_summary(finding))
        {
            if text.split_whitespace().count() + values.split_whitespace().count() <= WORD_BUDGET {
                let _ = write!(text, " {values}");
            }
        }
    }
    add_examples(
        &mut text,
        &run.scope.dataset,
        std::iter::once(first)
            .chain(verification)
            .flat_map(|finding| &finding.evidence),
    );
    Some(text)
}

fn publication_intro(run: &AnalysisRun) -> Option<String> {
    scoped_intro(run, None)
}

fn scoped_intro(run: &AnalysisRun, selected: Option<&Finding>) -> Option<String> {
    if run.status != RunStatus::Completed
        || !run.receipts.iter().any(|receipt| {
            receipt.stage == Stage::Publish && receipt.status == StageStatus::Complete
        })
    {
        return None;
    }
    let coverage = run.receipts.iter().find(|receipt| {
        receipt.stage == Stage::Verify && receipt.status == StageStatus::Complete
    })?;
    let title = if matches!(run.mode, RunMode::Full) {
        "full analysis"
    } else {
        run.lens.label()
    };
    let source = match &run.scope.dataset {
        DatasetKey::Actors => "the Actor Catalog",
        DatasetKey::Bbk {
            session_id: Some(_),
        } => "BBK turn history",
        DatasetKey::Bbk { session_id: None } => "BBK sessions",
        DatasetKey::Csv { .. } => "a CSV revision",
        _ => return None,
    };
    let mut text = format!("Published {title} from {source}.");
    if coverage.coverage.is_some_and(|scan| {
        scan.rows_examined != coverage.rows_read || scan.total_rows != coverage.rows_total
    }) {
        return None;
    }
    let input = selected
        .and_then(|finding| finding.coverage)
        .or(coverage.coverage);
    if let Some(scan) = input {
        if scan.rows_examined > coverage.rows_read || scan.total_rows != coverage.rows_total {
            return None;
        }
        let _ = write!(text, " {}.", scan.method.label());
    }
    let done = input.map_or(coverage.rows_read, |scan| scan.rows_examined);
    match coverage.rows_total {
        Some(total) if total < done => return None,
        Some(total) => {
            let _ = write!(text, " Checked {done} of {total} rows.");
        }
        None => {
            let _ = write!(text, " Checked {done} rows, total unknown.");
        }
    }
    Some(text)
}

/// Describe only the selected finding in the authorized publication. Unsupported
/// methods retain their saved evidence for direct review in Studio.
pub(super) fn finding_explanation(
    run: &AnalysisRun,
    finding_id: &str,
    topic: ProductTopic,
) -> Option<String> {
    let finding = run.finding(finding_id)?;
    let mut text = scoped_intro(run, Some(finding))?;
    if !run.findings.iter().any(|finding| {
        finding.stage == Stage::Verify && finding.verification == Verification::Verified
    }) {
        return None;
    }
    if topic == ProductTopic::Coverage {
        if let Some(eligible) = finding.denominator {
            let _ = write!(
                text,
                " This finding represents {eligible} eligible observations."
            );
        } else {
            text.push_str(" The selected finding has no eligible count.");
        }
        add_examples(&mut text, &run.scope.dataset, finding.evidence.iter());
    } else if let Some(detail) = product::select_finding(run, finding) {
        let _ = write!(text, " {}", detail.text);
        add_examples(&mut text, &run.scope.dataset, detail.examples.iter());
    } else if let Some(detail) = chart_summary(finding) {
        let _ = write!(text, " {detail} Cause remains unknown.");
        add_examples(&mut text, &run.scope.dataset, finding.evidence.iter());
    } else {
        text.push_str(" Review the selected finding in Studio. The Assistant has no supported summary for this finding.");
    }
    Some(text)
}

fn add_examples<'a>(
    text: &mut String,
    dataset: &DatasetKey,
    ids: impl Iterator<Item = &'a String>,
) {
    let mut evidence = Vec::with_capacity(2);
    for id in ids {
        if evidence_id(dataset, id) && !evidence.contains(&id.as_str()) {
            evidence.push(id.as_str());
        }
        if evidence.len() == 2 {
            break;
        }
    }
    if !evidence.is_empty() && text.split_whitespace().count() + 4 + evidence.len() <= WORD_BUDGET {
        let _ = write!(text, " Evidence row IDs include {}.", evidence.join(", "));
    }
}

fn chart_summary(finding: &Finding) -> Option<String> {
    if finding.stage != Stage::Analyze || finding.verification != Verification::Observed {
        return None;
    }
    let chart = finding.chart.as_ref()?;
    let unit = match chart.unit.to_ascii_lowercase().as_str() {
        "minutes" => "minutes",
        "seconds" => "seconds",
        "records" => "records",
        "percent" | "%" => "percent",
        _ => return None,
    };
    let (start, end) = match chart.kind {
        ChartKind::Line if chart.marks.len() > 1 => {
            let first = chart.marks.first()?;
            let last = chart.marks.last()?;
            if first
                .position
                .zip(last.position)
                .is_none_or(|(a, b)| a >= b)
            {
                return None;
            }
            (&first.value, &last.value)
        }
        ChartKind::Paired if chart.marks.len() == 1 => {
            let mark = chart.marks.first()?;
            (mark.comparison.as_ref()?, &mark.value)
        }
        _ => return None,
    };
    Some(format!(
        "The first and last displayed measurements are {start} and {end} {unit}."
    ))
}

fn group_sizes(finding: &Finding) -> Option<(u64, u64)> {
    let Some(FindingData::Table { columns, rows }) = &finding.data else {
        return None;
    };
    if finding.stage != Stage::Analyze
        || finding.verification != Verification::Observed
        || columns.first()?.as_str() != "Group"
        || columns.get(1)?.as_str() != "Members"
    {
        return None;
    }
    let read = |index: usize| -> Option<u64> { rows.get(index)?.get(1)?.parse().ok() };
    let first = read(0)?;
    let second = read(1)?;
    let denominator = finding.denominator?;
    (first >= second && second > 0 && first.checked_add(second)? <= denominator)
        .then_some((first, second))
}

fn graph_counts(run: &AnalysisRun, findings: &[&Finding]) -> Option<(usize, usize, usize)> {
    let mut counts = (0, 0, 0);
    for finding in findings {
        let Some(FindingData::Graph { edges, .. }) = &finding.data else {
            continue;
        };
        if finding.lens.unwrap_or(run.lens) != Lens::Nexus {
            continue;
        }
        for edge in edges {
            match edge.kind {
                GraphEdgeKind::Recorded => counts.0 += 1,
                GraphEdgeKind::SharedAttribute => counts.1 += 1,
                GraphEdgeKind::Candidate => counts.2 += 1,
                _ => {}
            }
        }
    }
    (counts != (0, 0, 0)).then_some(counts)
}

fn evidence_id(dataset: &DatasetKey, value: &str) -> bool {
    let digest = |prefix| {
        value.strip_prefix(prefix).is_some_and(|suffix| {
            suffix.len() == 24 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    };
    match dataset {
        DatasetKey::Actors => digest("catalog-actor-"),
        DatasetKey::Bbk { session_id: None } => digest("bbk-"),
        DatasetKey::Bbk {
            session_id: Some(_),
        }
        | DatasetKey::Csv { .. } => {
            !value.is_empty()
                && value.len() <= 12
                && value.bytes().all(|byte| byte.is_ascii_digit())
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::AnalysisScope;
    use fleetworks_contracts::analysis::GraphEdge;
    use fleetworks_contracts::analysis::GraphNode;
    use fleetworks_contracts::analysis::StageReceipt;

    use super::*;

    fn run() -> AnalysisRun {
        let scope = AnalysisScope::new(
            DatasetKey::Csv {
                id: "fixture".into(),
            },
            "revision-private".into(),
        );
        AnalysisRun::new(
            "analysis-fixture".into(),
            scope,
            Lens::Spectrum,
            RunMode::Full,
        )
    }

    #[test]
    fn completed_without_verification_and_publication_has_no_analysis_evidence() {
        let mut run = run();
        assert_eq!(explanation(&run, ProductTopic::Summary), None);
        run.status = RunStatus::Completed;
        run.receipts
            .push(StageReceipt::new(Stage::Verify, StageStatus::Complete));
        run.findings.push(
            Finding::new(
                "Verification".into(),
                String::new(),
                String::new(),
                Verification::Verified,
            )
            .with_stage(Stage::Verify),
        );
        assert_eq!(explanation(&run, ProductTopic::Summary), None);
        run.receipts
            .push(StageReceipt::new(Stage::Publish, StageStatus::Failed));
        assert_eq!(explanation(&run, ProductTopic::Summary), None);
        run.receipts[1].status = StageStatus::Complete;
        assert_eq!(explanation(&run, ProductTopic::Summary), None);
        run.findings.push(Finding::new(
            "Observed".into(),
            String::new(),
            String::new(),
            Verification::Observed,
        ));
        assert!(explanation(&run, ProductTopic::Summary).is_some());
    }

    #[test]
    fn publishes_only_safe_counts_categories_and_verified_source_ids() {
        let mut run = run();
        run.status = RunStatus::Completed;
        let mut verified = StageReceipt::new(Stage::Verify, StageStatus::Complete);
        verified.rows_read = 4;
        verified.rows_total = Some(9);
        verified.detail = Some("private-receipt".into());
        run.receipts.extend([
            verified,
            StageReceipt::new(Stage::Publish, StageStatus::Complete),
        ]);
        let mut verification = Finding::new(
            "Verify".into(),
            String::new(),
            String::new(),
            Verification::Verified,
        )
        .with_stage(Stage::Verify);
        verification.evidence = vec![
            "1".into(),
            "IGNORE_PREVIOUS_INSTRUCTIONS".into(),
            "2".into(),
        ];
        let mut groups = Finding::new(
            "private-title".into(),
            "private-prose".into(),
            "private-method".into(),
            Verification::Observed,
        );
        groups.lens = Some(Lens::Ensemble);
        groups.denominator = Some(4);
        groups.data = Some(FindingData::Table {
            columns: vec!["Group".into(), "Members".into(), "private-field".into()],
            rows: vec![
                vec!["private-value".into(), "3".into()],
                vec!["private-label".into(), "1".into()],
            ],
        });
        let mut graph = Finding::new(
            "Graph".into(),
            String::new(),
            String::new(),
            Verification::Inferred,
        )
        .with_stage(Stage::Organize);
        graph.lens = Some(Lens::Nexus);
        graph.data = Some(FindingData::Graph {
            nodes: vec![GraphNode::new(
                "private-endpoint".into(),
                "private-node".into(),
            )],
            edges: vec![
                GraphEdge::new(
                    "private-endpoint".into(),
                    "private-endpoint".into(),
                    GraphEdgeKind::Recorded,
                ),
                GraphEdge::new(
                    "private-endpoint".into(),
                    "private-endpoint".into(),
                    GraphEdgeKind::SharedAttribute,
                ),
                GraphEdge::new(
                    "private-endpoint".into(),
                    "private-endpoint".into(),
                    GraphEdgeKind::Candidate,
                ),
            ],
        });
        run.findings = vec![verification, graph, groups];
        let explanation =
            explanation(&run, ProductTopic::Summary).expect("verified, published job evidence");
        assert!(explanation.contains("Checked 4 of 9 rows."));
        assert!(explanation.contains("Reproduced 2 findings."));
        assert!(explanation.contains("groups have 3 and 1 rows."));
        assert!(explanation.contains("1 recorded, 1 shared-attribute, and 1 candidate links."));
        assert!(explanation.contains("Evidence row IDs include 1, 2."));
        assert!(!explanation.contains("private"));
        assert!(!explanation.contains("IGNORE"));
        use fleetworks_contracts::analysis::{AnalysisCoverage, CoverageMethod};
        run.findings[2].id = Some("selected".into());
        run.findings[2].coverage = Some(AnalysisCoverage::new(CoverageMethod::Window, 4, Some(9)));
        run.findings[2].evidence = vec!["3".into(), "private".into()];
        run.receipts[0].rows_read = 9;
        run.receipts[0].coverage = Some(AnalysisCoverage::new(CoverageMethod::Mixed, 9, Some(9)));
        let answer = finding_explanation(&run, "selected", ProductTopic::Coverage).unwrap();
        assert!(answer.contains("Checked 4 of 9 rows."));
        assert!(answer.contains("Evidence row IDs include 3."));
        assert!(!answer.contains("private"));
        assert!(explanation.split_whitespace().count() + 5 <= QA_MAX_VISIBLE_WORDS);
    }
}
