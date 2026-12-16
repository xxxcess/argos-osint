use std::collections::BTreeSet;

use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::Verification;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;

use super::cell;
use super::history::Order;
use super::number;
use super::numeric;
use super::preview;
use super::qualified_mlp;
use super::table;
use super::Source;
use super::EVIDENCE_LIMIT;

const MIN_TRAIN: usize = 24;
const MIN_EVALUATION: usize = 8;
const MIN_CLASS: usize = 2;
const UNKNOWN_ORACLE_IDENTITY: &str = "unknown";
const RECEIPT_PREFIX: &str = "Oracle receipt identity: ";

fn unknown_oracle_identity() -> String {
    UNKNOWN_ORACLE_IDENTITY.to_owned()
}

/// Separate deterministic identities for an Oracle evaluation's data split and model fit.
/// Legacy receipts decode with explicit `"unknown"` defaults.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OracleReceiptIdentity {
    #[serde(default = "unknown_oracle_identity")]
    pub fit_id: String,
    #[serde(default = "unknown_oracle_identity")]
    pub split_id: String,
}

impl Default for OracleReceiptIdentity {
    fn default() -> Self {
        Self {
            fit_id: unknown_oracle_identity(),
            split_id: unknown_oracle_identity(),
        }
    }
}

impl OracleReceiptIdentity {
    #[must_use]
    pub(crate) fn new(fit_id: String, split_id: String) -> Self {
        Self { fit_id, split_id }
    }

    #[must_use]
    fn limitation_line(&self) -> String {
        format!(
            "{RECEIPT_PREFIX}fit_id={}, split_id={}.",
            self.fit_id, self.split_id
        )
    }
}

/// Extract the separate Oracle `fit_id` and `split_id` from a finding's limitations,
/// returning backward-compatible `"unknown"` defaults for legacy findings.
#[allow(dead_code)]
#[must_use]
pub(crate) fn extract_receipt_identity(finding: &Finding) -> OracleReceiptIdentity {
    for line in &finding.limitations {
        let Some(rest) = line.strip_prefix(RECEIPT_PREFIX) else {
            continue;
        };
        let rest = rest.trim_end_matches('.');
        let mut fit_id = None;
        let mut split_id = None;
        for part in rest.split(", ") {
            if let Some(value) = part.strip_prefix("fit_id=") {
                fit_id = Some(value.to_owned());
            } else if let Some(value) = part.strip_prefix("split_id=") {
                split_id = Some(value.to_owned());
            }
        }
        return OracleReceiptIdentity {
            fit_id: fit_id.unwrap_or_else(unknown_oracle_identity),
            split_id: split_id.unwrap_or_else(unknown_oracle_identity),
        };
    }
    OracleReceiptIdentity::default()
}

fn categorical_split_id(
    source: &Source<'_>,
    strategy: &str,
    key_field: Option<&str>,
    partitions: &Split<'_>,
) -> String {
    let mut hash = Sha256::new();
    hash.update(b"oracle-split-categorical-v1\0");
    hash.update(source.dataset.revision.as_bytes());
    hash.update([0]);
    hash.update(strategy.as_bytes());
    hash.update([0]);
    if let Some(field) = key_field {
        hash.update(field.as_bytes());
    }
    hash.update([0]);
    for partition in [
        &partitions.training,
        &partitions.validation,
        &partitions.holdout,
    ] {
        let mut ids: Vec<&str> = partition.iter().map(|row| row.row_id).collect();
        ids.sort_unstable();
        hash.update((ids.len() as u64).to_le_bytes());
        for id in ids {
            hash.update(id.as_bytes());
            hash.update([0]);
        }
        hash.update([0xff]);
    }
    format!("oracle-split-v1:{:x}", hash.finalize())
}

