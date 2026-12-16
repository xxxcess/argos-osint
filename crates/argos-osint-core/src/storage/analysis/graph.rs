//! Job-owned SurrealDB projections of the bounded Nexus preview.

use std::collections::BTreeMap;

use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::FindingProducer;
use fleetworks_contracts::analysis::FindingProvenance;
use fleetworks_contracts::analysis::GraphEdge;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::GraphNode;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::Verification;
use surrealdb::types::RecordId;
use surrealdb::types::SurrealValue;

use super::super::jobs::{rid, run, take};
use super::super::tx::{Tx, TxError};
use super::hash;

const MAX_PREVIEWS: usize = 2;
const MAX_PREVIEW_NODES: usize = 24;
const MAX_PREVIEW_EDGES: usize = 24;

#[derive(SurrealValue)]
struct Degree {
    label: String,
    incoming: i64,
    outgoing: i64,
}

fn invalid_preview() -> TxError {
    TxError::Abort("analysis_graph_projection_invalid".to_owned())
}

fn edge_kind(kind: GraphEdgeKind) -> Result<&'static str, TxError> {
    match kind {
        GraphEdgeKind::Recorded => Ok("recorded"),
        GraphEdgeKind::SharedAttribute => Ok("shared_attribute"),
        GraphEdgeKind::Candidate => Ok("candidate"),
        _ => Err(invalid_preview()),
    }
}

/// Write only the authorized result previews and return observed degree
/// findings from SurrealDB's directed graph traversals.
pub(super) async fn publish_in(
    tx: &Tx,
    owner: &str,
    analysis: &AnalysisRun,
) -> Result<Vec<Finding>, TxError> {
    let previews: Vec<_> = analysis
        .findings
        .iter()
        .filter(|finding| finding.lens == Some(Lens::Nexus) && finding.stage == Stage::Organize)
        .filter_map(|finding| match finding.data.as_ref() {
            Some(FindingData::Graph { nodes, edges }) if !edges.is_empty() => {
                Some((finding, nodes, edges))
            }
            _ => None,
        })
        .take(MAX_PREVIEWS + 1)
        .collect();
    if previews.is_empty() {
        return Ok(Vec::new());
    }
    if previews.len() > MAX_PREVIEWS {
        return Err(invalid_preview());
    }

    let job = rid("job", &analysis.job_id);
    run(
        tx,
        tx.query(
            "DELETE analysis_graph_edge WHERE job=$job RETURN NONE;
             DELETE analysis_graph_node WHERE job=$job RETURN NONE;",
        )
        .bind(("job", job)),
    )
    .await?;

    let mut findings = Vec::with_capacity(previews.len());
    for (index, (source, nodes, edges)) in previews.into_iter().enumerate() {
        let degrees = project_in(tx, owner, analysis, index, nodes, edges).await?;
        let mut finding = Finding::new(
            format!("{} degrees", source.title),
            format!(
                "The displayed projection contains {} nodes and {} directed edges.",
                nodes.len(),
                edges.len()
            ),
            "SurrealDB one-hop directed graph degree".to_owned(),
            Verification::Observed,
        )
        .with_stage(Stage::Publish);
        finding.lens = Some(Lens::Nexus);
        finding.denominator = Some(nodes.len() as u64);
        finding.coverage = source.coverage;
        finding.evidence.clone_from(&source.evidence);
        finding.limitations.clone_from(&source.limitations);
        finding
            .limitations
            .push("Degrees count the directed edges shown in this preview.".to_owned());
        finding.data = Some(FindingData::Table {
            columns: vec![
                "Node".to_owned(),
                "Incoming".to_owned(),
                "Outgoing".to_owned(),
            ],
            rows: degrees
                .into_iter()
                .map(|degree| {
                    vec![
                        degree.label,
                        degree.incoming.to_string(),
                        degree.outgoing.to_string(),
                    ]
                })
                .collect(),
        });
        let roles = source
            .provenance
            .as_ref()
            .filter(|provenance| provenance.producer == FindingProducer::DeterministicAnalysis)
            .map_or_else(Vec::new, |provenance| provenance.roles.clone());
        finding.provenance = Some(FindingProvenance::new(
            owner.to_owned(),
            analysis.scope.revision.clone(),
            finding.method.clone(),
            roles,
            finding.coverage,
            finding.collected_evidence_ids(),
            FindingProducer::SurrealDbGraph,
        ));
        findings.push(finding);
    }
    Ok(findings)
}

