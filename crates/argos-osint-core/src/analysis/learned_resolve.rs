//! Bounded self-supervised compatibility over locally observed categorical fields.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::Verification;
use sha2::Digest;
use sha2::Sha256;

use super::cell;
use super::number;
use super::preview;
use super::table;
use super::Finding;
use super::Source;
use super::EVIDENCE_LIMIT;

const VERSION: &str = "resolve-nn-v1";
const MAX_ROWS: usize = 512;
const MAX_FIELDS: usize = 8;
const MAX_LEVELS: usize = 16;
const MAX_CELL_BYTES: usize = 128;
const MIN_TRAIN: usize = 32;
const MIN_CHECK: usize = 16;
const MIN_SUPPORT: usize = 2;
const HIDDEN: usize = 8;
const EPOCHS: usize = 40;
const LEARNING_RATE: f64 = 0.12;
const ADMIT_SCORE: f64 = 0.65;

struct Field {
    index: usize,
    levels: Vec<String>,
    rows: Vec<Option<usize>>,
}

impl Field {
    fn encode(source: &Source<'_>, index: usize, order: &[usize], split: usize) -> Option<Self> {
        let values: Vec<_> = order
            .iter()
            .map(|&row| {
                cell(&source.rows[row], index)
                    .filter(|value| value.len() <= MAX_CELL_BYTES)
                    .map(str::to_lowercase)
            })
            .collect();
        let mut counts = BTreeMap::new();
        for value in values[..split].iter().flatten() {
            *counts.entry(value.as_str()).or_insert(0) += 1;
        }
        let mut frequent: Vec<_> = counts
            .into_iter()
            .filter(|&(_, count)| count >= MIN_SUPPORT)
            .collect();
        frequent.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let mut levels: Vec<_> = frequent
            .into_iter()
            .take(MAX_LEVELS)
            .map(|(value, _)| value.to_owned())
            .collect();
        if levels.len() < 2 {
            return None;
        }
        levels.sort_unstable();
        let rows = values
            .iter()
            .map(|value| levels.binary_search(value.as_ref()?).ok())
            .collect();
        Some(Self {
            index,
            levels,
            rows,
        })
    }
}

#[derive(Clone, Copy)]
struct Values {
    left: usize,
    right: usize,
}

impl Values {
    fn key(self) -> usize {
        self.left * MAX_LEVELS + self.right
    }
}

#[derive(Clone, Copy)]
struct Observation {
    row: usize,
    values: Values,
}

type Support = [usize; MAX_LEVELS * MAX_LEVELS];

fn support(rows: &[Observation]) -> Support {
    let mut counts = [0; MAX_LEVELS * MAX_LEVELS];
    for row in rows {
        counts[row.values.key()] += 1;
    }
    counts
}

fn contrasts(
    rows: &[Observation],
    training: &Support,
    observed: &Support,
) -> Vec<(Values, Values)> {
    let mut paired = vec![false; rows.len()];
    let mut examples = Vec::new();
    for (index, first) in rows.iter().enumerate() {
        if paired[index] {
            continue;
        }
        // Swapping both rows preserves the field marginals exactly. A model
        // must learn the joint distribution to distinguish these controls.
        for (other_index, second) in rows.iter().enumerate().skip(index + 1) {
            if paired[other_index] {
                continue;
            }
            let forward = Values {
                left: first.values.left,
                right: second.values.right,
            };
            let reverse = Values {
                left: second.values.left,
                right: first.values.right,
            };
            if [forward, reverse]
                .iter()
                .all(|pair| training[pair.key()] == 0 && observed[pair.key()] == 0)
            {
                examples.push((first.values, forward));
                examples.push((second.values, reverse));
                paired[index] = true;
                paired[other_index] = true;
                break;
            }
        }
    }
    examples
}

struct Network {
    left: Vec<[f64; HIDDEN]>,
    right: Vec<[f64; HIDDEN]>,
    hidden_bias: [f64; HIDDEN],
    output: [f64; HIDDEN],
    output_bias: f64,
}

fn activation(value: f64) -> f64 {
    value / (1.0 + value.abs())
}

fn slope(value: f64) -> f64 {
    let scale = 1.0 + value.abs();
    1.0 / (scale * scale)
}

