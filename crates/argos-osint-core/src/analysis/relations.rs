use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::VecDeque;

use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::FindingProducer;
use fleetworks_contracts::analysis::FindingRole;
use fleetworks_contracts::analysis::GraphEdge;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::GraphNode;
use fleetworks_contracts::analysis::Verification;

use super::cell;
use super::number;
use super::preview;
use super::record_computation;
use super::table;
use super::Source;
use super::EVIDENCE_LIMIT;
use super::TABLE_LIMIT;

pub(super) const MAX_RELATION_FIELDS: usize = 8;
pub(super) const MAX_ATTRIBUTE_BYTES: usize = 256;
const MAX_BUCKET_MEMBERS: usize = 24;
const MAX_CANDIDATES: usize = 4_096;
const MAX_GRAPH_NODES: usize = 24;
const MAX_GRAPH_EDGES: usize = 24;
const MAX_PATH_DEPTH: usize = 4;

struct Index {
    fields: Vec<usize>,
    tokens: Vec<Vec<Option<String>>>,
    buckets: BTreeMap<(usize, String), Bucket>,
    omitted_values: usize,
}

#[derive(Default)]
struct Bucket {
    count: usize,
    members: Vec<usize>,
}

impl Index {
    fn new(source: &Source<'_>) -> Self {
        let fields: Vec<_> = source
            .fields
            .iter()
            .copied()
            .take(MAX_RELATION_FIELDS)
            .collect();
        let mut buckets = BTreeMap::<_, Bucket>::new();
        let mut omitted_values = 0;
        let tokens = source
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                fields
                    .iter()
                    .map(|&field| {
                        let value = cell(row, field)?;
                        if value.len() > MAX_ATTRIBUTE_BYTES {
                            omitted_values += 1;
                            return None;
                        }
                        let normalized = value.to_lowercase();
                        let bucket = buckets.entry((field, normalized.clone())).or_default();
                        bucket.count += 1;
                        if bucket.members.len() < MAX_BUCKET_MEMBERS {
                            bucket.members.push(index);
                        }
                        Some(normalized)
                    })
                    .collect()
            })
            .collect();
        Self {
            fields,
            tokens,
            buckets,
            omitted_values,
        }
    }

    fn limitations(&self, source: &Source<'_>, finding: &mut Finding) {
        if source.fields.len() > self.fields.len() {
            finding.limitations.push(format!(
                "Used the first {} selected fields in source column order.",
                self.fields.len()
            ));
        }
        if self.omitted_values > 0 {
            finding.limitations.push(format!("Excluded {} cells longer than {MAX_ATTRIBUTE_BYTES} bytes from attribute matching.", self.omitted_values));
        }
    }

    fn record_computation(&self, source: &Source<'_>, finding: &mut Finding) {
        let roles = self
            .fields
            .iter()
            .map(|&field| {
                FindingRole::new("attribute".to_owned(), source.dataset.fields[field].clone())
            })
            .collect();
        record_computation(
            finding,
            source.scope,
            roles,
            FindingProducer::DeterministicAnalysis,
        );
    }
}

