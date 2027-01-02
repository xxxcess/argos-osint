//! Local multivariate reconstruction screening for a bounded numeric source window.

use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::Verification;
use sha2::Digest;
use sha2::Sha256;

use super::cell;
use super::number;
use super::numeric;
use super::preview;
use super::table;
use super::Finding;
use super::Source;
use super::EVIDENCE_LIMIT;
use super::MAX_ANALYSIS_ROWS;

const METHOD: &str = "sentinel-ae-v1";
const MAX_FIELDS: usize = 6;
const HIDDEN: usize = 2;
const MIN_SOURCE_ROWS: usize = 160;
const MIN_FIT_ROWS: usize = 64;
const MIN_REVIEW_ROWS: usize = 24;
const MIN_ERROR: f64 = 0.0025;
const MAX_NORMALIZED: f64 = 1e100;
const TRAIN_LIMIT: f64 = 8.0;
const BATCH_ROWS: usize = 32;
const UPDATES: usize = 384;
const LEARNING_RATE: f64 = 0.025;

type Values = [f64; MAX_FIELDS];

struct Feature {
    index: usize,
    center: f64,
    spread: f64,
}

struct Example<'a> {
    id: &'a str,
    values: Values,
}

#[derive(Default)]
struct Autoencoder {
    encoder: [[f64; MAX_FIELDS + 1]; HIDDEN],
    decoder: [[f64; HIDDEN + 1]; MAX_FIELDS],
}

impl Autoencoder {
    fn fit(rows: &[Example<'_>], width: usize) -> Self {
        let active_units = (width - 1).min(HIDDEN);
        let mut model = Self::default();
        let mut seed = 0x5345_4e54_494e_454c_u64;
        let mut initialize = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let fraction = (seed >> 32) as f64 / f64::from(u32::MAX);
            (fraction - 0.5) * 0.8
        };
        for weights in &mut model.encoder[..active_units] {
            for weight in &mut weights[..width] {
                *weight = initialize();
            }
        }
        for weights in &mut model.decoder[..width] {
            for weight in &mut weights[..active_units] {
                *weight = initialize();
            }
        }

        let batch = BATCH_ROWS.min(rows.len());
        for step in 0..UPDATES {
            let mut gradient = Self::default();
            let start = step * batch;
            for index in start..start + batch {
                let input = rows[index % rows.len()]
                    .values
                    .map(|value| value.clamp(-TRAIN_LIMIT, TRAIN_LIMIT));
                let (activation, hidden, output) = model.reconstruct(&input, width, active_units);
                let mut hidden_error = [0.0; HIDDEN];
                for field in 0..width {
                    let error = output[field] - input[field];
                    gradient.decoder[field][HIDDEN] += error;
                    for unit in 0..active_units {
                        gradient.decoder[field][unit] += error * hidden[unit];
                        hidden_error[unit] += error * model.decoder[field][unit];
                    }
                }
                for unit in 0..active_units {
                    let d = 1.0 + activation[unit].abs();
                    let delta = hidden_error[unit] / (d * d);
                    gradient.encoder[unit][MAX_FIELDS] += delta;
                    for (weight, value) in gradient.encoder[unit].iter_mut().zip(&input[..width]) {
                        *weight += delta * value;
                    }
                }
            }
            for (weight, delta) in model.parameters_mut().zip(gradient.parameters()) {
                *weight -= LEARNING_RATE * (delta / batch as f64).clamp(-4.0, 4.0);
            }
        }
        model
    }

    fn reconstruct(
        &self,
        input: &Values,
        width: usize,
        active_units: usize,
    ) -> ([f64; HIDDEN], [f64; HIDDEN], Values) {
        let mut activation = [0.0; HIDDEN];
        let mut hidden = [0.0; HIDDEN];
        for unit in 0..active_units {
            let weights = &self.encoder[unit];
            let value = weights[..width]
                .iter()
                .zip(&input[..width])
                .map(|(weight, input)| weight * input)
                .sum::<f64>()
                + weights[MAX_FIELDS];
            // Softsign is a differentiable saturating activation with an algebraic
            // derivative, so fit and replay need no platform libm routine.
            activation[unit] = value;
            hidden[unit] = value / (1.0 + value.abs());
        }
        let mut output = [0.0; MAX_FIELDS];
        for (value, weights) in output[..width].iter_mut().zip(&self.decoder) {
            *value = weights[..active_units]
                .iter()
                .zip(&hidden)
                .map(|(weight, hidden)| weight * hidden)
                .sum::<f64>()
                + weights[HIDDEN];
        }
        (activation, hidden, output)
    }