async fn project_in(
    tx: &Tx,
    owner: &str,
    analysis: &AnalysisRun,
    index: usize,
    nodes: &[GraphNode],
    edges: &[GraphEdge],
) -> Result<Vec<Degree>, TxError> {
    if nodes.len() > MAX_PREVIEW_NODES || edges.len() > MAX_PREVIEW_EDGES {
        return Err(invalid_preview());
    }
    let job = rid("job", &analysis.job_id);
    let revision = &analysis.scope.revision;
    let projection = hash(&[owner, &analysis.job_id, revision, &index.to_string()]);
    let records: BTreeMap<_, _> = nodes
        .iter()
        .map(|node| {
            (
                node.id.as_str(),
                rid("analysis_graph_node", &hash(&[&projection, &node.id])),
            )
        })
        .collect();
    if records.len() != nodes.len() {
        return Err(invalid_preview());
    }

    let mut sql = String::new();
    for index in 0..nodes.len() {
        sql.push_str(&format!(
            "CREATE $n{index} SET job=$job, owner=$owner, revision=$revision, label=$label{index}
             RETURN NONE;"
        ));
    }
    for index in 0..edges.len() {
        sql.push_str(&format!(
            "RELATE $from{index}->$edge{index}->$to{index}
             SET job=$job, owner=$owner, revision=$revision, kind=$kind{index} RETURN NONE;"
        ));
    }
    sql.push_str(
        "SELECT label, count(<-analysis_graph_edge) AS incoming,
         count(->analysis_graph_edge) AS outgoing FROM $nodes
         WHERE job=$job AND owner=$owner AND revision=$revision
         ORDER BY outgoing DESC, incoming DESC, label ASC;",
    );
    let record_ids: Vec<RecordId> = records.values().cloned().collect();
    let mut statement = tx
        .query(sql)
        .bind(("nodes", record_ids))
        .bind(("job", job))
        .bind(("owner", owner.to_owned()))
        .bind(("revision", revision.clone()));
    for (index, node) in nodes.iter().enumerate() {
        statement = statement
            .bind((format!("n{index}"), records[node.id.as_str()].clone()))
            .bind((format!("label{index}"), node.label.clone()));
    }
    for (index, edge) in edges.iter().enumerate() {
        let from = records
            .get(edge.from.as_str())
            .ok_or_else(invalid_preview)?;
        let to = records.get(edge.to.as_str()).ok_or_else(invalid_preview)?;
        let key = hash(&[&projection, &index.to_string()]);
        statement = statement
            .bind((format!("from{index}"), from.clone()))
            .bind((format!("to{index}"), to.clone()))
            .bind((format!("edge{index}"), rid("analysis_graph_edge", &key)))
            .bind((format!("kind{index}"), edge_kind(edge.kind)?));
    }
    let mut response = run(tx, statement).await?;
    let degrees: Vec<Degree> = take(&mut response, nodes.len() + edges.len())?;
    let incoming: i64 = degrees.iter().map(|degree| degree.incoming).sum();
    let outgoing: i64 = degrees.iter().map(|degree| degree.outgoing).sum();
    if degrees.len() != nodes.len() || incoming != edges.len() as i64 || outgoing != incoming {
        return Err(invalid_preview());
    }
    Ok(degrees)
}

#[cfg(all(test, feature = "embedded"))]
mod tests {
    use fleetworks_contracts::analysis::AnalysisCoverage;
    use fleetworks_contracts::analysis::AnalysisScope;
    use fleetworks_contracts::analysis::CoverageMethod;
    use fleetworks_contracts::analysis::DatasetKey;
    use fleetworks_contracts::analysis::FindingRole;
    use fleetworks_contracts::analysis::RunMode;
    use fleetworks_contracts::analysis::StageReceipt;
    use fleetworks_contracts::analysis::StageStatus;

    use super::*;
    use crate::storage::analysis::POOL;
    use crate::storage::jobs::{create_job, NewJob};
    use crate::storage::open::Target;
    use crate::storage::repo::Repository;
    use crate::storage::tx::{run_tx, RetryPolicy};

