//! Small deterministic regression experiment for explicitly selected CSV fields.

use std::collections::BTreeSet;

use fleetworks_contracts::analysis::DatasetKey;
use sha2::Digest;
use sha2::Sha256;

use super::cell;
use super::numeric;
use super::Source;
use super::EVIDENCE_LIMIT;
use super::MAX_ANALYSIS_ROWS;

const VERSION: u16 = 1;
const SEED: u64 = 0x4f52_4143_4c45_0101;
const MAX_FEATURES: usize = 8;
const MIN_ROWS: usize = 200;
const HIDDEN_UNITS: usize = 12;
const BATCH_ROWS: usize = 32;
const UPDATES: usize = 640;
const LEARNING_RATE: f64 = 0.01;
const IMPROVEMENT_RATIO: f64 = 0.95;
const RIDGE: f64 = 1e-8;

pub(super) struct TestMetrics {
    pub(super) rows: usize,
    pub(super) mean_rmse: f64,
    pub(super) linear_rmse: f64,
    pub(super) mlp_rmse: f64,
}

impl TestMetrics {
    fn improved(&self) -> bool {
        self.mlp_rmse < IMPROVEMENT_RATIO * self.mean_rmse.min(self.linear_rmse)
    }
}

pub(super) struct Evaluation {
    pub(super) qualified: bool,
    pub(super) training_rows: usize,
    pub(super) excluded_rows: usize,
    pub(super) validation: TestMetrics,
    pub(super) holdout: TestMetrics,
    pub(super) model_sha256: String,
    pub(super) split_sha256: String,
    pub(super) parameters: usize,
    pub(super) evidence: Vec<String>,
    pub(super) feature_sensitivity: Vec<(usize, f64)>,
}

struct Row<'a> {
    id: &'a str,
    features: [f64; MAX_FEATURES],
    target: f64,
}

#[derive(Clone, Copy)]
struct Scale {
    mean: f64,
    deviation: f64,
}

impl Scale {
    fn fit(rows: &[Row<'_>], value: impl Fn(&Row<'_>) -> f64) -> Option<Self> {
        let count = rows.len() as f64;
        let mean = rows.iter().map(&value).sum::<f64>() / count;
        let deviation = (rows
            .iter()
            .map(|row| (value(row) - mean).powi(2))
            .sum::<f64>()
            / count)
            .sqrt();
        (deviation.is_finite() && deviation > 8.0 * f64::EPSILON * mean.abs())
            .then_some(Self { mean, deviation })
    }

    fn standardize(self, value: f64) -> Result<f64, &'static str> {
        let standardized = (value - self.mean) / self.deviation;
        if standardized.abs() <= 1e100 {
            Ok(standardized)
        } else {
            Err("The values exceed the experiment’s supported range after training-only scaling.")
        }
    }
}

