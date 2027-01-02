use std::collections::BTreeSet;

use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingProducer;
use fleetworks_contracts::analysis::OracleEvaluationIdentity;
use fleetworks_contracts::analysis::Verification;
use sha2::Digest;
use sha2::Sha256;

use super::cell;
use super::history::Order;
use super::number;
use super::numeric;
use super::preview;
use super::qualified_mlp;
use super::record_computation;
use super::scope_roles;
use super::table;
use super::Source;
use super::EVIDENCE_LIMIT;

const MIN_TRAIN: usize = 24;
const MIN_EVALUATION: usize = 8;
const MIN_CLASS: usize = 2;
const REGRESSION_MODEL: &str = "oracle-cpu-mlp-v1";

fn record_evaluation(
    source: &Source<'_>,
    finding: &mut Finding,
    identity: OracleEvaluationIdentity,
    producer: FindingProducer,
) {
    finding.limitations.push(format!(
        "Oracle receipt identity: fit_id={}, split_id={}.",
        identity.fit_id, identity.split_id
    ));
    finding.oracle_evaluation = Some(identity);
    record_computation(finding, source.scope, scope_roles(source.scope), producer);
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

/// Preview the same chronological qualification that a manual readiness build
/// will apply. Never infer order from the profile's hashed row IDs.
pub(crate) fn temporal_baseline_limit(
    rows: &[AnalysisRow],
    target: usize,
    order: usize,
) -> Option<&'static str> {
    let labels: BTreeSet<_> = rows.iter().filter_map(|row| cell(row, target)).collect();
    if labels.len() != 2 || labels.iter().all(|label| numeric(label).is_some()) {
        return None;
    }
    categorical_partitions(rows, target, Some(order), None, labels.last()?, true).err()
}