impl Network {
    fn fit(left_levels: usize, right_levels: usize, examples: &[(Values, Values)]) -> Self {
        let mut seed = 0x7df5_5127_aa7c_014b_u64;
        let mut weights = || {
            std::array::from_fn(|_| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                ((seed >> 32) as f64 / u32::MAX as f64 - 0.5) * 0.8
            })
        };
        let mut network = Self {
            left: (0..left_levels).map(|_| weights()).collect(),
            right: (0..right_levels).map(|_| weights()).collect(),
            hidden_bias: [0.0; HIDDEN],
            output: weights(),
            output_bias: 0.0,
        };
        for epoch in 0..EPOCHS {
            for index in 0..examples.len() {
                let (positive, negative) = examples[(index + epoch) % examples.len()];
                network.update(positive, 1.0);
                network.update(negative, -1.0);
            }
        }
        network
    }

    fn forward(&self, pair: Values) -> ([f64; HIDDEN], f64) {
        let hidden = std::array::from_fn(|unit| {
            self.left[pair.left][unit] + self.right[pair.right][unit] + self.hidden_bias[unit]
        });
        let output = self.output_bias
            + hidden
                .iter()
                .zip(self.output)
                .map(|(&value, weight)| activation(value) * weight)
                .sum::<f64>();
        (hidden, output)
    }

    fn update(&mut self, pair: Values, target: f64) {
        let (hidden, output) = self.forward(pair);
        let step = LEARNING_RATE * (activation(output) - target) * slope(output);
        for (unit, value) in hidden.into_iter().enumerate() {
            let hidden_step = step * self.output[unit] * slope(value);
            self.output[unit] -= step * activation(value);
            self.hidden_bias[unit] -= hidden_step;
            self.left[pair.left][unit] -= hidden_step;
            self.right[pair.right][unit] -= hidden_step;
        }
        self.output_bias -= step;
    }

    fn score(&self, pair: Values) -> f64 {
        (activation(self.forward(pair).1) + 1.0) / 2.0
    }

    fn fingerprint(&self, left: &Field, right: &Field) -> String {
        let mut hash = Sha256::new();
        hash.update(VERSION.as_bytes());
        for field in [left, right] {
            hash.update((field.index as u64).to_le_bytes());
            hash.update((field.levels.len() as u64).to_le_bytes());
            for level in &field.levels {
                hash.update((level.len() as u64).to_le_bytes());
                hash.update(level.as_bytes());
            }
        }
        for weight in self
            .left
            .iter()
            .flatten()
            .chain(self.right.iter().flatten())
            .chain(&self.hidden_bias)
            .chain(&self.output)
            .chain([&self.output_bias])
        {
            hash.update(weight.to_bits().to_le_bytes());
        }
        format!("{:x}", hash.finalize())
    }
}

struct Candidate {
    first: usize,
    second: usize,
    score: f64,
    support: [usize; 2],
    same_fields: usize,
}

struct Check {
    examples: usize,
    observed_pass: usize,
    swapped_pass: usize,
}

impl Check {
    fn test(network: &Network, examples: &[(Values, Values)]) -> Option<Self> {
        let cases = examples.len();
        if cases < MIN_CHECK {
            return None;
        }
        let mut observed_pass = 0;
        let mut swapped_pass = 0;
        for &(observed, swapped) in examples {
            observed_pass += usize::from(network.score(observed) >= ADMIT_SCORE);
            swapped_pass += usize::from(network.score(swapped) < 0.5);
        }
        (observed_pass * 5 >= cases * 4 && swapped_pass * 5 >= cases * 4).then_some(Self {
            examples: cases,
            observed_pass,
            swapped_pass,
        })
    }

    fn strength(&self) -> f64 {
        self.observed_pass.min(self.swapped_pass) as f64 / self.examples as f64
    }
}

struct Fit<'a> {
    left: &'a Field,
    right: &'a Field,
    network: Network,
    check: Check,
    train_examples: usize,
    held_out_rows: usize,
    candidates: Vec<Candidate>,
}