/// Fit the same fixed architecture on each eligible scope. The validation and
/// holdout partitions supply evaluation and reporting only.
pub(super) fn evaluate(source: &Source<'_>) -> Result<Evaluation, &'static str> {
    let (target, fields) = selection(source)?;
    let mut rows = eligible_rows(source, target, &fields)?;
    let excluded_rows = source.rows.len() - rows.len();
    rows.sort_by_cached_key(|row| split_key(row.id));
    let train_end = rows.len() * 3 / 5;
    let validation_end = rows.len() * 4 / 5;

    let training = &rows[..train_end];
    let target_scale = Scale::fit(training, |row| row.target)
        .ok_or("The numeric target needs variation in the training partition.")?;
    let input_scales: Vec<_> = (0..fields.len())
        .map(|slot| {
            Scale::fit(training, |row| row.features[slot])
                .ok_or("Each selected numeric feature needs variation in the training partition.")
        })
        .collect::<Result<_, _>>()?;

    for row in &mut rows[..train_end] {
        standardize(row, &input_scales, target_scale)?;
    }
    if (0..fields.len()).any(|slot| target_copy(&rows[..train_end], slot)) {
        return Err("A selected numeric feature is a direct or rescaled copy of the training target. Remove it.");
    }
    let train = &rows[..train_end];
    let linear = linear_fit(train, fields.len());
    let network = Network::fit(train, fields.len())?;
    let model_sha256 = network.fingerprint(source, target, &fields, &input_scales, target_scale);

    for row in &mut rows[train_end..] {
        standardize(row, &input_scales, target_scale)?;
    }
    let validation_rows = &rows[train_end..validation_end];
    let holdout_rows = &rows[validation_end..];
    let split_sha256 = split_fingerprint(
        &source.dataset.revision,
        target,
        &fields,
        [&rows[..train_end], validation_rows, holdout_rows],
    );
    let validation = metrics(validation_rows, &network, &linear, target_scale);
    let holdout = metrics(holdout_rows, &network, &linear, target_scale);
    let qualified = validation.improved() && holdout.improved();
    let feature_sensitivity = if qualified {
        fields
            .iter()
            .enumerate()
            .map(|(slot, &field)| {
                let occluded_rmse = rmse(holdout_rows, target_scale, |row| {
                    let mut inputs = row.features;
                    inputs[slot] = 0.0;
                    network.predict(&inputs)
                });
                (field, occluded_rmse - holdout.mlp_rmse)
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(Evaluation {
        qualified,
        training_rows: train_end,
        excluded_rows,
        validation,
        holdout,
        model_sha256,
        split_sha256,
        parameters: network.weights.len(),
        evidence: holdout_rows
            .iter()
            .take(EVIDENCE_LIMIT)
            .map(|row| row.id.to_owned())
            .collect(),
        feature_sensitivity,
    })
}

fn selection(source: &Source<'_>) -> Result<(usize, Vec<usize>), &'static str> {
    if !matches!(source.dataset.key, DatasetKey::Csv { .. }) {
        return Err("Numeric model qualification is available for custom CSV datasets with independent rows.");
    }
    if source.scope.group_field.is_some() || source.scope.order_field.is_some() {
        return Err("This model requires independent rows. Grouped or ordered data needs a different holdout.");
    }
    if source.total_rows.or(source.dataset.row_count) != Some(source.rows.len() as u64)
        || source.rows.len() > MAX_ANALYSIS_ROWS
    {
        return Err("Numeric model qualification requires the complete source within the analysis row budget.");
    }
    let target = source
        .field(source.scope.target_field.as_deref())
        .ok_or("Select the outcome column to test the numeric model.")?;
    if !(1..=MAX_FEATURES).contains(&source.scope.fields.len()) {
        return Err("Select one to eight numeric input fields for the model.");
    }
    let mut seen = BTreeSet::new();
    let fields = source.scope.fields.iter().map(|name| {
        let field = source.field(Some(name)).ok_or("A selected numeric feature is missing.")?;
        if field == target || !seen.insert(field) {
            return Err("Select distinct numeric inputs and leave the outcome column out of the input list.");
        }
        let name = name.to_ascii_lowercase();
        if matches!(name.as_str(), "id" | "uuid" | "guid" | "row_number" | "row_index")
            || name.ends_with("_id")
        {
            return Err("Select numeric measurements instead of identifier columns for the model.");
        }
        Ok(field)
    }).collect::<Result<_, _>>()?;
    Ok((target, fields))
}

fn eligible_rows<'a>(
    source: &Source<'a>,
    target: usize,
    fields: &[usize],
) -> Result<Vec<Row<'a>>, &'static str> {
    let mut ids = BTreeSet::new();
    let mut inputs = BTreeSet::new();
    let mut rows = Vec::with_capacity(source.rows.len());
    for row in source.rows {
        if row.id.trim().is_empty() || !ids.insert(row.id.as_str()) {
            return Err(
                "Unique source row IDs are required before building an independent holdout.",
            );
        }
        let Some(target) = cell(row, target).and_then(numeric) else {
            continue;
        };
        let mut features = [0.0; MAX_FEATURES];
        let mut complete = true;
        for (slot, &field) in fields.iter().enumerate() {
            match cell(row, field).and_then(numeric) {
                Some(value) => features[slot] = value,
                None => {
                    complete = false;
                    break;
                }
            }
        }
        if complete {
            let key = features.map(|value| if value == 0.0 { 0 } else { value.to_bits() });
            if !inputs.insert(key) {
                return Err("Repeated input values need a grouped holdout to avoid testing a training example.");
            }
            rows.push(Row {
                id: &row.id,
                features,
                target,
            });
        }
    }
    if rows.len() < MIN_ROWS || rows.len() * 5 < source.rows.len() * 4 {
        return Err("The numeric model needs at least 200 complete rows and 80% numeric coverage.");
    }
    Ok(rows)
}

fn split_key(id: &str) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(SEED.to_le_bytes());
    digest.update(id.as_bytes());
    digest.finalize().into()
}

fn split_fingerprint(
    revision: &str,
    target: usize,
    fields: &[usize],
    partitions: [&[Row<'_>]; 3],
) -> String {
    let mut digest = Sha256::new();
    digest.update(b"oracle-split-regression-v2\0");
    digest.update(SEED.to_le_bytes());
    digest.update((revision.len() as u64).to_le_bytes());
    digest.update(revision.as_bytes());
    digest.update((target as u64).to_le_bytes());
    digest.update((fields.len() as u64).to_le_bytes());
    for &field in fields {
        digest.update((field as u64).to_le_bytes());
    }
    for partition in partitions {
        digest.update((partition.len() as u64).to_le_bytes());
        for row in partition {
            digest.update((row.id.len() as u64).to_le_bytes());
            digest.update(row.id.as_bytes());
        }
    }
    format!("{:x}", digest.finalize())
}

fn standardize(row: &mut Row<'_>, scales: &[Scale], target: Scale) -> Result<(), &'static str> {
    for (slot, scale) in scales.iter().enumerate() {
        row.features[slot] = scale.standardize(row.features[slot])?;
    }
    row.target = target.standardize(row.target)?;
    Ok(())
}

fn target_copy(training: &[Row<'_>], slot: usize) -> bool {
    [1.0, -1.0].into_iter().any(|sign| {
        training
            .iter()
            .all(|row| (row.features[slot] - sign * row.target).abs() <= 1e-8)
    })
}

fn linear_fit(rows: &[Row<'_>], features: usize) -> Vec<f64> {
    // Small ridge regularization stabilizes collinear features. Train-centered
    // inputs and outcome also give the intercept in original units.
    let mut normal = [[0.0; MAX_FEATURES + 1]; MAX_FEATURES];
    let count = rows.len() as f64;
    for row in rows {
        let x = &row.features[..features];
        for (coefficient, &value) in x.iter().enumerate() {
            for (other, &other_value) in x.iter().enumerate() {
                normal[coefficient][other] += value * other_value / count;
            }
            normal[coefficient][features] += value * row.target / count;
        }
    }
    for (pivot, row) in normal[..features].iter_mut().enumerate() {
        row[pivot] += RIDGE;
    }
    for pivot in 0..features {
        let best = (pivot..features)
            .max_by(|&a, &b| normal[a][pivot].abs().total_cmp(&normal[b][pivot].abs()))
            .expect("pivot has at least one row");
        normal.swap(pivot, best);
        let factor = normal[pivot][pivot];
        for value in &mut normal[pivot][pivot..=features] {
            *value /= factor;
        }
        let pivot_row = normal[pivot];
        for (other_index, row) in normal[..features].iter_mut().enumerate() {
            if other_index != pivot {
                let factor = row[pivot];
                for column in pivot..=features {
                    row[column] -= factor * pivot_row[column];
                }
            }
        }
    }
    normal[..features].iter().map(|row| row[features]).collect()
}

fn metrics(rows: &[Row<'_>], network: &Network, linear: &[f64], target: Scale) -> TestMetrics {
    TestMetrics {
        rows: rows.len(),
        mean_rmse: rmse(rows, target, |_| 0.0),
        linear_rmse: rmse(rows, target, |row| dot(linear, &row.features)),
        mlp_rmse: rmse(rows, target, |row| network.predict(&row.features)),
    }
}

fn rmse(rows: &[Row<'_>], target: Scale, predict: impl Fn(&Row<'_>) -> f64) -> f64 {
    let squared = rows
        .iter()
        .map(|row| (predict(row) - row.target).powi(2))
        .sum::<f64>();
    (squared / rows.len() as f64).sqrt() * target.deviation
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

struct Network {
    features: usize,
    weights: Vec<f64>,
}

impl Network {
    fn fit(rows: &[Row<'_>], features: usize) -> Result<Self, &'static str> {
        let mut seed = SEED;
        let width = features + 2;
        let output_bias = width * HIDDEN_UNITS;
        let mut network = Self {
            features,
            weights: vec![0.0; output_bias + 1],
        };
        let bound = (6.0 / (features + HIDDEN_UNITS) as f64).sqrt();
        for unit in network.weights[..output_bias].chunks_exact_mut(width) {
            for weight in &mut unit[..features] {
                *weight = initial_weight(&mut seed, bound);
            }
            unit[features + 1] = initial_weight(&mut seed, bound);
        }

        let mut optimizer = Adam::new(network.weights.len());
        let mut gradient = vec![0.0; network.weights.len()];
        for _ in 0..UPDATES {
            gradient.fill(0.0);
            for _ in 0..BATCH_ROWS {
                let row = &rows[(next(&mut seed) % rows.len() as u64) as usize];
                network.add_gradient(row, &mut gradient);
            }
            optimizer.update(&mut network.weights, &gradient);
        }
        if network.weights.iter().all(|weight| weight.is_finite()) {
            Ok(network)
        } else {
            Err("The selected features could not produce a finite numeric model.")
        }
    }

    fn forward(&self, inputs: &[f64]) -> ([f64; HIDDEN_UNITS], f64) {
        let width = self.features + 2;
        let bias_index = width * HIDDEN_UNITS;
        let mut hidden = [0.0; HIDDEN_UNITS];
        let mut output = self.weights[bias_index];
        for (unit, weights) in self.weights[..bias_index].chunks_exact(width).enumerate() {
            let activation =
                (dot(&weights[..self.features], inputs) + weights[self.features]).tanh();
            hidden[unit] = activation;
            output += activation * weights[self.features + 1];
        }
        (hidden, output)
    }

    fn predict(&self, inputs: &[f64]) -> f64 {
        self.forward(inputs).1
    }

    fn add_gradient(&self, row: &Row<'_>, gradient: &mut [f64]) {
        let (hidden, prediction) = self.forward(&row.features);
        let residual = (prediction - row.target) / BATCH_ROWS as f64;
        let width = self.features + 2;
        let bias_index = width * HIDDEN_UNITS;
        gradient[bias_index] += residual;
        for (index, &value) in hidden.iter().enumerate() {
            let start = index * width;
            let output = start + self.features + 1;
            gradient[output] += residual * value;
            let hidden_residual = residual * self.weights[output] * (1.0 - value * value);
            gradient[output - 1] += hidden_residual;
            for (weight, feature) in gradient[start..output - 1].iter_mut().zip(&row.features) {
                *weight += hidden_residual * feature;
            }
        }
    }

    fn fingerprint(
        &self,
        source: &Source<'_>,
        target: usize,
        fields: &[usize],
        scales: &[Scale],
        target_scale: Scale,
    ) -> String {
        let mut digest = Sha256::new();
        digest.update(VERSION.to_le_bytes());
        digest.update(SEED.to_le_bytes());
        digest.update(source.dataset.revision.as_bytes());
        digest.update([0]);
        digest.update((target as u64).to_le_bytes());
        for (&field, scale) in fields.iter().zip(scales) {
            digest.update((field as u64).to_le_bytes());
            digest.update(scale.mean.to_le_bytes());
            digest.update(scale.deviation.to_le_bytes());
        }
        digest.update(target_scale.mean.to_le_bytes());
        digest.update(target_scale.deviation.to_le_bytes());
        for weight in &self.weights {
            digest.update(weight.to_le_bytes());
        }
        format!("{:x}", digest.finalize())
    }
}

fn initial_weight(seed: &mut u64, bound: f64) -> f64 {
    let fraction = (next(seed) >> 11) as f64 / (1_u64 << 53) as f64;
    (2.0 * fraction - 1.0) * bound
}

fn next(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut word = *seed;
    word = (word ^ (word >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    word = (word ^ (word >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    word ^ (word >> 31)
}

struct Adam {
    momentum: Vec<f64>,
    variance: Vec<f64>,
    momentum_decay: f64,
    variance_decay: f64,
}

impl Adam {
    fn new(parameters: usize) -> Self {
        Self {
            momentum: vec![0.0; parameters],
            variance: vec![0.0; parameters],
            momentum_decay: 1.0,
            variance_decay: 1.0,
        }
    }

    fn update(&mut self, weights: &mut [f64], gradient: &[f64]) {
        const BETA1: f64 = 0.9;
        const BETA2: f64 = 0.999;
        self.momentum_decay *= BETA1;
        self.variance_decay *= BETA2;
        for (((weight, momentum), variance), &gradient) in weights
            .iter_mut()
            .zip(&mut self.momentum)
            .zip(&mut self.variance)
            .zip(gradient)
        {
            *momentum = BETA1 * *momentum + (1.0 - BETA1) * gradient;
            *variance = BETA2 * *variance + (1.0 - BETA2) * gradient * gradient;
            let corrected_momentum = *momentum / (1.0 - self.momentum_decay);
            let corrected_variance = *variance / (1.0 - self.variance_decay);
            *weight -= LEARNING_RATE * corrected_momentum / (corrected_variance.sqrt() + 1e-8);
        }
    }
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::AnalysisRow;
    use fleetworks_contracts::analysis::AnalysisScope;
    use fleetworks_contracts::analysis::DatasetRef;

    use super::*;

    fn fixture(label: impl Fn(f64, f64) -> f64) -> (DatasetRef, AnalysisScope, Vec<AnalysisRow>) {
        let key = DatasetKey::Csv {
            id: "test".to_owned(),
        };
        let dataset = DatasetRef::new(
            key.clone(),
            "Synthetic".to_owned(),
            "r1".to_owned(),
            ["x", "y", "outcome"].map(str::to_owned).to_vec(),
        );
        let mut scope = AnalysisScope::new(key, "r1".to_owned());
        scope.fields = ["x", "y"].map(str::to_owned).to_vec();
        scope.target_field = Some("outcome".to_owned());
        let rows = (0..24)
            .flat_map(|a| {
                let label = &label;
                (0..24).map(move |b| {
                    let x = f64::from(a) / 23.0 * 4.0 - 2.0;
                    let y = f64::from(b) / 23.0 * 4.0 - 2.0;
                    AnalysisRow::new(
                        format!("row-{a}-{b}"),
                        [x, y, label(x, y)]
                            .map(|value| Some(value.to_string()))
                            .to_vec(),
                    )
                })
            })
            .collect();
        (dataset, scope, rows)
    }

    fn source<'a>(
        dataset: &'a DatasetRef,
        scope: &'a AnalysisScope,
        rows: &'a [AnalysisRow],
    ) -> Source<'a> {
        Source {
            dataset,
            scope,
            rows,
            total_rows: Some(rows.len() as u64),
            fields: vec![0, 1],
        }
    }

    #[test]
    fn nonlinear_regression_qualifies_against_mean_and_linear_on_both_folds() {
        let (dataset, scope, mut rows) = fixture(|x, y| 3.0 * x * x + x * y - y * y);
        let result = evaluate(&source(&dataset, &scope, &rows)).unwrap();
        assert!(
            result.qualified,
            "held-out MLP RMSE was {}",
            result.holdout.mlp_rmse
        );
        assert!(result.validation.mlp_rmse < 0.5 * result.validation.linear_rmse);
        assert!(result.holdout.mlp_rmse < 0.5 * result.holdout.linear_rmse);
        assert_eq!(
            result.training_rows + result.validation.rows + result.holdout.rows,
            rows.len()
        );
        assert_eq!(result.excluded_rows, 0);
        assert_eq!(result.parameters, 49);
        assert_eq!(result.feature_sensitivity.len(), 2);
        assert!(result
            .feature_sensitivity
            .iter()
            .all(|&(_, delta)| delta > 0.0));
        assert_eq!(result.model_sha256.len(), 64);
        assert_eq!(result.split_sha256.len(), 64);

        rows.reverse();
        let repeated = evaluate(&source(&dataset, &scope, &rows)).unwrap();
        assert_eq!(result.model_sha256, repeated.model_sha256);
        assert_eq!(result.split_sha256, repeated.split_sha256);
        assert_eq!(result.evidence, repeated.evidence);
    }

    #[test]
    fn split_identity_changes_with_validation_membership_outside_reported_evidence() {
        let (dataset, scope, mut rows) = fixture(|x, y| 3.0 * x * x + x * y - y * y);
        let original = evaluate(&source(&dataset, &scope, &rows)).unwrap();
        rows.sort_by_cached_key(|row| split_key(&row.id));
        let train_end = rows.len() * 3 / 5;
        let validation_end = rows.len() * 4 / 5;
        let lower_key = split_key(&rows[train_end].id);
        let upper_key = split_key(&rows[validation_end - 1].id);
        rows[train_end + 1].id = (0..1000)
            .map(|index| format!("replacement-{index}"))
            .find(|id| {
                let key = split_key(id);
                lower_key < key && key < upper_key
            })
            .expect("replacement with a key inside the validation partition");

        let changed = evaluate(&source(&dataset, &scope, &rows)).unwrap();
        assert_eq!(original.training_rows, changed.training_rows);
        assert_eq!(original.validation.rows, changed.validation.rows);
        assert_eq!(original.holdout.rows, changed.holdout.rows);
        assert_eq!(original.evidence, changed.evidence);
        assert_eq!(original.model_sha256, changed.model_sha256);
        assert_ne!(original.split_sha256, changed.split_sha256);
    }

    #[test]
    fn training_and_scaling_ignore_held_out_values() {
        let (dataset, scope, mut rows) = fixture(|x, y| 3.0 * x * x + x * y - y * y);
        let original = evaluate(&source(&dataset, &scope, &rows)).unwrap();
        rows.sort_by_cached_key(|row| split_key(&row.id));
        let holdout_start = rows.len() * 4 / 5;
        for row in &mut rows[holdout_start..] {
            let x = row.values[0].as_deref().unwrap().parse::<f64>().unwrap();
            row.values[0] = Some((x + 20.0).to_string());
            row.values[2] = Some("10000".to_owned());
        }
        let changed = evaluate(&source(&dataset, &scope, &rows)).unwrap();
        assert_eq!(original.model_sha256, changed.model_sha256);
        assert_eq!(original.split_sha256, changed.split_sha256);
        assert_eq!(original.validation.mlp_rmse, changed.validation.mlp_rmse);
        assert_eq!(original.evidence, changed.evidence);
        assert!(changed.holdout.mlp_rmse > original.holdout.mlp_rmse);
    }

    #[test]
    fn fitted_linear_baseline_prevents_spurious_nonlinear_promotion() {
        let (dataset, scope, rows) = fixture(|x, y| 4.2 + 1.2 * x - 3.0 * y);
        let result = evaluate(&source(&dataset, &scope, &rows)).unwrap();
        assert!(!result.qualified);
        assert!(result.holdout.linear_rmse < 1e-6);
        assert!(result.holdout.linear_rmse < result.holdout.mlp_rmse);
        assert!(result.feature_sensitivity.is_empty());
    }

    #[test]
    fn rejects_affine_target_leakage_and_repeated_feature_vectors() {
        let (dataset, scope, mut rows) = fixture(|x, _| 13.0 - 4.0 * x);
        let reason = evaluate(&source(&dataset, &scope, &rows)).err().unwrap();
        assert!(reason.contains("copy"), "{reason}");

        rows[1].values = rows[0].values.clone();
        let reason = evaluate(&source(&dataset, &scope, &rows)).err().unwrap();
        assert!(reason.contains("grouped holdout"), "{reason}");

        rows[1].id = rows[0].id.clone();
        let reason = evaluate(&source(&dataset, &scope, &rows)).err().unwrap();
        assert!(reason.contains("Unique source row IDs"), "{reason}");
    }

    #[test]
    fn rejects_implicit_or_temporal_inputs_and_too_few_complete_rows() {
        let (dataset, mut scope, rows) = fixture(|x, y| x * y);
        let reason = evaluate(&source(&dataset, &scope, &rows[..50]))
            .err()
            .unwrap();
        assert!(reason.contains("200 complete"), "{reason}");

        scope.order_field = Some("x".to_owned());
        let reason = evaluate(&source(&dataset, &scope, &rows)).err().unwrap();
        assert!(reason.contains("different holdout"), "{reason}");

        scope.order_field = None;
        scope.fields.clear();
        let reason = evaluate(&source(&dataset, &scope, &rows)).err().unwrap();
        assert!(reason.contains("numeric input fields"), "{reason}");
    }
}