    fn score(&self, values: &Values, width: usize) -> Score {
        let input = values.map(|value| value.clamp(-TRAIN_LIMIT, TRAIN_LIMIT));
        let (_, _, output) = self.reconstruct(&input, width, (width - 1).min(HIDDEN));
        let mut largest_field = 0;
        let mut largest_squared_error = 0.0;
        let mut total = 0.0;
        for field in 0..width {
            let residual = values[field] - output[field];
            let squared_error = residual * residual;
            total += squared_error;
            if squared_error > largest_squared_error {
                largest_squared_error = squared_error;
                largest_field = field;
            }
        }
        Score {
            error: total / width as f64,
            largest_field,
        }
    }

    fn parameters(&self) -> impl Iterator<Item = f64> + '_ {
        self.encoder
            .iter()
            .flatten()
            .chain(self.decoder.iter().flatten())
            .copied()
    }

    fn parameters_mut(&mut self) -> impl Iterator<Item = &mut f64> + '_ {
        self.encoder
            .iter_mut()
            .flatten()
            .chain(self.decoder.iter_mut().flatten())
    }

    fn fingerprint(
        &self,
        source: &Source<'_>,
        features: &[Feature],
        fit: &[Example<'_>],
    ) -> String {
        let mut hash = Sha256::new();
        hash.update(METHOD);
        hash_text(&mut hash, &source.scope.revision);
        hash.update((features.len() as u64).to_le_bytes());
        for feature in features {
            hash_text(&mut hash, &source.dataset.fields[feature.index]);
            hash.update(feature.center.to_le_bytes());
            hash.update(feature.spread.to_le_bytes());
        }
        hash.update((fit.len() as u64).to_le_bytes());
        for row in fit {
            hash_text(&mut hash, row.id);
            for value in &row.values[..features.len()] {
                hash.update(value.to_le_bytes());
            }
        }
        for weight in self.parameters() {
            hash.update(weight.to_le_bytes());
        }
        format!("{:x}", hash.finalize())
    }
}

fn hash_text(hash: &mut Sha256, value: &str) {
    hash.update((value.len() as u64).to_le_bytes());
    hash.update(value.as_bytes());
}

struct Score {
    error: f64,
    largest_field: usize,
}

pub(super) fn partition_order(rows: &[AnalysisRow]) -> Vec<&AnalysisRow> {
    let mut ordered: Vec<_> = rows.iter().collect();
    ordered.sort_by_cached_key(|row| {
        let mut hash = Sha256::new();
        hash.update(b"sentinel-ae-split-v1");
        hash_text(&mut hash, &row.id);
        let digest: [u8; 32] = hash.finalize().into();
        digest
    });
    ordered
}

fn quantile(sorted: &[f64], numerator: usize, denominator: usize) -> f64 {
    sorted[(sorted.len() - 1) * numerator / denominator]
}

fn fit_feature(rows: &[&AnalysisRow], index: usize) -> Option<Feature> {
    let mut values = Vec::new();
    for row in rows {
        if let Some(value) = cell(row, index) {
            values.push(numeric(value)?);
        }
    }
    if values.len() * 4 < rows.len() * 3 {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let center = quantile(&values, 1, 2);
    let spread = quantile(&values, 3, 4) - quantile(&values, 1, 4);
    (spread > 8.0 * f64::EPSILON * center.abs()).then_some(Feature {
        index,
        center,
        spread,
    })
}

fn complete_rows<'a>(rows: &[&'a AnalysisRow], features: &[Feature]) -> Vec<Example<'a>> {
    rows.iter()
        .filter_map(|row| {
            let mut values = [0.0; MAX_FIELDS];
            for (value, feature) in values.iter_mut().zip(features) {
                let raw = numeric(cell(row, feature.index)?)?;
                *value = (raw - feature.center) / feature.spread;
                if value.abs() > MAX_NORMALIZED || !value.is_finite() {
                    return None;
                }
            }
            Some(Example {
                id: row.id.as_str(),
                values,
            })
        })
        .collect()
}