fn fit<'a>(left: &'a Field, right: &'a Field, order: &[usize], split: usize) -> Option<Fit<'a>> {
    let observations: Vec<_> = left
        .rows
        .iter()
        .zip(&right.rows)
        .enumerate()
        .filter_map(|(index, (&left, &right))| {
            Some((
                index,
                Observation {
                    row: order[index],
                    values: Values {
                        left: left?,
                        right: right?,
                    },
                },
            ))
        })
        .collect();
    let (train, check): (Vec<_>, Vec<_>) = observations
        .into_iter()
        .partition(|&(index, _)| index < split);
    if (train.len() + check.len()) * 4 < order.len() * 3 {
        return None;
    }
    let train: Vec<_> = train.into_iter().map(|(_, row)| row).collect();
    let check: Vec<_> = check.into_iter().map(|(_, row)| row).collect();
    let training_support = support(&train);
    let train_examples = contrasts(&train, &training_support, &training_support);
    if train_examples.len() < MIN_TRAIN || train_examples.len() * 4 < train.len() * 3 {
        return None;
    }
    let check_examples = contrasts(&check, &training_support, &support(&check));
    if check_examples.len() * 4 < check.len() * 3 {
        return None;
    }
    let network = Network::fit(left.levels.len(), right.levels.len(), &train_examples);
    let metrics = Check::test(&network, &check_examples)?;
    let mut candidates = Vec::new();
    for (index, first) in check.iter().enumerate() {
        for second in &check[index + 1..] {
            let same_fields = usize::from(first.values.left == second.values.left)
                + usize::from(first.values.right == second.values.right);
            if same_fields == 2 {
                continue;
            }
            let forward = Values {
                left: first.values.left,
                right: second.values.right,
            };
            let reverse = Values {
                left: second.values.left,
                right: first.values.right,
            };
            let support = [
                training_support[forward.key()],
                training_support[reverse.key()],
            ];
            if support.iter().any(|&count| count < MIN_SUPPORT) {
                continue;
            }
            let score = network.score(forward).min(network.score(reverse));
            if score >= ADMIT_SCORE {
                candidates.push(Candidate {
                    first: first.row.min(second.row),
                    second: first.row.max(second.row),
                    score,
                    support: if first.row < second.row {
                        support
                    } else {
                        [support[1], support[0]]
                    },
                    same_fields,
                });
            }
        }
    }
    candidates.sort_unstable_by(|a, b| {
        a.same_fields
            .cmp(&b.same_fields)
            .then_with(|| b.score.total_cmp(&a.score))
            .then_with(|| (a.first, a.second).cmp(&(b.first, b.second)))
    });
    candidates.truncate(EVIDENCE_LIMIT / 2);
    (!candidates.is_empty()).then_some(Fit {
        left,
        right,
        network,
        check: metrics,
        train_examples: train_examples.len(),
        held_out_rows: check.len(),
        candidates,
    })
}

