//! Local, review-only discovery on selected numeric fields of a complete CSV.
//! Only the fixed, bundled program is evaluated. No row IDs or field names
//! cross the JavaScript boundary. Returned indices address the same sorted rows.

use std::time::Duration;
use std::time::Instant;

use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingProducer;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::Verification;
use rquickjs::Context;
use rquickjs::Function;
use rquickjs::Runtime;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;

use super::cell;
use super::learned_sentinel;
use super::numeric;
use super::preview;
use super::profile;
use super::record_computation;
use super::scope_roles;
use super::Source;
use super::EVIDENCE_LIMIT;
use super::MAX_ANALYSIS_ROWS;

const PROGRAM: &str = concat!(
    include_str!("data_vision/core.js"),
    "\n",
    include_str!("data_vision/spatial.js"),
    "\n",
    include_str!("data_vision/other.js"),
    "\n",
    include_str!("data_vision/layout.js"),
    "\n",
    include_str!("data_vision/scan.js"),
);

#[derive(Serialize)]
struct Input {
    columns: Vec<Vec<f64>>,
    groups: Option<Vec<String>>,
    times: Option<Vec<f64>>,
    graph: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lead {
    method: String,
    detail: String,
    rows: Vec<usize>,
}

fn scan(input: &Input) -> Option<Vec<Lead>> {
    let payload = serde_json::to_string(input).ok()?;
    let runtime = Runtime::new().ok()?;
    runtime.set_memory_limit(64 * 1024 * 1024);
    runtime.set_max_stack_size(1024 * 1024);
    let deadline = Instant::now() + Duration::from_secs(10);
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let context = Context::full(&runtime).ok()?;
    let output: String = context.with(|ctx| {
        ctx.eval::<(), _>(PROGRAM).ok()?;
        let function: Function = ctx.globals().get("dataVision").ok()?;
        function.call((payload,)).ok()
    })?;
    if output.len() > 128 * 1024 {
        return None;
    }
    let leads: Vec<Lead> = serde_json::from_str(&output).ok()?;
    (leads.len() <= 4).then_some(leads)
}

fn endpoint_pair(left: &str, right: &str) -> bool {
    matches!(
        left.trim().to_ascii_lowercase().as_str(),
        "src" | "source" | "from" | "source_node" | "from_node"
    ) && matches!(
        right.trim().to_ascii_lowercase().as_str(),
        "dst" | "destination" | "target" | "to" | "destination_node" | "target_node" | "to_node"
    )
}

fn values(rows: &[&AnalysisRow], index: usize) -> Option<Vec<f64>> {
    let column: Vec<_> = rows
        .iter()
        .map(|row| cell(row, index).and_then(numeric))
        .collect::<Option<_>>()?;
    let first = column.first()?;
    column.iter().any(|v| v != first).then_some(column)
}

fn input(source: &Source<'_>, rows: &[&AnalysisRow]) -> Option<(Input, String)> {
    let group = source.field(source.scope.group_field.as_deref());
    let order = source.field(source.scope.order_field.as_deref());
    let target = source.field(source.scope.target_field.as_deref());
    let permitted = |field: usize| {
        !profile::identifier(&source.dataset.fields[field])
            && !target.is_some_and(|i| i == field || profile::target_copy(source, field, i))
    };
    let mut names = Vec::new();
    let mut columns = Vec::new();
    for &field in &source.fields {
        if Some(field) == order || Some(field) == group || !permitted(field) {
            continue;
        }
        if let Some(column) = values(rows, field) {
            if columns.len() == 6 {
                return None;
            }
            columns.push(column);
            names.push(source.dataset.fields[field].as_str());
        }
    }
    if columns.len() < 2 {
        return None;
    }
    let groups = group.filter(|&i| permitted(i)).and_then(|index| {
        rows.iter()
            .map(|row| {
                let label = cell(row, index)?;
                let valid = label.len() <= 128 && !label.contains(char::is_control);
                valid.then(|| label.to_owned())
            })
            .collect::<Option<Vec<_>>>()
    });
    let times = order
        .filter(|&i| permitted(i))
        .and_then(|index| values(rows, index));
    let input = Input {
        columns,
        groups,
        times,
        graph: endpoint_pair(names[0], names[1]),
    };
    let mapping = names
        .iter()
        .enumerate()
        .map(|(i, name)| format!("{} = {}", i + 1, preview(name)))
        .collect::<Vec<_>>()
        .join(", ");
    Some((input, mapping))
}

fn valid_text(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.len() <= limit && !text.contains(char::is_control)
}

fn materialize(
    source: &Source<'_>,
    ordered: &[&AnalysisRow],
    lead: Lead,
    mapping: &str,
    digest: &str,
) -> Option<Finding> {
    if !valid_text(&lead.method, 96)
        || !valid_text(&lead.detail, 2048)
        || lead.rows.is_empty()
        || lead.rows.len() > ordered.len()
    {
        return None;
    }
    let mut finding = source.finding(
        &format!("Fleetworks Data Vision · {}", lead.method),
        lead.detail,
        "Data Vision v1",
        Verification::Inferred,
    );
    for index in lead.rows {
        let row = ordered.get(index)?;
        if finding.evidence.len() < EVIDENCE_LIMIT && !finding.evidence.contains(&row.id) {
            finding.evidence.push(row.id.clone());
        }
    }
    finding
        .limitations
        .push(format!("The field numbers correspond to {mapping}."));
    finding.limitations.push(
        "Exploratory lead only. Replay checks reproducibility. Inspect the cited examples."
            .to_owned(),
    );
    finding
        .limitations
        .push(format!("Detector bundle SHA-256 {digest}."));
    finding.stage = Stage::Analyze;
    record_computation(
        &mut finding,
        source.scope,
        scope_roles(source.scope),
        FindingProducer::DeterministicAnalysis,
    );
    Some(finding)
}

pub(super) fn analyze(source: &Source<'_>) -> Vec<Finding> {
    let count = source.rows.len();
    if !matches!(source.dataset.key, DatasetKey::Csv { .. })
        || source.scope.fields.len() < 2
        || !(160..=MAX_ANALYSIS_ROWS).contains(&count)
        || source.total_rows != Some(count as u64)
        || source.dataset.row_count.is_some_and(|n| n != count as u64)
        || source.rows.iter().any(|row| row.id.is_empty())
    {
        return Vec::new();
    }
    let ordered = learned_sentinel::partition_order(source.rows);
    if ordered.windows(2).any(|pair| pair[0].id == pair[1].id) {
        return Vec::new();
    }
    let Some((input, mapping)) = input(source, &ordered) else {
        return Vec::new();
    };
    let Some(leads) = scan(&input) else {
        return Vec::new();
    };
    let digest = format!("{:x}", Sha256::digest(PROGRAM.as_bytes()));
    leads
        .into_iter()
        .filter_map(|lead| materialize(source, &ordered, lead, &mapping, &digest))
        .collect()
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::AnalysisScope;
    use fleetworks_contracts::analysis::DatasetRef;
    use fleetworks_contracts::analysis::Lens;
    use fleetworks_contracts::analysis::Stage;
    use fleetworks_contracts::analysis::StageStatus;

    use super::super::run_stage;
    use super::super::FullSource;
    use super::analyze;
    use super::AnalysisRow;
    use super::DatasetKey;
    use super::Finding;
    use super::FindingProducer;
    use super::Source;
    use super::Verification;

    fn fixture() -> (AnalysisScope, DatasetRef, Vec<AnalysisRow>) {
        let key = DatasetKey::Csv {
            id: "separated-populations".into(),
        };
        let mut scope = AnalysisScope::new(key.clone(), "rev1".into());
        scope.fields = vec!["width".into(), "height".into()];
        let mut dataset = DatasetRef::new(
            key,
            "Mixture".into(),
            scope.revision.clone(),
            scope.fields.clone(),
        );
        let rows: Vec<_> = (0..384)
            .map(|i| {
                let sign = if i % 2 == 0 { 1.0 } else { -1.0 };
                let x = 8.0 * sign + (i % 23) as f64 / 20.0;
                let y = 4.0 * sign + (i % 31) as f64 / 25.0;
                AnalysisRow::new(
                    format!("record-{i}"),
                    vec![Some(x.to_string()), Some(y.to_string())],
                )
            })
            .collect();
        dataset.row_count = Some(rows.len() as u64);
        (scope, dataset, rows)
    }

    #[test]
    fn selected_pair_retains_baseline_and_replays_real_evidence() {
        let (scope, dataset, rows) = fixture();
        let lens = Lens::Sentinel;
        let result = run_stage(
            Stage::Analyze,
            lens,
            &scope,
            &dataset,
            &rows,
            dataset.row_count,
            &[],
        );
        let vision = |f: &Finding| f.method == "Data Vision v1";
        let index = result.findings.iter().position(vision).unwrap();
        let lead = &result.findings[index];
        assert_eq!(lead.verification, Verification::Inferred);
        assert!(!lead.is_learned_analysis());
        assert_eq!(
            lead.resolved_provenance().producer,
            FindingProducer::DeterministicAnalysis
        );
        assert!(!lead.evidence.is_empty());
        for id in &lead.evidence {
            assert!(rows.iter().any(|row| &row.id == id));
        }
        assert!(result
            .findings
            .iter()
            .any(|finding| finding.title == "Numeric outlier review"));
        let scan = |page_size| {
            let mut full = FullSource::new_for_lens(&scope, dataset.clone(), lens).unwrap();
            for page in rows.chunks(page_size) {
                full.observe_page(page).unwrap();
            }
            full
        };
        let mut findings = scan(64).run_stage(Stage::Analyze, lens, &[]).findings;
        let i = findings.iter().position(vision).unwrap();
        let streamed = &findings[i];
        assert_eq!(streamed.detail, lead.detail);
        assert_eq!(streamed.evidence, lead.evidence);
        let check = scan(71);
        let status = |all: &[Finding]| check.run_stage(Stage::Verify, lens, all).receipt.status;
        assert_eq!(status(&findings), StageStatus::Complete);
        findings[i].evidence[0] = "foreign".to_owned();
        assert_eq!(status(&findings), StageStatus::Failed);
    }

    #[test]
    fn requires_explicit_complete_selected_rows() {
        let (mut scope, dataset, mut rows) = fixture();
        let discover = |scope: &AnalysisScope, rows: &[AnalysisRow]| {
            analyze(&Source {
                scope,
                dataset: &dataset,
                rows,
                total_rows: dataset.row_count,
                fields: vec![0, 1],
            })
        };
        assert!(discover(&scope, &rows[1..]).is_empty());
        scope.target_field = Some("height".into());
        assert!(discover(&scope, &rows).is_empty());
        scope.target_field = None;
        rows[0].values[1] = None;
        assert!(discover(&scope, &rows).is_empty());
        rows[0].values[1] = Some("4".to_owned());
        scope.fields.clear();
        assert!(discover(&scope, &rows).is_empty());
    }

    // Exercise the actual Rust controls rather than trusting a transcription.
    // The fixture generator makes rows in partition order. Fill values *after*
    // sorting the synthetic IDs to give Sentinel the very same partitions.
    #[test]
    fn numeric_reference_matches_native_findings() {
        let runtime = super::Runtime::new().unwrap();
        let context = super::Context::full(&runtime).unwrap();
        let (mut scope, mut dataset, rows) = fixture();
        let mut rows: Vec<_> = super::learned_sentinel::partition_order(&rows)
            .into_iter()
            .cloned()
            .collect();
        context.with(|ctx| {
            let fixtures = include_str!("../../../../tools/workstation-data-vision/fixtures.js");
            ctx.eval::<(), _>(fixtures).unwrap();
            for (track, stress, seed, index, expected) in [
                ("spatial", false, 11, 1, &[1_usize][..]),
                ("spatial", false, 11, 3, &[]),
                ("spatial", true, 37, 5, &[]),
                ("layout", false, 11, 0, &[]),
                ("layout", false, 11, 8, &[383]),
                ("layout", false, 11, 9, &[310]),
                ("layout", false, 37, 14, &[323, 370]),
                ("layout", true, 11, 11, &[370, 347, 349]),
                ("layout", true, 89, 5, &[307, 338, 330, 316]),
            ] {
                let make = if stress { "challenge" } else { "makeCase" };
                let expr = format!("JSON.stringify({make}('{track}', {index}, {seed}).columns)");
                let json: String = ctx.eval(expr).unwrap();
                let columns: Vec<Vec<f64>> = serde_json::from_str(&json).unwrap();
                scope.fields = (0..columns.len()).map(|i| format!("measure{i}")).collect();
                dataset.fields.clone_from(&scope.fields);
                for (i, row) in rows.iter_mut().enumerate() {
                    row.values = columns.iter().map(|c| Some(c[i].to_string())).collect();
                }
                if track == "spatial" {
                    let mut pca = super::super::pca::Projection::new(&scope, &dataset, 0..2);
                    for row in &rows {
                        pca.observe(row);
                    }
                    let hit = pca.finding(&dataset, 384, Some(384)).is_some();
                    assert_eq!(hit, !expected.is_empty());
                } else {
                    let finding = super::learned_sentinel::analyze(&Source {
                        scope: &scope,
                        dataset: &dataset,
                        rows: &rows,
                        total_rows: Some(384),
                        fields: (0..6).collect(),
                    });
                    let actual = finding.map(|f| f.evidence).unwrap_or_default();
                    let ids: Vec<_> = expected.iter().map(|&i| rows[i].id.clone()).collect();
                    assert_eq!(actual, ids);
                }
            }
        });
    }
}