pub(super) fn index_summary(source: &Source<'_>) -> Result<Vec<Finding>, &'static str> {
    let index = Index::new(source);
    let blocks: Vec<_> = index
        .buckets
        .iter()
        .filter(|(_, bucket)| (2..=MAX_BUCKET_MEMBERS).contains(&bucket.count))
        .collect();
    if blocks.is_empty() {
        return Err("Pair review needs a selected attribute shared by 2 to 24 rows. Choose a field with comparable labels.");
    }
    let mut finding = source.finding(
        "Comparable attribute blocks",
        format!(
            "{} shared values can seed bounded pair review over {} fields.",
            blocks.len(),
            index.fields.len()
        ),
        "Lowercased attribute index v1",
        Verification::Observed,
    );
    finding.data = table(
        &["Field", "Shared value", "Rows"],
        blocks
            .iter()
            .take(TABLE_LIMIT)
            .map(|((field, value), bucket)| {
                vec![
                    preview(&source.dataset.fields[*field]),
                    preview(value),
                    bucket.count.to_string(),
                ]
            })
            .collect(),
    );
    finding.evidence = blocks
        .iter()
        .flat_map(|(_, bucket)| bucket.members.iter())
        .take(EVIDENCE_LIMIT)
        .map(|&row| source.rows[row].id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    index.limitations(source, &mut finding);
    finding.limitations.push(format!(
        "Pair review skips blocks larger than {MAX_BUCKET_MEMBERS} rows."
    ));
    Ok(vec![finding])
}

struct Pair {
    left: usize,
    right: usize,
    similarity: f64,
    shared: Vec<usize>,
}

pub(super) fn resolve(source: &Source<'_>) -> Result<Vec<Finding>, &'static str> {
    let index = Index::new(source);
    let mut candidates = BTreeSet::new();
    let mut budget_hit = false;
    'blocks: for bucket in index
        .buckets
        .values()
        .filter(|bucket| (2..=MAX_BUCKET_MEMBERS).contains(&bucket.count))
    {
        for (offset, &left) in bucket.members.iter().enumerate() {
            for &right in &bucket.members[offset + 1..] {
                let pair = (left, right);
                if candidates.len() == MAX_CANDIDATES && !candidates.contains(&pair) {
                    budget_hit = true;
                    break 'blocks;
                }
                candidates.insert(pair);
            }
        }
    }
    if candidates.is_empty() {
        return Err("There are no comparable pairs in eligible shared-attribute blocks.");
    }
    let mut ranked = Vec::new();
    for (left, right) in candidates {
        let mut shared = Vec::new();
        let mut union = 0;
        for (position, (a, b)) in index.tokens[left]
            .iter()
            .zip(&index.tokens[right])
            .enumerate()
        {
            if a.is_some() && a == b {
                shared.push(index.fields[position]);
                union += 1;
            } else {
                union += usize::from(a.is_some()) + usize::from(b.is_some());
            }
        }
        ranked.push(Pair {
            left,
            right,
            similarity: shared.len() as f64 / union as f64,
            shared,
        });
    }
    ranked.sort_by(|a, b| {
        b.similarity
            .total_cmp(&a.similarity)
            .then_with(|| (a.left, a.right).cmp(&(b.left, b.right)))
    });
    let pair_count = ranked.len();
    let mut evidence = BTreeSet::new();
    let mut marks = Vec::new();
    let data = ranked
        .iter()
        .take(EVIDENCE_LIMIT / 2)
        .enumerate()
        .map(|(index, pair)| {
            let left = &source.rows[pair.left].id;
            let right = &source.rows[pair.right].id;
            evidence.insert(left.clone());
            evidence.insert(right.clone());
            if let Some(mut mark) =
                ChartMark::numeric(format!("Pair {}", index + 1), pair.similarity)
            {
                mark.table_row = Some(index);
                mark.evidence = vec![left.clone(), right.clone()];
                marks.push(mark);
            }
            let shared: Vec<_> = pair
                .shared
                .iter()
                .map(|&field| preview(&source.dataset.fields[field]))
                .collect();
            vec![
                preview(left),
                preview(right),
                number(pair.similarity),
                preview(&shared.join(", ")),
            ]
        })
        .collect();
    let mut finding = source.finding("Ranked record pairs", format!("Compared {pair_count} pairs seeded by shared attributes. Review the highest Jaccard similarities."), "Field-value Jaccard over blocked candidate pairs v1", Verification::Inferred);
    finding.denominator = Some(pair_count as u64);
    finding.data = table(
        &["First row", "Second row", "Similarity", "Shared fields"],
        data,
    );
    finding.evidence = evidence.into_iter().collect();
    if marks.len() > 1 {
        finding.chart = Some(ChartData::new(ChartKind::Dots, "Jaccard overlap", marks));
    }
    index.limitations(source, &mut finding);
    finding.limitations.push(format!("Similarity is an attribute overlap score. Pairs support manual review only. Blocks above {MAX_BUCKET_MEMBERS} rows are omitted."));
    if budget_hit {
        finding.limitations.push(format!(
            "Comparison stopped at {MAX_CANDIDATES} unique pairs in deterministic attribute order."
        ));
    }
    let mut graph = source.finding(
        "Candidate pair graph",
        "Top-scoring pairs for manual review.".to_owned(),
        "Ranked Jaccard candidates v1",
        Verification::Inferred,
    );
    graph.denominator = finding.denominator;
    graph.evidence.clone_from(&finding.evidence);
    graph.data = Some(FindingData::Graph {
        nodes: finding
            .evidence
            .iter()
            .map(|id| GraphNode::new(id.clone(), preview(id)))
            .collect(),
        edges: ranked
            .iter()
            .take(EVIDENCE_LIMIT / 2)
            .map(|pair| {
                GraphEdge::new(
                    source.rows[pair.left].id.clone(),
                    source.rows[pair.right].id.clone(),
                    GraphEdgeKind::Candidate,
                )
            })
            .collect(),
    });
    graph
        .limitations
        .push("Edges represent candidate matches from shared attributes.".to_owned());
    index.record_computation(source, &mut finding);
    index.record_computation(source, &mut graph);
    Ok(vec![finding, graph])
}

struct PreviewGraph {
    nodes: Vec<GraphNode>,
    edges: Vec<GraphEdge>,
    row_ids: Vec<String>,
    hubs: usize,
    membership_count: usize,
}

impl PreviewGraph {
    fn new(source: &Source<'_>, index: &Index) -> Self {
        let mut shared: Vec<_> = index
            .buckets
            .iter()
            .filter(|(_, bucket)| bucket.count > 1)
            .collect();
        shared.sort_by(|(left_key, left), (right_key, right)| {
            right
                .count
                .cmp(&left.count)
                .then_with(|| left_key.cmp(right_key))
        });
        let hubs = shared.len();
        let membership_count = shared.iter().map(|(_, bucket)| bucket.count).sum();
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        let mut row_ids = Vec::new();
        for (hub, ((field, value), bucket)) in shared.into_iter().take(6).enumerate() {
            if nodes.len() + 1 >= MAX_GRAPH_NODES || edges.len() == MAX_GRAPH_EDGES {
                break;
            }
            let hub_id = format!("attribute/{hub}");
            let label = format!(
                "{} = {}",
                preview(&source.dataset.fields[*field]),
                preview(value)
            );
            nodes.push(GraphNode::new(hub_id.clone(), label));
            for &row in bucket.members.iter().take(6) {
                let row_id = &source.rows[row].id;
                let graph_id = format!("row/{row_id}");
                if !nodes.iter().any(|node| node.id == graph_id) {
                    if nodes.len() == MAX_GRAPH_NODES {
                        continue;
                    }
                    nodes.push(GraphNode::new(graph_id.clone(), preview(row_id)));
                    row_ids.push(row_id.clone());
                }
                edges.push(GraphEdge::new(
                    graph_id,
                    hub_id.clone(),
                    GraphEdgeKind::SharedAttribute,
                ));
                if edges.len() == MAX_GRAPH_EDGES {
                    break;
                }
            }
        }
        Self {
            nodes,
            edges,
            row_ids,
            hubs,
            membership_count,
        }
    }
}

pub(super) fn graph(source: &Source<'_>) -> Result<Vec<Finding>, &'static str> {
    let mut findings = recorded_graph(source).into_iter().collect::<Vec<_>>();
    let index = Index::new(source);
    let preview = PreviewGraph::new(source, &index);
    if preview.hubs == 0 {
        return if findings.is_empty() {
            Err("A shared-attribute graph needs at least one repeated value in the selected fields.")
        } else {
            Ok(findings)
        };
    }
    let mut finding = source.finding("Shared-attribute graph", format!("{} rows and attribute nodes illustrate {} memberships. The full window has {} shared hubs and {} memberships.", preview.nodes.len(), preview.edges.len(), preview.hubs, preview.membership_count), "Bipartite attribute membership v1", Verification::Observed);
    finding.data = Some(FindingData::Graph {
        nodes: preview.nodes,
        edges: preview.edges,
    });
    finding.evidence = preview.row_ids.into_iter().take(EVIDENCE_LIMIT).collect();
    index.limitations(source, &mut finding);
    finding.limitations.push(format!("The preview allows {MAX_GRAPH_NODES} nodes and {MAX_GRAPH_EDGES} edges. Edges show shared field values."));
    index.record_computation(source, &mut finding);
    findings.push(finding);
    Ok(findings)
}

fn recorded_graph(source: &Source<'_>) -> Option<Finding> {
    let DatasetKey::Bbk {
        session_id: Some(_),
    } = &source.dataset.key
    else {
        return None;
    };
    let unit = source.field(Some("unit"))?;
    let turn = source.field(Some("turn"))?;
    if !source.fields.contains(&unit) || !source.fields.contains(&turn) {
        return None;
    }
    let mut known = BTreeSet::new();
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut evidence = Vec::new();
    for row in source.rows {
        let Some((unit, turn)) = cell(row, unit).zip(cell(row, turn)) else {
            continue;
        };
        if !known.insert((unit, turn)) || edges.len() == MAX_GRAPH_EDGES {
            continue;
        }
        let unit_id = format!("unit/{unit}");
        let turn_id = format!("turn/{turn}");
        let new_unit = !nodes.iter().any(|node: &GraphNode| node.id == unit_id);
        let new_turn = !nodes.iter().any(|node| node.id == turn_id);
        if nodes.len() + usize::from(new_unit) + usize::from(new_turn) > MAX_GRAPH_NODES {
            continue;
        }
        if new_unit {
            nodes.push(GraphNode::new(unit_id.clone(), preview(unit)));
        }
        if new_turn {
            nodes.push(GraphNode::new(
                turn_id.clone(),
                format!("Turn {}", preview(turn)),
            ));
        }
        edges.push(GraphEdge::new(unit_id, turn_id, GraphEdgeKind::Recorded));
        if evidence.len() < EVIDENCE_LIMIT {
            evidence.push(row.id.clone());
        }
    }
    if edges.is_empty() {
        return None;
    }
    let mut finding = source.finding(
        "Recorded BBK activity",
        format!(
            "{} of {} distinct unit–turn records appear in the bounded graph.",
            edges.len(),
            known.len()
        ),
        "Canonical BBK unit-turn projection v1",
        Verification::Observed,
    );
    finding.data = Some(FindingData::Graph { nodes, edges });
    finding.evidence = evidence;
    finding.limitations.push(
        "Each edge represents a source unit–turn activity row in the selected session.".to_owned(),
    );
    let roles = ["unit", "turn"]
        .map(|role| FindingRole::new(role.to_owned(), role.to_owned()))
        .into();
    record_computation(
        &mut finding,
        source.scope,
        roles,
        FindingProducer::DeterministicAnalysis,
    );
    Some(finding)
}

pub(super) fn graph_metrics(source: &Source<'_>) -> Result<Vec<Finding>, &'static str> {
    let index = Index::new(source);
    let graph = PreviewGraph::new(source, &index);
    let Some(first) = graph.row_ids.first() else {
        return Err("No shared-attribute neighborhood qualifies for traversal.");
    };
    let graph_id = format!("row/{first}");
    let mut adjacency = BTreeMap::<&str, Vec<&str>>::new();
    for edge in &graph.edges {
        adjacency
            .entry(edge.from.as_str())
            .or_default()
            .push(&edge.to);
        adjacency
            .entry(edge.to.as_str())
            .or_default()
            .push(&edge.from);
    }
    let mut paths = BTreeMap::new();
    paths.insert(graph_id.as_str(), vec![graph_id.as_str()]);
    let mut queue = VecDeque::from([graph_id.as_str()]);
    while let Some(node) = queue.pop_front() {
        let path = &paths[node];
        if path.len() > MAX_PATH_DEPTH {
            continue;
        }
        let path = path.clone();
        for &neighbor in adjacency.get(node).into_iter().flatten() {
            if let std::collections::btree_map::Entry::Vacant(entry) = paths.entry(neighbor) {
                let mut extended = path.clone();
                extended.push(neighbor);
                entry.insert(extended);
                queue.push_back(neighbor);
            }
        }
    }
    let path = paths
        .iter()
        .filter(|(node, _)| node.starts_with("row/"))
        .max_by_key(|(_, path)| path.len())
        .map(|(_, path)| path.as_slice())
        .unwrap_or_default();
    let display: Vec<_> = path
        .iter()
        .filter_map(|id| graph.nodes.iter().find(|node| node.id == *id))
        .map(|node| vec![node.label.clone()])
        .collect();
    let mut finding = source.finding("Bounded graph neighborhood", format!("Reached {} nodes within {MAX_PATH_DEPTH} hops of the first displayed row. The table shows a shortest path to a furthest reachable displayed row.", paths.len()), "Unweighted breadth-first traversal of preview graph v1", Verification::Observed);
    finding.data = table(&["Path"], display);
    finding.evidence = path
        .iter()
        .filter_map(|id| id.strip_prefix("row/"))
        .map(str::to_owned)
        .collect();
    index.limitations(source, &mut finding);
    finding.limitations.push("Path and neighborhood counts apply to the capped preview. Relationships express shared attributes.".to_owned());
    index.record_computation(source, &mut finding);
    Ok(vec![finding])
}