fn categorical_fit_id(
    source: &Source<'_>,
    target_name: &str,
    split_id: &str,
    counts: [usize; 2],
    majority_label: &str,
) -> String {
    let mut hash = Sha256::new();
    hash.update(b"oracle-fit-categorical-v1\0");
    hash.update(source.dataset.revision.as_bytes());
    hash.update([0]);
    hash.update(target_name.as_bytes());
    hash.update([0]);
    hash.update(split_id.as_bytes());
    hash.update([0]);
    hash.update((counts[0] as u64).to_le_bytes());
    hash.update((counts[1] as u64).to_le_bytes());
    hash.update(majority_label.as_bytes());
    format!("oracle-fit-v1:{:x}", hash.finalize())
}

fn regression_split_id(source: &Source<'_>, evaluation: &qualified_mlp::Evaluation) -> String {
    let mut hash = Sha256::new();
    hash.update(b"oracle-split-regression-v1\0");
    hash.update(source.dataset.revision.as_bytes());
    hash.update([0]);
    if let Some(target) = source.scope.target_field.as_deref() {
        hash.update(target.as_bytes());
    }
    hash.update([0]);
    for field in &source.scope.fields {
        hash.update(field.as_bytes());
        hash.update([0]);
    }
    hash.update((evaluation.training_rows as u64).to_le_bytes());
    hash.update((evaluation.validation.rows as u64).to_le_bytes());
    hash.update((evaluation.holdout.rows as u64).to_le_bytes());
    hash.update((evaluation.excluded_rows as u64).to_le_bytes());
    for row_id in &evaluation.evidence {
        hash.update(row_id.as_bytes());
        hash.update([0]);
    }
    format!("oracle-split-v1:{:x}", hash.finalize())
}

struct Example<'a> {
    row_id: &'a str,
    group: &'a str,
    order: Option<Order>,
    label: usize,
}

#[derive(Default)]
struct Split<'a> {
    training: Vec<Example<'a>>,
    validation: Vec<Example<'a>>,
    holdout: Vec<Example<'a>>,
}

