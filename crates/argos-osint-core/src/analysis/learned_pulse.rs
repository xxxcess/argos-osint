//! A bounded autoregressive network for complete, regularly ordered Pulse series.

use std::collections::BTreeMap;

use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::Verification;
use sha2::Digest;
use sha2::Sha256;

use super::cell;
use super::history::Order;
use super::number;
use super::numeric;
use super::preview;
use super::table;
use super::Finding;
use super::Source;
use super::EVIDENCE_LIMIT;
use super::MAX_ANALYSIS_ROWS;

const METHOD: &str = "pulse-mlp-v1";
const MIN_ROWS: usize = 40;
const MAX_SERIES: usize = 128;
const LAGS: usize = 6;
const WIDTH: usize = 8;
const SEED: u64 = 0x4f6e_6553_7465_7001;
const UPDATES: usize = 640;
const BATCH_SIZE: usize = 16;
const LEARNING_RATE: f64 = 0.025;
const IMPROVEMENT_RATIO: f64 = 0.95;

struct Observation<'a> {
    order: Order,
    id: &'a str,
    value: Option<f64>,
}

/// Fit and qualify one forecast from the bounded, complete source window.
pub(super) fn analyze(source: &Source<'_>) -> Option<Finding> {
    let (label, series) = ordered_series(source)?;
    let values: Vec<_> = series.iter().map(|row| row.value).collect::<Option<_>>()?;
    let backtest = evaluate(&values)?;
    let estimate = backtest.estimate?;
    let method = format!("{METHOD}:{}", backtest.model_sha256);
    let target = preview(source.scope.target_field.as_deref()?);
    let target = if source.scope.group_field.is_some() {
        format!("{target} in {}", preview(label))
    } else {
        target
    };
    let mut finding = source.finding(
        "Learned one-step forecast",
        format!(
            "The next-step estimate for {target} is {}.",
            number(estimate)
        ),
        &method,
        Verification::Estimated,
    );
    finding.denominator = Some(backtest.holdout.rows as u64);
    let holdout = &series[series.len() - backtest.holdout.rows..];
    finding.evidence = holdout
        .iter()
        .take(EVIDENCE_LIMIT - LAGS)
        .chain(holdout[holdout.len() - LAGS..].iter())
        .map(|row| row.id.to_owned())
        .collect();
    let partitions = [
        ("Validation", backtest.validation),
        ("Holdout", backtest.holdout),
    ];
    finding.data = table(
        &["Partition", "Observations", "Neural MAE", "Last-value MAE"],
        partitions
            .iter()
            .map(|(name, metrics)| {
                vec![
                    (*name).to_owned(),
                    metrics.rows.to_string(),
                    number(metrics.neural_mae),
                    number(metrics.naive_mae),
                ]
            })
            .collect(),
    );
    let mut marks = Vec::new();
    for (row, (section, metrics)) in partitions.into_iter().enumerate() {
        let errors = [
            ("Neural forecast", metrics.neural_mae),
            ("Last value", metrics.naive_mae),
        ];
        for (label, value) in errors {
            if let Some(mut mark) = super::model_mark(label, value) {
                mark.section = Some(section.to_owned());
                mark.denominator = Some(metrics.rows as u64);
                mark.table_row = Some(row);
                if row == 1 {
                    mark.evidence.clone_from(&finding.evidence);
                }
                marks.push(mark);
            }
        }
    }
    finding.chart = Some(ChartData::new(
        ChartKind::Bars,
        "MAE (lower is better)",
        marks,
    ));
    finding.limitations.push(format!(
        "The network learned from the first {} of {} observations in this series. Validation and holdout predictions used only earlier observations and kept those weights fixed.",
        backtest.training_rows,
        series.len()
    ));
    if source.scope.group_field.is_some() {
        finding.limitations.push(
            "The largest eligible group was selected before measuring forecast errors.".to_owned(),
        );
    }
    Some(finding)
}