fn categorical_partitions<'a>(
    rows: &'a [AnalysisRow],
    target: usize,
    order: Option<usize>,
    group: Option<usize>,
    positive: &str,
    preview: bool,
) -> Result<Split<'a>, &'static str> {
    let mut records = Vec::new();
    for row in rows {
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
            label: usize::from(label == positive),
        });
    }
    let partitions = partition(records, order.is_some())?;
    const INSUFFICIENT: &str = "Qualification needs at least 24 training rows, eight validation rows and eight holdout rows, with both labels represented in each partition.";
    for (partition, minimum, missing) in [
        (
            &partitions.training,
            MIN_TRAIN,
            "Training needs at least two examples of each label.",
        ),
        (
            &partitions.validation,
            MIN_EVALUATION,
            "Validation needs at least two examples of each label.",
        ),
        (
            &partitions.holdout,
            MIN_EVALUATION,
            "The holdout needs at least two examples of each label.",
        ),
    ] {
        if partition.len() < minimum {
            return Err(INSUFFICIENT);
        }
        if class_counts(partition)
            .iter()
            .any(|&count| count < MIN_CLASS)
        {
            return Err(if preview { missing } else { INSUFFICIENT });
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
    Ok(partitions)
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
    let partitions = categorical_partitions(source.rows, target, order, group, labels[1], false)?;
    let count = partitions.training.len() + partitions.validation.len() + partitions.holdout.len();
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
    let receipt_identity = OracleEvaluationIdentity::new(fit_id, split_id);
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
    record_evaluation(
        source,
        &mut finding,
        receipt_identity,
        FindingProducer::DeterministicAnalysis,
    );
    Ok(vec![finding])
}

fn regression(source: &Source<'_>) -> Result<Vec<Finding>, &'static str> {
    let evaluation = qualified_mlp::evaluate(source)?;
    let split_id = format!("oracle-split-v2:{}", evaluation.split_sha256);
    let fit_id = format!("oracle-fit-v1:{}", evaluation.model_sha256);
    let receipt_identity = OracleEvaluationIdentity::new(fit_id, split_id);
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
    let producer = FindingProducer::NeuralAnalysis {
        model: REGRESSION_MODEL.to_owned(),
        sha256: evaluation.model_sha256,
    };
    record_evaluation(
        source,
        &mut finding,
        receipt_identity.clone(),
        producer.clone(),
    );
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
    record_evaluation(source, &mut sensitivity, receipt_identity, producer);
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
    fn preview_checks_actual_label_support_after_temporal_sorting() {
        let (_, _, mut rows) = categorical_fixture();
        rows.reverse();
        assert_eq!(temporal_baseline_limit(&rows, 2, 0), None);
        for (range, stage) in [
            (48..120, "Training"),
            (24..48, "Validation"),
            (0..24, "holdout"),
        ] {
            let mut missing = rows.clone();
            for row in &mut missing[range] {
                row.values[2] = Some("no".to_owned());
            }
            assert!(temporal_baseline_limit(&missing, 2, 0)
                .unwrap()
                .contains(stage));
        }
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
        let receipt = findings[0].oracle_evaluation.as_ref().unwrap();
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
        let repeated = prediction(&reordered).unwrap();
        assert_eq!(Some(receipt), repeated[0].oracle_evaluation.as_ref());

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
        let temporal = prediction(&temporal).unwrap();
        let temporal_receipt = temporal[0].oracle_evaluation.as_ref().unwrap();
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
        use fleetworks_contracts::analysis::Lens;
        use fleetworks_contracts::analysis::Stage;
        use fleetworks_contracts::analysis::StageStatus;

        let run = |stage, upstream: &[Finding]| {
            super::super::run_stage(
                stage,
                Lens::Oracle,
                &scope,
                &dataset,
                &rows,
                Some(rows.len() as u64),
                upstream,
            )
        };
        let result = run(Stage::Analyze, &[]);
        assert_eq!(result.receipt.status, StageStatus::Complete);
        assert_eq!(result.findings.len(), 2);

        let serialized = serde_json::to_value(&result.findings).unwrap();
        let findings: Vec<Finding> = serde_json::from_value(serialized.clone()).unwrap();
        let fit = findings[0].oracle_evaluation.as_ref().unwrap();
        assert_eq!(serialized[0]["oracle_evaluation"]["fit_id"], fit.fit_id);
        assert_eq!(serialized[0]["oracle_evaluation"]["split_id"], fit.split_id);
        assert_eq!(findings[1].oracle_evaluation.as_ref(), Some(fit));
        let fit_digest = fit.fit_id.strip_prefix("oracle-fit-v1:").unwrap();
        let split_digest = fit.split_id.strip_prefix("oracle-split-v2:").unwrap();
        assert_eq!(fit_digest.len(), 64);
        assert_eq!(split_digest.len(), 64);
        assert_ne!(fit_digest, split_digest);
        for finding in &findings {
            let producer = &finding.provenance.as_ref().unwrap().producer;
            assert!(matches!(
                producer,
                FindingProducer::NeuralAnalysis { model, sha256 }
                    if model == REGRESSION_MODEL && sha256 == fit_digest
            ));
        }
        assert_eq!(
            run(Stage::Verify, &findings).receipt.status,
            StageStatus::Complete
        );

        let mut changed_fit = findings.clone();
        changed_fit[0]
            .oracle_evaluation
            .as_mut()
            .unwrap()
            .fit_id
            .push('0');
        assert_eq!(
            run(Stage::Verify, &changed_fit).receipt.status,
            StageStatus::Failed
        );

        let mut changed_split = findings.clone();
        changed_split[1]
            .oracle_evaluation
            .as_mut()
            .unwrap()
            .split_id
            .push('0');
        assert_eq!(
            run(Stage::Verify, &changed_split).receipt.status,
            StageStatus::Failed
        );

        let mut missing_identity = findings.clone();
        missing_identity[0].oracle_evaluation = None;
        assert_eq!(
            run(Stage::Verify, &missing_identity).receipt.status,
            StageStatus::Failed
        );

        // Older checkpoints only carried the prose identity and the run producer.
        let mut legacy = findings;
        for finding in &mut legacy {
            finding.oracle_evaluation = None;
            finding.provenance.as_mut().unwrap().producer = FindingProducer::ExplicitRun;
        }
        let serialized = serde_json::to_value(&legacy).unwrap();
        assert!(serialized[0].get("oracle_evaluation").is_none());
        let legacy: Vec<Finding> = serde_json::from_value(serialized).unwrap();
        assert_eq!(
            run(Stage::Verify, &legacy).receipt.status,
            StageStatus::Complete
        );
    }
}
