//! Complementary evidence views within a single saved, pinned analysis run.

use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::analysis::UNKNOWN_PROVENANCE;
use fleetworks_contracts::visual_discovery::select;
use fleetworks_contracts::visual_discovery::Candidate;
use fleetworks_contracts::visual_discovery::Family;

/// Do not infer temporal order, identity, or causality from the selected renderer.
fn question(run: &AnalysisRun, finding: &Finding) -> Option<Family> {
    if let Some(FindingData::Graph { edges, .. }) = &finding.data {
        if edges.iter().any(|edge| {
            !matches!(
                edge.kind,
                GraphEdgeKind::Recorded | GraphEdgeKind::SharedAttribute
            )
        }) {
            return None;
        }
    }
    if let Some(chart) = &finding.chart {
        if !chart.marks.is_empty() && !chart.unit.trim().is_empty() {
            let ordered = chart
                .marks
                .iter()
                .filter(|mark| mark.position.is_some())
                .take(2)
                .count()
                == 2;
            let family = match chart.kind {
                ChartKind::Paired
                    if chart.comparison_labels.is_some()
                        && chart.marks.iter().all(|mark| mark.comparison.is_some()) =>
                {
                    Some(Family::Comparison)
                }
                ChartKind::Histogram if chart.marks.iter().all(|mark| mark.bounds.is_some()) => {
                    Some(Family::Distribution)
                }
                ChartKind::Line if ordered => Some(
                    if run.lens == Lens::ChangeInvestigation && chart.x_label.is_some() {
                        Family::Time
                    } else {
                        Family::Sequence
                    },
                ),
                ChartKind::Points if ordered => Some(Family::Sequence),
                ChartKind::Bars | ChartKind::Dots => Some(match finding.lens.unwrap_or(run.lens) {
                    Lens::Sentinel | Lens::ModelReadiness | Lens::Oracle => Family::Coverage,
                    Lens::ChangeInvestigation | Lens::Ensemble => Family::Comparison,
                    _ if finding.stage == Stage::Vet => Family::Coverage,
                    _ => Family::Distribution,
                }),
                _ => None,
            };
            if family.is_some() {
                return family;
            }
        }
    }
    match &finding.data {
        Some(FindingData::Graph { nodes, edges })
            if !edges.is_empty()
                && edges.iter().all(|edge| {
                    nodes.iter().any(|node| node.id == edge.from)
                        && nodes.iter().any(|node| node.id == edge.to)
                }) =>
        {
            Some(Family::Relationship)
        }
        Some(FindingData::Table { columns, rows })
            if !columns.is_empty()
                && !rows.is_empty()
                && rows.iter().all(|row| row.len() == columns.len()) =>
        {
            Some(match finding.lens.unwrap_or(run.lens) {
                Lens::Sentinel | Lens::ModelReadiness | Lens::Oracle => Family::Coverage,
                Lens::Resolve | Lens::Nexus | Lens::EntityLinkReview => Family::Relationship,
                Lens::Ensemble | Lens::ChangeInvestigation => Family::Comparison,
                Lens::Pulse => Family::Sequence,
                _ if finding.stage == Stage::Vet => Family::Coverage,
                _ => Family::Distribution,
            })
        }
        _ => None,
    }
}

fn evidence_count(finding: &Finding) -> usize {
    if let Some(coverage) = finding.coverage {
        return usize::try_from(coverage.rows_examined).unwrap_or(usize::MAX);
    }
    if let Some(denominator) = finding.denominator {
        return usize::try_from(denominator).unwrap_or(usize::MAX);
    }
    finding
        .collected_evidence_ids()
        .iter()
        .filter(|id| !id.trim().is_empty())
        .count()
}

fn candidate(run: &AnalysisRun, finding: &Finding, current: bool) -> Option<(Candidate, Family)> {
    if !matches!(
        finding.verification,
        Verification::Observed | Verification::Verified
    ) || finding.title.trim().is_empty()
        || finding.method.trim().is_empty()
        || finding
            .provenance
            .as_ref()
            .is_some_and(|p| p.revision != UNKNOWN_PROVENANCE && p.revision != run.scope.revision)
    {
        return None;
    }
    let evidence = evidence_count(finding);
    if evidence == 0 {
        return None;
    }
    let family = question(run, finding)?;
    // The encoding kind is absent deliberately. A bar/dot rendering of an
    // identical named measure, method, axes, period and source is one view.
    // Keep legacy titles in the key because they distinguish different
    // measures even when old receipts lack role bindings.
    let mut roles: Vec<_> = finding
        .provenance
        .iter()
        .flat_map(|p| &p.roles)
        .map(|binding| (&binding.role, &binding.field))
        .collect();
    roles.sort_unstable();
    let axes = finding
        .chart
        .as_ref()
        .map(|chart| (&chart.unit, &chart.x_label, &chart.comparison_labels));
    let key = serde_json::to_string(&(
        &run.scope,
        finding.lens.unwrap_or(run.lens),
        &finding.title,
        &finding.method,
        roles,
        axes,
        finding.denominator,
        finding.coverage,
    ))
    .ok()?;
    let score = if current {
        u16::MAX
    } else if finding.verification == Verification::Verified {
        200
    } else {
        100
    };
    Some((Candidate::new(key, family, score, evidence), family))
}

/// Return at most two alternate indices in the caller's existing finding
/// picker. The picker index is distinct from the durable run finding index.
/// Nothing is recomputed or selected from another run, stage or revision.
pub(super) fn related(
    run: &AnalysisRun,
    findings: &[(usize, &Finding)],
    current: usize,
) -> Vec<(usize, Family)> {
    ranked(run, findings, current, |_| true)
        .into_iter()
        .filter(|(position, _)| *position != current)
        .take(2)
        .collect()
}