fn ordered_series<'a>(source: &Source<'a>) -> Option<(&'a str, Vec<Observation<'a>>)> {
    if !(MIN_ROWS..=MAX_ANALYSIS_ROWS).contains(&source.rows.len())
        || source.total_rows != Some(source.rows.len() as u64)
        || matches!(&source.dataset.key, DatasetKey::Bbk { session_id: None })
    {
        return None;
    }
    let order_field = source.field(source.scope.order_field.as_deref())?;
    let value_field = source.field(source.scope.target_field.as_deref())?;
    let group_field = source.field(source.scope.group_field.as_deref());
    if value_field == order_field
        || group_field.is_some_and(|field| field == order_field || field == value_field)
    {
        return None;
    }
    let mut series = BTreeMap::<&str, Vec<Observation<'_>>>::new();
    for row in source.rows {
        let label = match group_field {
            Some(field) => cell(row, field)?,
            None => "all selected rows",
        };
        if series.len() == MAX_SERIES && !series.contains_key(label) {
            return None;
        }
        // Keep complete membership. Dropping a row could hide a gap or tie.
        series.entry(label).or_default().push(Observation {
            id: row.id.as_str(),
            order: Order::parse(cell(row, order_field)?)?,
            value: cell(row, value_field).and_then(numeric),
        });
    }

    let mut selected = None;
    let mut largest = MIN_ROWS - 1;
    for (label, mut rows) in series {
        if rows.len() > largest
            && rows.iter().all(|row| row.value.is_some())
            && regular_order(&mut rows)
        {
            largest = rows.len();
            selected = Some((label, rows));
        }
    }
    selected
}