fn calibrated_cutoff(model: &Autoencoder, rows: &[Example<'_>], width: usize) -> Option<f64> {
    let mut errors = Vec::with_capacity(rows.len());
    let mut baseline = Vec::with_capacity(rows.len());
    for row in rows {
        errors.push(model.score(&row.values, width).error);
        baseline.push(
            row.values[..width]
                .iter()
                .map(|value| value * value)
                .sum::<f64>()
                / width as f64,
        );
    }
    errors.sort_by(f64::total_cmp);
    baseline.sort_by(f64::total_cmp);
    // Admit only a model that explains more of the calibration rows than the
    // training-median reconstruction, with a predeclared margin.
    if quantile(&errors, 1, 2) >= 0.8 * quantile(&baseline, 1, 2) {
        return None;
    }
    let upper = quantile(&errors, 3, 4);
    let spread = upper - quantile(&errors, 1, 4);
    Some(
        MIN_ERROR
            .max(1.25 * *errors.last()?)
            .max(upper + 3.0 * spread),
    )
}

/// Fit from one partition, calibrate from another, and report candidates from
/// the held-out review partition. Unsupported scopes and unqualified fits abstain.
pub(super) fn analyze(source: &Source<'_>) -> Option<Finding> {
    if !matches!(source.dataset.key, DatasetKey::Csv { .. })
        || !(MIN_SOURCE_ROWS..=MAX_ANALYSIS_ROWS).contains(&source.rows.len())
        || source.total_rows != Some(source.rows.len() as u64)
        || source
            .dataset
            .row_count
            .is_some_and(|total| total != source.rows.len() as u64)
    {
        return None;
    }
    let ordered = partition_order(source.rows);
    if ordered.windows(2).any(|rows| rows[0].id == rows[1].id) {
        return None;
    }
    let (fit, held_out) = ordered.split_at(ordered.len() * 3 / 5);
    let (calibration, review) = held_out.split_at(held_out.len() / 2);
    let reserved = [
        source.field(source.scope.order_field.as_deref()),
        source.field(source.scope.group_field.as_deref()),
        source.field(source.scope.target_field.as_deref()),
    ];
    let features: Vec<_> = source
        .fields
        .iter()
        .copied()
        .filter(|&index| !reserved.contains(&Some(index)))
        .filter_map(|index| fit_feature(fit, index))
        .take(MAX_FIELDS)
        .collect();
    let width = features.len();
    if width < 2 {
        return None;
    }
    let fit = complete_rows(fit, &features);
    let calibration = complete_rows(calibration, &features);
    let review = complete_rows(review, &features);
    if fit.len() < MIN_FIT_ROWS
        || calibration.len() < MIN_REVIEW_ROWS
        || review.len() < MIN_REVIEW_ROWS
    {
        return None;
    }
    let model = Autoencoder::fit(&fit, width);
    let cutoff = calibrated_cutoff(&model, &calibration, width)?;
    let mut flagged: Vec<_> = review
        .iter()
        .filter_map(|row| {
            let score = model.score(&row.values, width);
            (score.error > cutoff).then_some((row.id, score))
        })
        .collect();
    if flagged.is_empty() {
        return None;
    }
    flagged.sort_by(|(left_id, left), (right_id, right)| {
        right
            .error
            .total_cmp(&left.error)
            .then_with(|| left_id.cmp(right_id))
    });

    let method = format!("{METHOD}:{}", model.fingerprint(source, &features, &fit));
    let mut finding = source.finding(
        "Learned anomaly candidates",
        format!(
            "{} of {} held-out rows exceeded the reconstruction-error cutoff across {width} numeric fields.",
            flagged.len(),
            review.len()
        ),
        &method,
        Verification::Inferred,
    );
    finding.denominator = Some(review.len() as u64);
    let fields: Vec<_> = features
        .iter()
        .map(|feature| preview(&source.dataset.fields[feature.index]))
        .collect();
    finding.limitations.push(format!(
        "Used {} rows for fitting, {} for calibration, and {} for review out of {} examined. Only complete numeric rows in the review partition were screened.",
        fit.len(),
        calibration.len(),
        review.len(),
        source.rows.len(),
    ));
    finding
        .limitations
        .push(format!("Model fields in order: {}.", fields.join(", ")));
    finding.limitations.push(
        "High reconstruction error identifies a row to review. Dependent rows, changes in the data, and other kinds of anomalies can affect this screen.".to_owned(),
    );

    let mut marks = Vec::new();
    let mut evidence_table = Vec::new();
    for (index, (id, score)) in flagged.into_iter().take(EVIDENCE_LIMIT).enumerate() {
        let label = preview(id);
        let mut mark = super::model_mark(label.clone(), score.error)?;
        mark.table_row = Some(index);
        mark.evidence.push(id.to_owned());
        marks.push(mark);
        finding.evidence.push(id.to_owned());
        evidence_table.push(vec![
            label,
            number(score.error),
            number(cutoff),
            fields[score.largest_field].clone(),
        ]);
    }
    finding.data = table(
        &["Source row", "Error", "Cutoff", "Largest residual field"],
        evidence_table,
    );
    finding.chart = Some(ChartData::new(
        ChartKind::Bars,
        "mean squared reconstruction error",
        marks,
    ));
    Some(finding)
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::AnalysisScope;
    use fleetworks_contracts::analysis::DatasetRef;
    use fleetworks_contracts::analysis::FindingData;
    use fleetworks_contracts::analysis::FindingProducer;
    use fleetworks_contracts::analysis::Lens;
    use fleetworks_contracts::analysis::Stage;
    use fleetworks_contracts::analysis::StageStatus;

    use super::super::FullSource;
    use super::analyze;
    use super::partition_order;
    use super::AnalysisRow;
    use super::DatasetKey;
    use super::Source;
    use super::Verification;

    fn correlated_rows(count: usize) -> Vec<AnalysisRow> {
        (0..count)
            .map(|index| {
                let value = (index % 101) as f64 / 10.0 - 5.0;
                let paired = 3.0 * value + (index % 3) as f64 / 100.0;
                AnalysisRow::new(
                    format!("row-{index}"),
                    vec![Some(value.to_string()), Some(paired.to_string())],
                )
            })
            .collect()
    }

    fn fixture(rows: &[AnalysisRow]) -> (AnalysisScope, DatasetRef) {
        let key = DatasetKey::Csv {
            id: "paired".into(),
        };
        let scope = AnalysisScope::new(key.clone(), "rev1".to_owned());
        let dataset = DatasetRef::new(
            key,
            "Numeric values".to_owned(),
            scope.revision.clone(),
            vec!["input".into(), "output".into()],
        );
        assert_eq!(rows[0].values.len(), dataset.fields.len());
        (scope, dataset)
    }

    fn introduce_anomaly(rows: &mut [AnalysisRow]) -> (String, usize) {
        let anomaly_id = partition_order(rows)[320].id.clone();
        let index = rows.iter().position(|row| row.id == anomaly_id).unwrap();
        rows[index].values = vec![Some("4".into()), Some("-12".into())];
        (anomaly_id, index)
    }

    #[test]
    fn replays_a_held_out_relationship_anomaly_and_cites_the_row() {
        let mut rows = correlated_rows(400);
        let (scope, dataset) = fixture(&rows);
        let finding_for = |rows: &[AnalysisRow]| {
            analyze(&Source {
                scope: &scope,
                dataset: &dataset,
                rows,
                total_rows: Some(rows.len() as u64),
                fields: vec![0, 1],
            })
        };
        assert!(finding_for(&rows).is_none());
        let (anomaly_id, index) = introduce_anomaly(&mut rows);
        let finding = finding_for(&rows).expect("a held-out row breaks the learned relationship");
        assert_eq!(finding, finding_for(&rows).unwrap());
        assert_eq!(finding.verification, Verification::Inferred);
        assert_eq!(finding.denominator, Some(80));
        assert_eq!(finding.evidence.first(), Some(&anomaly_id));
        assert!(finding.method.starts_with("sentinel-ae-v1:"));
        assert_eq!(finding.method.len(), "sentinel-ae-v1:".len() + 64);
        assert!(matches!(finding.data, Some(FindingData::Table { .. })));
        assert_eq!(finding.chart.unwrap().marks[0].evidence, [anomaly_id]);

        rows[index].values = vec![Some("5".into()), Some("-13".into())];
        let recomputed = finding_for(&rows).unwrap();
        assert_eq!(
            recomputed.method, finding.method,
            "review rows do not fit the model"
        );
        assert_ne!(recomputed.data, finding.data);
    }

    #[test]
    fn full_source_replays_the_fit_and_rejects_a_changed_producer_or_truncated_input() {
        let mut rows = correlated_rows(400);
        let (scope, mut dataset) = fixture(&rows);
        let (anomaly_id, _) = introduce_anomaly(&mut rows);
        dataset.row_count = Some(rows.len() as u64);
        let scan = |dataset, page_size| {
            let mut source = FullSource::new_for_lens(&scope, dataset, Lens::Sentinel).unwrap();
            for page in rows.chunks(page_size) {
                source.observe_page(page).unwrap();
            }
            source
        };
        let analysis = scan(dataset.clone(), 64).run_stage(Stage::Analyze, Lens::Sentinel, &[]);
        assert_eq!(analysis.receipt.status, StageStatus::Complete);
        let mut findings = analysis.findings;
        let neural = findings
            .iter()
            .position(|item| item.title == "Learned anomaly candidates")
            .expect("Sentinel analyzes the complete revision with the fitted model");
        assert_eq!(findings[neural].evidence.first(), Some(&anomaly_id));
        let verifier = scan(dataset.clone(), 47);
        assert_eq!(
            verifier
                .run_stage(Stage::Verify, Lens::Sentinel, &findings)
                .receipt
                .status,
            StageStatus::Complete
        );
        let producer = &mut findings[neural].provenance.as_mut().unwrap().producer;
        let FindingProducer::NeuralAnalysis { model, sha256 } = producer else {
            panic!("expected a fitted-model producer");
        };
        assert_eq!(model, "sentinel-ae-v1");
        assert_eq!(sha256.len(), 64);
        *sha256 = "0".repeat(64);
        assert_eq!(
            verifier
                .run_stage(Stage::Verify, Lens::Sentinel, &findings)
                .receipt
                .status,
            StageStatus::Failed
        );

        dataset.row_count = Some(rows.len() as u64 + 1);
        let truncated = scan(dataset, 64).run_stage(Stage::Analyze, Lens::Sentinel, &[]);
        assert!(truncated.findings.iter().all(|item| {
            item.provenance.as_ref().is_none_or(|provenance| {
                !matches!(&provenance.producer, FindingProducer::NeuralAnalysis { .. })
            })
        }));
    }

    #[test]
    fn abstains_on_small_or_nonvarying_scopes() {
        for (rows, fields) in [
            (correlated_rows(100), vec![0, 1]),
            (correlated_rows(400), vec![0]),
            (
                correlated_rows(400)
                    .into_iter()
                    .map(|mut row| {
                        row.values[1] = Some("7".to_owned());
                        row
                    })
                    .collect(),
                vec![0, 1],
            ),
        ] {
            let (scope, dataset) = fixture(&rows);
            assert!(analyze(&Source {
                scope: &scope,
                dataset: &dataset,
                rows: &rows,
                total_rows: Some(rows.len() as u64),
                fields,
            })
            .is_none());
        }
    }
}
