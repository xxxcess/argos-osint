//! Bounded text review notes for a successfully published entity link analysis.

use std::collections::BTreeSet;

use fleetworks_contracts::analysis::AnalysisCoverage;
use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::CoverageMethod;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingProducer;
use fleetworks_contracts::analysis::FindingRole;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::Verification;

use super::cell;
use super::number;
use super::preview;
use super::record_computation;
use super::table;
use super::validate_scope;
use super::EVIDENCE_LIMIT;
use super::MAX_ANALYSIS_ROWS;

const MAX_SNIPPETS: usize = 12;
const MAX_SNIPPET_BYTES: usize = 384;
const MIN_WORDS: usize = 3;
const MIN_WORD_OVERLAP: f64 = 0.5;
const MIN_COSINE: f64 = 0.75;

struct Snippet<'a> {
    row_id: &'a str,
    text: &'a str,
    words: BTreeSet<String>,
}

/// Compare distinct snippets from one selected prose field in the authorized
/// window. The optional MiniLM embedder supplies normalized vectors in snippet order.
/// Call after Publish succeeds so the review has no role in source verification.
#[must_use]
pub fn suggest(
    scope: &AnalysisScope,
    dataset: &DatasetRef,
    rows: &[AnalysisRow],
    embed: impl FnOnce(&[&str]) -> Option<Vec<Vec<f32>>>,
) -> Option<Finding> {
    if !(2..=MAX_ANALYSIS_ROWS).contains(&rows.len()) || validate_scope(scope, dataset).is_err() {
        return None;
    }
    let (field, snippets) = dataset
        .fields
        .iter()
        .enumerate()
        .filter(|(_, name)| scope.fields.is_empty() || scope.fields.contains(name))
        .find_map(|(field, name)| {
            let snippets = sample(rows, field);
            (snippets.len() >= 2).then_some((name, snippets))
        })?;
    let texts: Vec<_> = snippets.iter().map(|snippet| snippet.text).collect();
    let vectors = embed(&texts).filter(|vectors| {
        vectors.len() == snippets.len()
            && vectors.first().is_some_and(|first| !first.is_empty())
            && vectors.iter().all(|vector| {
                vector.len() == vectors[0].len() && vector.iter().all(|value| value.is_finite())
            })
    });
    let (threshold, method, scale, producer) = if vectors.is_some() {
        (
            MIN_COSINE,
            "MiniLM cosine similarity v1",
            "Cosine similarity",
            FindingProducer::MiniLmTextEmbedding,
        )
    } else {
        (
            MIN_WORD_OVERLAP,
            "Text token Jaccard v1",
            "Word overlap",
            FindingProducer::DeterministicAnalysis,
        )
    };
    let mut pairs = Vec::new();
    for (first, snippet) in snippets.iter().enumerate() {
        for (second, other) in snippets.iter().enumerate().skip(first + 1) {
            let score = vectors.as_ref().map_or_else(
                || word_overlap(snippet, other),
                |vectors| cosine(&vectors[first], &vectors[second]),
            );
            if score >= threshold {
                pairs.push((first, second, score));
            }
        }
    }
    if pairs.is_empty() {
        return None;
    }
    pairs.sort_by(|a, b| {
        b.2.total_cmp(&a.2)
            .then_with(|| (a.0, a.1).cmp(&(b.0, b.1)))
    });

    let mut finding = Finding::new(
        "Similar text for review".to_owned(),
        format!(
            "Compared {} distinct snippets from {} across the {}-row analysis window.",
            snippets.len(),
            preview(field),
            rows.len(),
        ),
        method.to_owned(),
        Verification::Inferred,
    )
    .with_stage(Stage::Publish);
    finding.lens = Some(Lens::EntityLinkReview);
    finding.coverage = Some(AnalysisCoverage::new(
        CoverageMethod::Sample,
        rows.len().min(MAX_SNIPPETS) as u64,
        dataset.row_count,
    ));
    finding.limitations.push(format!(
        "Text review samples up to {MAX_SNIPPETS} rows and clips snippets at {MAX_SNIPPET_BYTES} bytes."
    ));
    finding.limitations.push(
        "Open both source rows to check IDs, amounts, dates and context. Similar wording can describe different entities or contradictory claims."
            .to_owned(),
    );
    let mut evidence = BTreeSet::new();
    let mut marks = Vec::new();
    let mut data = Vec::new();
    for (first, second, score) in pairs.into_iter().take(EVIDENCE_LIMIT / 2) {
        let left = snippets[first].row_id;
        let right = snippets[second].row_id;
        evidence.extend([left.to_owned(), right.to_owned()]);
        if let Some(mut mark) = ChartMark::numeric(format!("Pair {}", data.len() + 1), score) {
            mark.table_row = Some(data.len());
            mark.evidence = vec![left.to_owned(), right.to_owned()];
            marks.push(mark);
        }
        data.push(vec![preview(left), preview(right), number(score)]);
    }
    finding.evidence = evidence.into_iter().collect();
    finding.data = table(&["First row", "Second row", scale], data);
    finding.chart = Some(ChartData::new(ChartKind::Dots, scale, marks));
    record_computation(
        &mut finding,
        scope,
        vec![FindingRole::new("text".to_owned(), field.clone())],
        producer,
    );
    Some(finding)
}