pub(super) fn prediction(source: &Source<'_>) -> Result<Vec<Finding>, &'static str> {
    let target = source
        .field(source.scope.target_field.as_deref())
        .ok_or("Select an explicit target for held-out evaluation.")?;
    if source.total_rows != Some(source.rows.len() as u64) {
        return Err("Model qualification requires a complete source window. The current revision exceeds the bounded analysis window.");
    }
    let group = source.field(source.scope.group_field.as_deref());
    let order = source.field(source.scope.order_field.as_deref());
    if group.is_some() && order.is_some() {
        return Err("Choose a group holdout or a temporal holdout. Combining both needs a separate evaluation design.");
    }
    if let DatasetKey::Bbk { session_id } = &source.dataset.key {
        if session_id.is_some() {
            return Err(
                "A single BBK session cannot supply independent training and holdout sessions.",
            );
        }
        if source.dataset.fields[target] != "outcome" {
            return Err("Select the outcome field to evaluate completed BBK sessions.");
        }
    }
    let labels: BTreeSet<_> = source
        .rows
        .iter()
        .filter_map(|row| cell(row, target))
        .collect();
    if !labels.is_empty() && labels.iter().all(|value| numeric(value).is_some()) {
        return regression(source);
    }
    if labels.len() != 2 {
        return Err("The current categorical baseline needs exactly two observed labels.");
    }
    let labels: Vec<_> = labels.into_iter().collect();
    let mut records = Vec::new();
    for row in source.rows {
        let Some(label) = cell(row, target) else {
            continue;
        };
        let group_key = if let Some(field) = group {
            let Some(group) = cell(row, field) else {
                continue;
            };
            group
        } else {
            &row.id
        };
        let parsed_order = order
            .and_then(|field| cell(row, field))
            .and_then(Order::parse);
        if order.is_some() && parsed_order.is_none() {
            continue;
        }
        records.push(Example {
            row_id: &row.id,
            group: group_key,
            order: parsed_order,
            label: usize::from(label == labels[1]),
        });
    }
    let count = records.len();
    let partitions = partition(records, order.is_some())?;
    for (partition, minimum) in [
        (&partitions.training, MIN_TRAIN),
        (&partitions.validation, MIN_EVALUATION),
        (&partitions.holdout, MIN_EVALUATION),
    ] {
        if partition.len() < minimum
            || class_counts(partition)
                .iter()
                .any(|&count| count < MIN_CLASS)
        {
            return Err("Qualification needs at least 24 training rows, eight validation rows and eight holdout rows, with both labels represented in each partition.");
        }
        if group.is_some()
            && partition
                .iter()
                .map(|record| record.group)
                .collect::<BTreeSet<_>>()
                .len()
                < 2
        {
            return Err(
                "Group qualification needs at least two independent groups in every partition.",
            );
        }
    }
    let counts = class_counts(&partitions.training);
    let majority = usize::from(counts[1] > counts[0]);
    let split_strategy = if order.is_some() {
        "temporal"
    } else if group.is_some() {
        "group"
    } else {
        "row"
    };
    let split_key_field = source
        .scope
        .order_field
        .as_deref()
        .or(source.scope.group_field.as_deref());
    let split_id = categorical_split_id(source, split_strategy, split_key_field, &partitions);
    let fit_id = categorical_fit_id(
        source,
        &source.dataset.fields[target],
        &split_id,
        counts,
        labels[majority],
    );
    let receipt_identity = OracleReceiptIdentity::new(fit_id, split_id);
    let baseline = |_: &Example<'_>| majority;
    let validation = Metrics::calculate(&partitions.validation, baseline);
    let holdout = Metrics::calculate(&partitions.holdout, baseline);
    let mut finding = source.finding(
        "Held-out majority baseline",
        format!(
            "Training chose {}. Holdout accuracy {} and balanced accuracy {}.",
            preview(labels[majority]),
            number(holdout.accuracy()),
            number(holdout.balanced_accuracy())
        ),
        "Training-majority categorical baseline v1",
        Verification::Observed,
    );
    finding.denominator = Some(partitions.holdout.len() as u64);
    let results = [
        ("Validation baseline", validation),
        ("Holdout baseline", holdout),
    ];
    finding.data = table(
        &["Evaluation", "Rows", "Accuracy", "Balanced accuracy"],
        results
            .into_iter()
            .map(|(label, metrics)| {
                vec![
                    label.to_owned(),
                    metrics.total().to_string(),
                    number(metrics.accuracy()),
                    number(metrics.balanced_accuracy()),
                ]
            })
            .collect(),
    );
    finding.evidence = partitions
        .holdout
        .iter()
        .take(EVIDENCE_LIMIT)
        .map(|row| row.row_id.to_owned())
        .collect();
    let mut marks = Vec::new();
    for (row, (section, metrics)) in results.into_iter().enumerate() {
        for (label, value, count) in [
            (
                "Accuracy",
                metrics.accuracy(),
                Some(metrics.correct.iter().sum::<usize>() as u64),
            ),
            ("Balanced accuracy", metrics.balanced_accuracy(), None),
        ] {
            if let Some(mut mark) = ChartMark::numeric(label, 100.0 * value) {
                mark.section = Some(section.to_owned());
                mark.count = count;
                mark.denominator = Some(metrics.total() as u64);
                mark.table_row = Some(row);
                if row == 1 {
                    mark.evidence.clone_from(&finding.evidence);
                }
                marks.push(mark);
            }
        }
    }
    finding.chart = Some(ChartData::new(ChartKind::Bars, "Accuracy (%)", marks));
    finding.limitations.push(format!(
        "{count} source rows had eligible labels and order keys. Training used {} rows.",
        partitions.training.len()
    ));
    finding.limitations.push(if order.is_some() {
        "Temporal 60/20/20 split with no shared order value across partitions.".to_owned()
    } else {
        "Stable SHA-256 60/20/20 split by selected group or source record ID, salted with fleetworks-oracle-v1. Select a group field when multiple rows represent the same entity.".to_owned()
    });
    finding.limitations.push(receipt_identity.limitation_line());
    Ok(vec![finding])
}

fn regression(source: &Source<'_>) -> Result<Vec<Finding>, &'static str> {
    let evaluation = qualified_mlp::evaluate(source)?;
    let split_id = regression_split_id(source, &evaluation);
    let fit_id = format!("oracle-fit-v1:{}", evaluation.model_sha256);
    let receipt_identity = OracleReceiptIdentity::new(fit_id, split_id);
    let mut finding = source.finding("Held-out numeric evaluation", if evaluation.qualified {
        format!("The {}-parameter CPU network qualified on both evaluation folds. Holdout RMSE {} versus linear {} and mean {}.", evaluation.parameters, number(evaluation.holdout.mlp_rmse), number(evaluation.holdout.linear_rmse), number(evaluation.holdout.mean_rmse))
    } else {
        "The fitted network missed the required improvement over the deterministic mean and linear baselines.".to_owned()
    }, "Fixed 12-unit CPU MLP, mean and ridge-linear baselines v1", if evaluation.qualified { Verification::Estimated } else { Verification::Observed });
    finding.denominator = Some(evaluation.holdout.rows as u64);
    finding.evidence = evaluation.evidence;
    let folds = [
        ("Validation", &evaluation.validation),
        ("Holdout", &evaluation.holdout),
    ];
    finding.data = table(
        &["Evaluation", "Rows", "Mean RMSE", "Linear RMSE", "MLP RMSE"],
        folds
            .into_iter()
            .map(|(label, fold)| {
                vec![
                    label.to_owned(),
                    fold.rows.to_string(),
                    number(fold.mean_rmse),
                    number(fold.linear_rmse),
                    number(fold.mlp_rmse),
                ]
            })
            .collect(),
    );
    let mut marks = Vec::new();
    for (row, (section, fold)) in folds.into_iter().enumerate() {
        for (label, value) in [
            ("Mean baseline", fold.mean_rmse),
            ("Linear baseline", fold.linear_rmse),
            ("CPU network", fold.mlp_rmse),
        ] {
            if let Some(mut mark) = ChartMark::numeric(label, value) {
                mark.section = Some(section.to_owned());
                mark.denominator = Some(fold.rows as u64);
                mark.table_row = Some(row);
                if row == 1 {
                    mark.evidence.clone_from(&finding.evidence);
                }
                marks.push(mark);
            }
        }
    }
    if !marks.is_empty() {
        finding.chart = Some(ChartData::new(
            ChartKind::Bars,
            "RMSE (lower is better)",
            marks,
        ));
    }
    finding.limitations.push(format!("{} rows fitted the model and scaling. {} incomplete rows were excluded. Validation and holdout must each improve RMSE by more than 5% relative to the better baseline.", evaluation.training_rows, evaluation.excluded_rows));
    finding.limitations.push(format!("Stable SHA-256 row split 60/20/20. Trial fingerprint {}. This fit does not activate a saved predictor.", evaluation.model_sha256));
    finding.limitations.push("This split assumes independent observations. Declare grouping or chronology when records share a subject or time order.".to_owned());
    finding.limitations.push(receipt_identity.limitation_line());
    if !evaluation.qualified {
        return Ok(vec![finding]);
    }
    let mut sensitivity = source.finding(
        "Holdout feature sensitivity",
        "Rechecked holdout RMSE after replacing each input with its training mean.".to_owned(),
        "One-field training-mean substitution v1",
        Verification::Estimated,
    );
    sensitivity.denominator = finding.denominator;
    sensitivity.evidence.clone_from(&finding.evidence);
    sensitivity.data = table(
        &["Input field", "Holdout RMSE change"],
        evaluation
            .feature_sensitivity
            .into_iter()
            .map(|(field, change)| vec![preview(&source.dataset.fields[field]), number(change)])
            .collect(),
    );
    sensitivity
        .limitations
        .push("Sensitivity describes this model on the held-out rows.".to_owned());
    sensitivity
        .limitations
        .push(receipt_identity.limitation_line());
    Ok(vec![finding, sensitivity])
}

fn partition(mut records: Vec<Example<'_>>, temporal: bool) -> Result<Split<'_>, &'static str> {
    if temporal {
        let validation = records.len() * 3 / 5;
        let holdout = records.len() * 4 / 5;
        if validation == 0 || validation == holdout || holdout >= records.len() {
            return Err("Too few observations for chronological validation and holdout.");
        }
        records.sort_by_key(|record| record.order);
        let kind = records
            .first()
            .map(|record| record.order.map(|order| std::mem::discriminant(&order)));
        if records
            .last()
            .map(|record| record.order.map(|order| std::mem::discriminant(&order)))
            != kind
        {
            return Err("Choose an order field that consistently uses timestamps or integers.");
        }
        if records[validation - 1].order == records[validation].order
            || records[holdout - 1].order == records[holdout].order
        {
            return Err("The split would share an order value across partitions. Select a more precise order field.");
        }
        let test = records.split_off(holdout);
        let eval = records.split_off(validation);
        return Ok(Split {
            training: records,
            validation: eval,
            holdout: test,
        });
    }
    let mut split = Split::default();
    for record in records {
        let mut hash = Sha256::new();
        hash.update(b"fleetworks-oracle-v1\0");
        hash.update(record.group.as_bytes());
        let bytes = hash.finalize();
        let bucket = u16::from_be_bytes([bytes[0], bytes[1]]) % 100;
        match bucket {
            0..=59 => split.training.push(record),
            60..=79 => split.validation.push(record),
            _ => split.holdout.push(record),
        }
    }
    Ok(split)
}

fn class_counts(records: &[Example<'_>]) -> [usize; 2] {
    let mut counts = [0; 2];
    for row in records {
        counts[row.label] += 1;
    }
    counts
}

#[derive(Clone, Copy, Default)]
struct Metrics {
    expected: [usize; 2],
    correct: [usize; 2],
}

impl Metrics {
    fn calculate(rows: &[Example<'_>], predict: impl Fn(&Example<'_>) -> usize) -> Self {
        let mut metrics = Self::default();
        for row in rows {
            metrics.expected[row.label] += 1;
            metrics.correct[row.label] += usize::from(predict(row) == row.label);
        }
        metrics
    }

    fn total(self) -> usize {
        self.expected.iter().sum()
    }

    fn accuracy(self) -> f64 {
        self.correct.iter().sum::<usize>() as f64 / self.total() as f64
    }

    fn balanced_accuracy(self) -> f64 {
        (self.correct[0] as f64 / self.expected[0] as f64
            + self.correct[1] as f64 / self.expected[1] as f64)
            / 2.0
    }
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::AnalysisRow;
    use fleetworks_contracts::analysis::AnalysisScope;
    use fleetworks_contracts::analysis::DatasetRef;

    use super::*;

    fn categorical_fixture() -> (DatasetRef, AnalysisScope, Vec<AnalysisRow>) {
        let key = DatasetKey::Csv {
            id: "oracle-cat".to_owned(),
        };
        let dataset = DatasetRef::new(
            key.clone(),
            "Oracle Categorical".to_owned(),
            "rev-1".to_owned(),
            ["step", "entity", "outcome"].map(str::to_owned).to_vec(),
        );
        let mut scope = AnalysisScope::new(key, "rev-1".to_owned());
        scope.target_field = Some("outcome".to_owned());
        let rows = (0..120)
            .map(|i| {
                AnalysisRow::new(
                    format!("row-{i:03}"),
                    vec![
                        Some((i + 1).to_string()),
                        Some(format!("grp-{}", i % 20)),
                        Some(if i % 3 == 0 { "yes" } else { "no" }.to_owned()),
                    ],
                )
            })
            .collect();
        (dataset, scope, rows)
    }

    #[test]
    fn categorical_oracle_records_separate_deterministic_fit_and_split_identities() {
        let (dataset, scope, mut rows) = categorical_fixture();
        let source = Source {
            dataset: &dataset,
            scope: &scope,
            rows: &rows,
            total_rows: Some(rows.len() as u64),
            fields: vec![0, 1, 2],
        };
        let findings = prediction(&source).unwrap();
        let receipt = extract_receipt_identity(&findings[0]);
        assert!(receipt.fit_id.starts_with("oracle-fit-v1:"));
        assert!(receipt.split_id.starts_with("oracle-split-v1:"));
        assert_ne!(receipt.fit_id, receipt.split_id);

        // Reversing row order preserves both fit_id and split_id.
        rows.reverse();
        let reordered = Source {
            dataset: &dataset,
            scope: &scope,
            rows: &rows,
            total_rows: Some(rows.len() as u64),
            fields: vec![0, 1, 2],
        };
        let repeated = extract_receipt_identity(&prediction(&reordered).unwrap()[0]);
        assert_eq!(receipt, repeated);

        // Switching to temporal split changes split_id and fit_id.
        let mut temporal_scope = scope.clone();
        temporal_scope.order_field = Some("step".to_owned());
        let temporal = Source {
            dataset: &dataset,
            scope: &temporal_scope,
            rows: &rows,
            total_rows: Some(rows.len() as u64),
            fields: vec![0, 1, 2],
        };
        let temporal_receipt = extract_receipt_identity(&prediction(&temporal).unwrap()[0]);
        assert_ne!(temporal_receipt.split_id, receipt.split_id);
        assert_ne!(temporal_receipt.fit_id, receipt.fit_id);
    }

    #[test]
    fn numeric_oracle_records_separate_fit_and_split_identities_on_findings() {
        let key = DatasetKey::Csv {
            id: "oracle-reg".to_owned(),
        };
        let dataset = DatasetRef::new(
            key.clone(),
            "Oracle Regression".to_owned(),
            "rev-reg".to_owned(),
            ["x", "y", "outcome"].map(str::to_owned).to_vec(),
        );
        let mut scope = AnalysisScope::new(key, "rev-reg".to_owned());
        scope.fields = ["x", "y"].map(str::to_owned).to_vec();
        scope.target_field = Some("outcome".to_owned());
        let rows: Vec<AnalysisRow> = (0..24)
            .flat_map(|a| {
                (0..24).map(move |b| {
                    let x = f64::from(a) / 23.0 * 4.0 - 2.0;
                    let y = f64::from(b) / 23.0 * 4.0 - 2.0;
                    AnalysisRow::new(
                        format!("r-{a}-{b}"),
                        [x, y, 3.0 * x * x + x * y - y * y]
                            .map(|value| Some(value.to_string()))
                            .to_vec(),
                    )
                })
            })
            .collect();
        let source = Source {
            dataset: &dataset,
            scope: &scope,
            rows: &rows,
            total_rows: Some(rows.len() as u64),
            fields: vec![0, 1],
        };
        let findings = prediction(&source).unwrap();
        assert_eq!(findings.len(), 2);
        let primary = extract_receipt_identity(&findings[0]);
        let sensitivity = extract_receipt_identity(&findings[1]);
        assert!(primary.fit_id.starts_with("oracle-fit-v1:"));
        assert!(primary.split_id.starts_with("oracle-split-v1:"));
        assert_ne!(primary.fit_id, primary.split_id);
        assert_eq!(primary, sensitivity);
    }

    #[test]
    fn legacy_receipt_identity_uses_backward_compatible_defaults() {
        let decoded: OracleReceiptIdentity = serde_json::from_str("{}").unwrap();
        assert_eq!(decoded.fit_id, UNKNOWN_ORACLE_IDENTITY);
        assert_eq!(decoded.split_id, UNKNOWN_ORACLE_IDENTITY);

        let legacy_finding = Finding::new(
            "Legacy".to_owned(),
            "Detail".to_owned(),
            "Method".to_owned(),
            Verification::Observed,
        );
        assert_eq!(
            extract_receipt_identity(&legacy_finding),
            OracleReceiptIdentity::default()
        );
    }
}