    #[tokio::test]
    async fn nexus_publication_projects_degrees_and_retires_with_its_job() {
        let directory = tempfile::tempdir().unwrap();
        let repo = Repository::connect(
            &Target::Embedded {
                path: directory.path().join("db"),
            },
            "fixture",
            "analysis_graph",
        )
        .await
        .unwrap();
        let job_id = "nexus-fixture";
        let owner = "owner-a";
        create_job(
            repo.db(),
            &NewJob {
                id: job_id,
                kind: "analysis",
                operation: POOL,
                parent: None,
                created_at: chrono::Utc::now(),
            },
            &[],
        )
        .await
        .unwrap();
        let mut analysis = AnalysisRun::new(
            job_id.to_owned(),
            AnalysisScope::new(DatasetKey::Actors, "fixture-revision".to_owned()),
            Lens::Nexus,
            RunMode::Continue,
        );
        let mut graph = Finding::new(
            "Shared-attribute graph".to_owned(),
            String::new(),
            "Synthetic fixture".to_owned(),
            Verification::Observed,
        )
        .with_stage(Stage::Organize);
        graph.lens = Some(Lens::Nexus);
        graph.evidence = vec!["1".to_owned(), "2".to_owned()];
        graph.coverage = Some(AnalysisCoverage::new(CoverageMethod::Window, 2, Some(20)));
        let roles = vec![FindingRole::new("attribute".to_owned(), "site".to_owned())];
        graph.provenance = Some(FindingProvenance::new(
            owner.to_owned(),
            analysis.scope.revision.clone(),
            graph.method.clone(),
            roles.clone(),
            graph.coverage,
            graph.collected_evidence_ids(),
            FindingProducer::DeterministicAnalysis,
        ));
        let mut publish = StageReceipt::new(Stage::Publish, StageStatus::Complete);
        publish.coverage = Some(AnalysisCoverage::new(CoverageMethod::Mixed, 20, Some(20)));
        analysis.receipts.push(publish);
        graph.data = Some(FindingData::Graph {
            nodes: vec![
                GraphNode::new("row/1".to_owned(), "1".to_owned()),
                GraphNode::new("row/2".to_owned(), "2".to_owned()),
                GraphNode::new("warehouse".to_owned(), "Warehouse".to_owned()),
            ],
            edges: vec![
                GraphEdge::new(
                    "row/1".to_owned(),
                    "warehouse".to_owned(),
                    GraphEdgeKind::SharedAttribute,
                ),
                GraphEdge::new(
                    "row/2".to_owned(),
                    "warehouse".to_owned(),
                    GraphEdgeKind::SharedAttribute,
                ),
            ],
        });
        analysis.findings.push(graph);

        for _ in 0..2 {
            let published = run_tx(repo.db(), RetryPolicy::default(), |tx| {
                let analysis = &analysis;
                async move { publish_in(&tx, owner, analysis).await }
            })
            .await
            .unwrap()
            .value;
            assert_eq!(published.len(), 1);
            let finding = &published[0];
            assert_eq!(finding.denominator, Some(3));
            assert_eq!(finding.evidence, ["1", "2"]);
            let provenance = finding.resolved_provenance();
            assert_eq!(provenance.owner, owner);
            assert_eq!(provenance.revision, analysis.scope.revision);
            assert_eq!(provenance.method, finding.method);
            assert_eq!(provenance.producer, FindingProducer::SurrealDbGraph);
            assert_eq!(provenance.roles, roles);
            assert_eq!(provenance.evidence_ids, ["1", "2"]);
            assert_eq!(finding.coverage, analysis.findings[0].coverage);
            assert_eq!(provenance.coverage, finding.coverage);
            let Some(FindingData::Table { rows, .. }) = &finding.data else {
                panic!("expected a native graph degree table");
            };
            assert_eq!(
                rows,
                &[
                    vec!["1", "0", "1"],
                    vec!["2", "0", "1"],
                    vec!["Warehouse", "2", "0"],
                ]
            );
        }

        let mut result = repo
            .db()
            .query(
                "SELECT VALUE kind FROM analysis_graph_edge
                 WHERE job=$job AND owner=$owner AND revision='fixture-revision';",
            )
            .bind(("job", rid("job", job_id)))
            .bind(("owner", owner))
            .await
            .unwrap()
            .check()
            .unwrap();
        assert_eq!(
            result.take::<Vec<String>>(0).unwrap(),
            ["shared_attribute", "shared_attribute"]
        );

        let mut result = repo
            .db()
            .query(
                "DELETE $job RETURN NONE;
                 RETURN count(SELECT id FROM analysis_graph_node WHERE job=$job);
                 RETURN count(SELECT id FROM analysis_graph_edge WHERE job=$job);",
            )
            .bind(("job", rid("job", job_id)))
            .await
            .unwrap()
            .check()
            .unwrap();
        assert_eq!(result.take::<Option<i64>>(1).unwrap(), Some(0));
        assert_eq!(result.take::<Option<i64>>(2).unwrap(), Some(0));
    }
}