/// Fit and check a small categorical model on the pinned local window.
pub(super) fn analyze(source: &Source<'_>) -> Option<Finding> {
    let rows = source.rows.len().min(MAX_ROWS);
    if rows < MIN_CHECK * 4 {
        return None;
    }
    let mut row_ids = BTreeSet::new();
    if source
        .rows
        .iter()
        .any(|row| row.id.trim().is_empty() || !row_ids.insert(row.id.as_str()))
    {
        return None;
    }
    let mut order: Vec<_> = (0..rows).collect();
    order.sort_by_cached_key(|&index| {
        let mut hash = Sha256::new();
        hash.update(VERSION.as_bytes());
        hash.update(source.rows[index].id.as_bytes());
        <[u8; 32]>::from(hash.finalize())
    });
    let split = rows * 3 / 4;
    let fields: Vec<_> = source
        .fields
        .iter()
        .take(MAX_FIELDS)
        .filter_map(|&index| Field::encode(source, index, &order, split))
        .collect();
    let mut best: Option<Fit<'_>> = None;
    for (index, left) in fields.iter().enumerate() {
        for right in &fields[index + 1..] {
            if let Some(model) = fit(left, right, &order, split) {
                if best
                    .as_ref()
                    .is_none_or(|current| model.check.strength() > current.check.strength())
                {
                    best = Some(model);
                }
            }
        }
    }
    let best = best?;
    let left = preview(&source.dataset.fields[best.left.index]);
    let right = preview(&source.dataset.fields[best.right.index]);
    let method = format!(
        "{VERSION}:{}",
        best.network.fingerprint(best.left, best.right)
    );
    let mut finding = source.finding(
        "Learned relationship candidates",
        format!(
            "A local neural model learned how {left} and {right} occur together. It fit {} observed and swapped examples of each kind, then accepted {}/{} observed combinations and rejected {}/{} swaps on different rows. Review {} candidate pairs in the source.",
            best.train_examples, best.check.observed_pass, best.check.examples,
            best.check.swapped_pass, best.check.examples, best.candidates.len(),
        ),
        &method,
        Verification::Inferred,
    );
    let mut evidence = BTreeSet::new();
    let mut marks = Vec::new();
    let mut table_rows = Vec::new();
    for (index, candidate) in best.candidates.iter().enumerate() {
        let first = &source.rows[candidate.first].id;
        let second = &source.rows[candidate.second].id;
        evidence.insert(first.clone());
        evidence.insert(second.clone());
        if let Some(mut mark) = super::model_mark(
            format!("{} ↔ {}", preview(first), preview(second)),
            candidate.score,
        ) {
            mark.table_row = Some(index);
            mark.evidence = vec![first.clone(), second.clone()];
            marks.push(mark);
        }
        table_rows.push(vec![
            preview(first),
            preview(second),
            number(candidate.score),
            candidate.support[0].to_string(),
            candidate.support[1].to_string(),
        ]);
    }
    finding.evidence = evidence.into_iter().collect();
    finding.denominator = Some(best.held_out_rows as u64);
    finding.data = table(
        &[
            "First row",
            "Second row",
            "Compatibility",
            "First-to-second fit rows",
            "Second-to-first fit rows",
        ],
        table_rows,
    );
    finding.chart = Some(ChartData::new(
        ChartKind::Dots,
        "Learned compatibility",
        marks,
    ));
    finding.limitations.push(format!(
        "Fit and checked within the first {rows} rows and up to {MAX_FIELDS} selected fields. Text was trimmed and lowercased. Missing, oversized and infrequent values were omitted. Candidate rows came from {} held-out rows with both supported values.",
        best.held_out_rows,
    ));
    finding.limitations.push(format!(
        "Each cross combination had at least {MIN_SUPPORT} observed fit rows. First-to-second uses {left} from the first row with {right} from the second; second-to-first reverses the rows.",
    ));
    finding.limitations.push("Swaps are synthetic controls used to select a field pair. The shortlist favors pairs with fewer identical field values, then higher compatibility. These scores support manual review and do not establish identity, causation or a real-world link.".to_owned());
    Some(finding)
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::AnalysisRow;
    use fleetworks_contracts::analysis::AnalysisScope;
    use fleetworks_contracts::analysis::DatasetKey;
    use fleetworks_contracts::analysis::DatasetRef;
    use fleetworks_contracts::analysis::FindingData;

    use super::*;

    const RELATED: [(usize, usize); 8] = [
        (0, 0),
        (0, 2),
        (1, 1),
        (1, 3),
        (2, 0),
        (2, 2),
        (3, 1),
        (3, 3),
    ];

    fn fixture(pairs: &[(usize, usize)]) -> (DatasetRef, AnalysisScope, Vec<AnalysisRow>) {
        let key = DatasetKey::Csv {
            id: "resolve-local".to_owned(),
        };
        let dataset = DatasetRef::new(
            key.clone(),
            "Synthetic values".to_owned(),
            "pinned".to_owned(),
            vec!["One".to_owned(), "Two".to_owned()],
        );
        let scope = AnalysisScope::new(key, dataset.revision.clone());
        let rows = (0..192)
            .map(|index| {
                let (left, right) = pairs[index % pairs.len()];
                AnalysisRow::new(
                    format!("csv/{index}"),
                    vec![Some(format!("r{left}")), Some(format!("s{right}"))],
                )
            })
            .collect();
        (dataset, scope, rows)
    }

    #[test]
    fn discovers_supported_cross_field_candidates_and_replays_the_fit() {
        let (dataset, scope, rows) = fixture(&RELATED);
        let source = Source {
            scope: &scope,
            dataset: &dataset,
            rows: &rows,
            total_rows: Some(rows.len() as u64),
            fields: vec![0, 1],
        };
        let learned =
            analyze(&source).expect("the local data supports two distinct compatibility groups");
        assert_eq!(analyze(&source).as_ref(), Some(&learned));
        assert_eq!(learned.verification, Verification::Inferred);
        let digest = learned.method.strip_prefix("resolve-nn-v1:").unwrap();
        assert_eq!(digest.len(), 64);
        assert!(digest
            .bytes()
            .all(|digit| digit.is_ascii_digit() || (b'a'..=b'f').contains(&digit)));
        let chart = learned.chart.as_ref().unwrap();
        assert!(!chart.marks.is_empty());
        for mark in &chart.marks {
            let [first, second] = mark.evidence.as_slice() else {
                panic!("each mark must cite its two records")
            };
            let first = rows.iter().find(|row| row.id == *first).unwrap();
            let second = rows.iter().find(|row| row.id == *second).unwrap();
            assert_ne!(first.values[0], second.values[0]);
            assert_ne!(first.values[1], second.values[1]);
        }
        let Some(FindingData::Table { rows, .. }) = learned.data else {
            panic!("expected clickable evidence rows")
        };
        assert_eq!(rows.len(), chart.marks.len());
        assert!(rows.iter().all(|row| row[3..]
            .iter()
            .all(|count| count.parse::<usize>().unwrap() >= MIN_SUPPORT)));
    }

    #[test]
    fn abstains_when_data_lacks_a_signal_or_cannot_be_cited() {
        fn source<'a>(
            dataset: &'a DatasetRef,
            scope: &'a AnalysisScope,
            rows: &'a [AnalysisRow],
        ) -> Source<'a> {
            Source {
                scope,
                dataset,
                rows,
                total_rows: None,
                fields: vec![0, 1],
            }
        }

        let fully_mixed: Vec<_> = (0..4).flat_map(|a| (0..4).map(move |b| (a, b))).collect();
        let (dataset, scope, mixed) = fixture(&fully_mixed);
        assert!(analyze(&source(&dataset, &scope, &mixed)).is_none());
        let (dataset, scope, mut related) = fixture(&RELATED);
        assert!(analyze(&source(&dataset, &scope, &related)).is_some());
        assert!(analyze(&source(&dataset, &scope, &related[..20])).is_none());
        related[1].id = related[0].id.clone();
        assert!(analyze(&source(&dataset, &scope, &related)).is_none());
    }
}