fn sample(rows: &[AnalysisRow], field: usize) -> Vec<Snippet<'_>> {
    let count = rows.len().min(MAX_SNIPPETS);
    let mut distinct = BTreeSet::new();
    let mut snippets = Vec::new();
    for index in 0..count {
        let row = &rows[index * (rows.len() - 1) / (count - 1)];
        let Some(value) = cell(row, field) else {
            continue;
        };
        let text = &value[..value.floor_char_boundary(MAX_SNIPPET_BYTES)];
        let words: BTreeSet<String> = text
            .split(|character: char| !character.is_alphanumeric())
            .filter(|word| word.len() > 1 && word.chars().all(char::is_alphabetic))
            .map(str::to_lowercase)
            .collect();
        if words.len() >= MIN_WORDS && distinct.insert(text) {
            snippets.push(Snippet {
                row_id: &row.id,
                text,
                words,
            });
        }
    }
    snippets
}

fn word_overlap(first: &Snippet<'_>, second: &Snippet<'_>) -> f64 {
    first.words.intersection(&second.words).count() as f64
        / first.words.union(&second.words).count() as f64
}

fn cosine(first: &[f32], second: &[f32]) -> f64 {
    first
        .iter()
        .zip(second)
        .map(|(&a, &b)| f64::from(a) * f64::from(b))
        .sum::<f64>()
        .clamp(-1.0, 1.0)
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::DatasetKey;

    use super::*;

    fn fixture(texts: &[&str]) -> (DatasetRef, AnalysisScope, Vec<AnalysisRow>) {
        let dataset = DatasetRef::new(
            DatasetKey::Csv {
                id: "training-fixture".to_owned(),
            },
            "Notes".to_owned(),
            "revision-1".to_owned(),
            vec!["vendor_id".to_owned(), "description".to_owned()],
        );
        let scope = AnalysisScope::new(dataset.key.clone(), dataset.revision.clone());
        let rows = texts
            .iter()
            .enumerate()
            .map(|(index, text)| {
                AnalysisRow::new(
                    format!("csv/{index}"),
                    vec![Some(index.to_string()), Some((*text).to_owned())],
                )
            })
            .collect();
        (dataset, scope, rows)
    }

    #[test]
    fn lexical_review_keeps_negation_and_different_ids_subject_to_source_review() {
        let (dataset, mut scope, rows) = fixture(&[
            "The shipment arrived at the depot",
            "The shipment never arrived at the depot",
            "Quarterly equipment maintenance scheduled",
        ]);
        let finding = suggest(&scope, &dataset, &rows, |_| None).expect("lexical text review");
        assert_eq!(finding.verification, Verification::Inferred);
        assert_eq!(finding.stage, Stage::Publish);
        assert_eq!(finding.evidence, ["csv/0", "csv/1"]);
        assert_eq!(finding.method, "Text token Jaccard v1");
        let fallback = suggest(&scope, &dataset, &rows, |_| Some(vec![vec![1.0]]));
        assert_eq!(fallback.as_ref(), Some(&finding));
        let origin = finding.resolved_provenance();
        assert_eq!(origin.producer, FindingProducer::DeterministicAnalysis);
        assert_eq!(
            origin.roles,
            [FindingRole::new("text".into(), "description".into())]
        );
        assert_eq!(origin.revision, dataset.revision);
        assert_eq!(origin.method, finding.method);
        assert_eq!(origin.evidence_ids, finding.evidence);
        assert_eq!(
            origin.coverage,
            Some(AnalysisCoverage::new(CoverageMethod::Sample, 3, None))
        );
        assert!(!serde_json::to_string(&finding)
            .unwrap()
            .contains("shipment"));
        scope.fields = vec!["vendor_id".to_owned()];
        assert!(suggest(&scope, &dataset, &rows, |_| panic!("no selected prose")).is_none());
    }

    #[test]
    fn local_model_can_surface_a_paraphrase_with_no_word_overlap() {
        let mut texts = vec!["Quarterly equipment maintenance scheduled"; 121];
        texts[0] = "Package reached harbor warehouse";
        texts[120] = "Freight delivered dockside depot";
        let (mut dataset, scope, rows) = fixture(&texts);
        dataset.row_count = Some(300);
        assert!(suggest(&scope, &dataset, &rows, |_| None).is_none());
        let finding = suggest(&scope, &dataset, &rows, |texts| {
            assert_eq!(texts.len(), 3);
            Some(vec![vec![1.0, 0.0], vec![0.0, 1.0], vec![1.0, 0.0]])
        })
        .expect("bounded semantic text review");
        assert_eq!(finding.method, "MiniLM cosine similarity v1");
        assert_eq!(finding.verification, Verification::Inferred);
        assert_eq!(finding.evidence, ["csv/0", "csv/120"]);
        let provenance = finding.resolved_provenance();
        assert_eq!(provenance.producer, FindingProducer::MiniLmTextEmbedding);
        assert_eq!(provenance.evidence_ids, finding.evidence);
        assert_eq!(
            provenance.coverage,
            Some(AnalysisCoverage::new(CoverageMethod::Sample, 12, Some(300)))
        );
        assert_eq!(provenance.coverage, finding.coverage);
    }

    #[test]
    fn selected_text_is_deduplicated_and_clipped_before_embedding() {
        let common = format!("Shipment handling complete {}", "€".repeat(400));
        let mut texts = vec![common.as_str(); 121];
        texts[120] = "Shipment handling completed today";
        let (dataset, scope, rows) = fixture(&texts);
        let result = suggest(&scope, &dataset, &rows, |snippets| {
            assert_eq!(
                snippets.len(),
                2,
                "duplicate excerpts share the model budget"
            );
            assert!(snippets[0].len() <= MAX_SNIPPET_BYTES);
            Some(vec![vec![1.0], vec![f32::NAN]])
        });
        assert!(
            result.is_none(),
            "invalid vectors fall back to actual lexical overlap"
        );
    }
}