/// Apply the same evidence and duplicate checks before composing a product.
pub(super) fn ranked(
    run: &AnalysisRun,
    findings: &[(usize, &Finding)],
    current: usize,
    accepts: impl Fn(Family) -> bool,
) -> Vec<(usize, Family)> {
    if !crate::analysis::published(run) || current >= findings.len() {
        return Vec::new();
    }
    let eligible: Vec<_> = findings
        .iter()
        .enumerate()
        .filter_map(|(position, (_, finding))| {
            candidate(run, finding, position == current)
                .filter(|(_, family)| accepts(*family))
                .map(|(ranked, family)| (position, ranked, family))
        })
        .collect();
    let candidates: Vec<_> = eligible
        .iter()
        .map(|(_, candidate, _)| candidate.clone())
        .collect();
    select(&candidates, 3)
        .into_iter()
        .map(|index| (eligible[index].0, eligible[index].2))
        .collect()
}

pub(super) fn label(family: Family) -> &'static str {
    match family {
        Family::Distribution => "Distribution",
        Family::Comparison => "Comparison",
        Family::Association => "Association",
        Family::Time => "Time pattern",
        Family::Relationship => "Relationships",
        Family::Sequence => "Ordered pattern",
        Family::Coverage => "Coverage / checks",
    }
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::AnalysisScope;
    use fleetworks_contracts::analysis::ChartData;
    use fleetworks_contracts::analysis::ChartMark;
    use fleetworks_contracts::analysis::DatasetKey;
    use fleetworks_contracts::analysis::FindingProvenance;
    use fleetworks_contracts::analysis::GraphEdge;
    use fleetworks_contracts::analysis::GraphNode;
    use fleetworks_contracts::analysis::RunMode;
    use fleetworks_contracts::analysis::RunStatus;
    use fleetworks_contracts::analysis::StageReceipt;
    use fleetworks_contracts::analysis::StageStatus;

    use super::*;

    fn run() -> AnalysisRun {
        let mut run = AnalysisRun::new(
            "job".into(),
            AnalysisScope::new(DatasetKey::Actors, "revision".into()),
            Lens::Spectrum,
            RunMode::Full,
        );
        run.status = RunStatus::Completed;
        run.receipts = [Stage::Verify, Stage::Publish]
            .into_iter()
            .map(|stage| StageReceipt::new(stage, StageStatus::Complete))
            .collect();
        run
    }

    fn finding(title: &str, kind: ChartKind) -> Finding {
        let mut finding = Finding::new(
            title.into(),
            String::new(),
            "exact scan".into(),
            Verification::Verified,
        );
        finding.denominator = Some(20);
        let mut marks = vec![
            ChartMark::new("a", 12.into()),
            ChartMark::new("b", 8.into()),
        ];
        for (index, mark) in marks.iter_mut().enumerate() {
            mark.position = i64::try_from(index).ok();
        }
        finding.chart = Some(ChartData::new(kind, "records", marks));
        finding
    }

    #[test]
    fn prefers_complementary_questions_and_deduplicates_renderers() {
        let mut run = run();
        run.findings = vec![
            finding("Field A", ChartKind::Bars),
            finding("Field A", ChartKind::Dots),
            finding("Field B", ChartKind::Bars),
            finding("Order", ChartKind::Points),
        ];
        let findings: Vec<_> = run.findings.iter().enumerate().collect();
        assert_eq!(
            related(&run, &findings, 0),
            vec![(3, Family::Sequence), (2, Family::Distribution)],
        );
    }

    #[test]
    fn excludes_unverified_and_missing_support_and_waits_for_publication() {
        let mut run = run();
        let original = finding("A", ChartKind::Bars);
        let mut unsupported = finding("B", ChartKind::Bars);
        unsupported.verification = Verification::Unsupported;
        let mut inferred = finding("C", ChartKind::Points);
        inferred.verification = Verification::Inferred;
        let mut empty = finding("D", ChartKind::Bars);
        empty.denominator = None;
        let mut stale = finding("Stale revision", ChartKind::Bars);
        let mut provenance = FindingProvenance::unknown("exact scan".into(), None, Vec::new());
        provenance.revision = "other revision".into();
        stale.provenance = Some(provenance);
        run.findings = vec![original, unsupported, inferred, empty, stale];
        let findings: Vec<_> = run.findings.iter().enumerate().collect();
        assert!(related(&run, &findings, 0).is_empty());
        run.status = RunStatus::Running;
        run.findings.push(finding("E", ChartKind::Bars));
        let findings: Vec<_> = run.findings.iter().enumerate().collect();
        assert!(related(&run, &findings, 0).is_empty());
    }

    #[test]
    fn candidate_graph_edges_do_not_become_recommended_relationships() {
        let run = run();
        let mut graph = finding("Connections", ChartKind::Bars);
        graph.chart = None;
        graph.data = Some(FindingData::Graph {
            nodes: vec![
                GraphNode::new("a".into(), "A".into()),
                GraphNode::new("b".into(), "B".into()),
            ],
            edges: vec![
                GraphEdge::new("a".into(), "b".into(), GraphEdgeKind::Recorded),
                GraphEdge::new("b".into(), "a".into(), GraphEdgeKind::Candidate),
            ],
        });
        assert!(candidate(&run, &graph, false).is_none());
        if let Some(FindingData::Graph { edges, .. }) = &mut graph.data {
            edges.truncate(1);
        }
        assert!(matches!(
            candidate(&run, &graph, false),
            Some((_, Family::Relationship))
        ));
    }
}