fn regular_order(rows: &mut [Observation<'_>]) -> bool {
    rows.sort_by_key(|row| row.order);
    let Some(step) = difference(rows[1].order, rows[0].order).filter(|step| *step > 0) else {
        return false;
    };
    rows.windows(2)
        .all(|pair| difference(pair[1].order, pair[0].order) == Some(step))
}

fn difference(later: Order, earlier: Order) -> Option<i64> {
    match (later, earlier) {
        (Order::Integer(later), Order::Integer(earlier))
        | (Order::Time(later), Order::Time(earlier)) => later.checked_sub(earlier),
        _ => None,
    }
}

struct Backtest {
    training_rows: usize,
    validation: Metrics,
    holdout: Metrics,
    estimate: Option<f64>,
    model_sha256: String,
}

#[derive(Clone, Copy)]
struct Metrics {
    rows: usize,
    neural_mae: f64,
    naive_mae: f64,
}

impl Metrics {
    fn qualifies(self) -> bool {
        self.neural_mae < IMPROVEMENT_RATIO * self.naive_mae
    }
}

fn evaluate(values: &[f64]) -> Option<Backtest> {
    if !(MIN_ROWS..=MAX_ANALYSIS_ROWS).contains(&values.len()) {
        return None;
    }
    let training_rows = values.len() * 3 / 5;
    let validation_end = values.len() * 4 / 5;
    let train = &values[..training_rows];
    let center = train.iter().sum::<f64>() / training_rows as f64;
    let scale = (train
        .iter()
        .map(|value| (value - center).powi(2))
        .sum::<f64>()
        / training_rows as f64)
        .sqrt();
    if !scale.is_finite() || scale <= f64::EPSILON * center.abs() {
        return None;
    }
    let normalized = values
        .iter()
        .map(|value| {
            let value = (value - center) / scale;
            (value.abs() <= 1e6).then_some(value)
        })
        .collect::<Option<Vec<_>>>()?;
    let network = Network::fit(&normalized[..training_rows]);
    let validation = compare(&network, &normalized, training_rows, validation_end, scale)?;
    let holdout = compare(
        &network,
        &normalized,
        validation_end,
        normalized.len(),
        scale,
    )?;
    let estimate = (validation.qualifies() && holdout.qualifies())
        .then(|| center + scale * network.next(&normalized[normalized.len() - LAGS..]))
        .filter(|value| value.is_finite());
    Some(Backtest {
        training_rows,
        validation,
        holdout,
        estimate,
        model_sha256: network.digest(center, scale),
    })
}

fn compare(
    model: &Network,
    values: &[f64],
    start: usize,
    end: usize,
    scale: f64,
) -> Option<Metrics> {
    let mut neural_error = 0.0;
    let mut naive_error = 0.0;
    for current in start..end {
        let prior = &values[current - LAGS..current];
        neural_error += (values[current] - model.next(prior)).abs();
        naive_error += (values[current] - values[current - 1]).abs();
    }
    let rows = end - start;
    let neural_mae = neural_error * scale / rows as f64;
    let naive_mae = naive_error * scale / rows as f64;
    (neural_mae.is_finite() && naive_mae.is_finite()).then_some(Metrics {
        rows,
        neural_mae,
        naive_mae,
    })
}

#[derive(Default)]
struct Network {
    hidden: [[f64; LAGS + 1]; WIDTH],
    out: [f64; WIDTH + 1],
}

impl Network {
    fn weights(&self) -> impl Iterator<Item = &f64> {
        self.hidden.iter().flatten().chain(&self.out)
    }

    fn weights_mut(&mut self) -> impl Iterator<Item = &mut f64> {
        self.hidden.iter_mut().flatten().chain(&mut self.out)
    }

    fn activations(&self, inputs: &[f64]) -> [f64; WIDTH] {
        self.hidden.each_ref().map(|weights| {
            let affine = dot(&weights[..LAGS], inputs) + weights[LAGS];
            affine / (1.0 + affine.abs())
        })
    }

    fn residual(&self, hidden: &[f64; WIDTH]) -> f64 {
        dot(&self.out[..WIDTH], hidden) + self.out[WIDTH]
    }

    fn next(&self, inputs: &[f64]) -> f64 {
        inputs[LAGS - 1] + self.residual(&self.activations(inputs))
    }

    fn fit(values: &[f64]) -> Self {
        let mut state = SEED;
        let mut model = Self::default();
        for weight in model.weights_mut() {
            let bits = random(&mut state) >> 32;
            *weight = (bits as f64 / u32::MAX as f64 - 0.5) * 0.6;
        }
        for _ in 0..UPDATES {
            let mut gradient = Self::default();
            for _ in 0..BATCH_SIZE {
                let target = LAGS + (random(&mut state) >> 32) as usize % (values.len() - LAGS);
                let inputs = &values[target - LAGS..target];
                let hidden = model.activations(inputs);
                let error = model.residual(&hidden) + inputs[LAGS - 1] - values[target];
                gradient.out[WIDTH] += error;
                for (index, activation) in hidden.into_iter().enumerate() {
                    gradient.out[index] += error * activation;
                    // The squared distance from saturation is the softsign derivative.
                    let slope = (1.0 - activation.abs()).powi(2);
                    let delta = error * model.out[index] * slope;
                    gradient.hidden[index][LAGS] += delta;
                    for (weight, input) in gradient.hidden[index].iter_mut().zip(inputs) {
                        *weight += delta * input;
                    }
                }
            }
            for (weight, gradient) in model.weights_mut().zip(gradient.weights()) {
                *weight -= LEARNING_RATE * gradient / BATCH_SIZE as f64;
            }
        }
        model
    }

    fn digest(&self, center: f64, scale: f64) -> String {
        let mut hash = Sha256::new();
        hash.update(METHOD.as_bytes());
        for value in [center, scale].iter().chain(self.weights()) {
            hash.update(value.to_le_bytes());
        }
        format!("{:x}", hash.finalize())
    }
}

fn dot(weights: &[f64], inputs: &[f64]) -> f64 {
    weights.iter().zip(inputs).map(|(w, x)| w * x).sum()
}

fn random(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    *state
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::AnalysisRow;
    use fleetworks_contracts::analysis::AnalysisScope;
    use fleetworks_contracts::analysis::DatasetRef;

    use super::*;

    fn periodic_values() -> Vec<f64> {
        [3.0, 5.0, 8.0, 5.0, 2.0, 1.0]
            .into_iter()
            .cycle()
            .take(120)
            .collect()
    }

    fn fixture(values: &[f64]) -> (DatasetRef, AnalysisScope, Vec<AnalysisRow>) {
        let key = DatasetKey::Csv {
            id: "periodic".to_owned(),
        };
        let revision = "periodic-r1".to_owned();
        let dataset = DatasetRef::new(
            key.clone(),
            "Periodic values".to_owned(),
            revision.clone(),
            vec!["position".to_owned(), "value".to_owned()],
        );
        let mut scope = AnalysisScope::new(key, revision);
        scope.order_field = Some("position".to_owned());
        scope.target_field = Some("value".to_owned());
        let rows = values
            .iter()
            .enumerate()
            .rev()
            .map(|(index, value)| {
                AnalysisRow::new(
                    format!("row-{index}"),
                    vec![Some(index.to_string()), Some(value.to_string())],
                )
            })
            .collect();
        (dataset, scope, rows)
    }

    #[test]
    fn seasonal_series_earns_one_step_estimate_and_pinned_evidence() {
        let values = periodic_values();
        let metrics = evaluate(&values).unwrap();
        assert!(metrics.validation.qualifies());
        assert!(metrics.holdout.qualifies());
        assert!((metrics.estimate.unwrap() - 3.0).abs() < 0.3);

        let (dataset, scope, rows) = fixture(&values);
        let source = Source {
            scope: &scope,
            dataset: &dataset,
            rows: &rows,
            total_rows: Some(rows.len() as u64),
            fields: vec![0, 1],
        };
        let finding = analyze(&source).unwrap();
        assert_eq!(finding.verification, Verification::Estimated);
        assert!(finding.detail.contains("estimate for value"));
        assert_eq!(finding.denominator, Some(24));
        assert_eq!(finding.method, format!("{METHOD}:{}", metrics.model_sha256));
        assert_eq!(metrics.model_sha256.len(), 64);
        assert_eq!(finding.evidence.first().map(String::as_str), Some("row-96"));
        assert_eq!(finding.chart.as_ref().unwrap().marks.len(), 4);
        assert!(finding.data.is_some());
        assert_eq!(analyze(&source), Some(finding));
    }

    #[test]
    fn changed_holdout_does_not_change_fit_or_validation_and_can_veto_estimate() {
        let mut values = periodic_values();
        let original = evaluate(&values).unwrap();
        let holdout_start = values.len() * 4 / 5;
        let last_observed = values[holdout_start - 1];
        values[holdout_start..].fill(last_observed);

        let shifted = evaluate(&values).unwrap();
        assert_eq!(shifted.model_sha256, original.model_sha256);
        assert_eq!(
            shifted.validation.neural_mae,
            original.validation.neural_mae
        );
        assert_eq!(shifted.validation.naive_mae, original.validation.naive_mae);
        assert_eq!(shifted.holdout.naive_mae, 0.0);
        assert!(shifted.estimate.is_none());
    }

    #[test]
    fn a_complete_group_can_qualify_alongside_an_unusable_group() {
        let values = periodic_values();
        let (mut dataset, mut scope, mut rows) = fixture(&values);
        dataset.fields.push("site".to_owned());
        scope.group_field = Some("site".to_owned());
        for row in &mut rows {
            row.values.push(Some("South".to_owned()));
        }
        rows.extend(values.iter().enumerate().map(|(index, value)| {
            AnalysisRow::new(
                format!("north-{index}"),
                vec![
                    Some(index.to_string()),
                    (index != 0).then(|| value.to_string()),
                    Some("North".to_owned()),
                ],
            )
        }));
        let source = Source {
            scope: &scope,
            dataset: &dataset,
            rows: &rows,
            total_rows: Some(rows.len() as u64),
            fields: vec![0, 1, 2],
        };
        let finding = analyze(&source).unwrap();
        assert!(finding.detail.contains("value in South"));
        assert!(finding.evidence.iter().all(|id| id.starts_with("row-")));
    }

    #[test]
    fn missing_measure_ties_gaps_and_partial_scope_abstain() {
        let values = periodic_values();
        let (dataset, scope, mut rows) = fixture(&values);
        rows[0].values[0] = rows[1].values[0].clone();
        let review = |rows: &[AnalysisRow], total_rows| {
            analyze(&Source {
                scope: &scope,
                dataset: &dataset,
                rows,
                total_rows,
                fields: vec![0, 1],
            })
        };
        let total = Some(rows.len() as u64);
        assert!(review(&rows, total).is_none());
        rows[0].values[0] = Some(values.len().to_string());
        assert!(review(&rows, total).is_none());
        rows[0].values[0] = Some((values.len() - 1).to_string());
        assert!(review(&rows, None).is_none());
        assert!(review(&rows, Some(values.len() as u64 + 1)).is_none());
        rows[0].values[1] = None;
        assert!(review(&rows, total).is_none());
    }
}
