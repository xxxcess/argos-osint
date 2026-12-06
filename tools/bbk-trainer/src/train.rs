//! CPU FP32 policy distillation. Only the exported numerical weights ship to BBK.

use std::ops::Range;
use std::path::Path;

use anyhow::Result;
use ndarray::Array1;
use ndarray::Array2;
use ndarray::ArrayView1;
use ndarray::ArrayView2;
use ndarray::Axis;
use serde::Serialize;

use crate::bbk::policy::Policy;
use crate::bbk::policy::HIDDEN_1;
use crate::bbk::policy::HIDDEN_2;
use crate::bbk::policy::INPUTS;
use crate::bbk::policy::PARAMETERS;
use crate::dataset::DataReader;
use crate::dataset::Split;
use crate::matches::Random;

const W1: usize = HIDDEN_1 * INPUTS;
const B1: usize = W1 + HIDDEN_1;
const W2: usize = B1 + HIDDEN_2 * HIDDEN_1;
const B2: usize = W2 + HIDDEN_2;
const W3: usize = B2 + HIDDEN_2;
const LEARNING_RATE: f32 = 0.001;
const BETA1: f32 = 0.9;
const BETA2: f32 = 0.999;
const TEACHER_TEMPERATURE: f32 = 0.25;

#[derive(Default, Serialize)]
struct Epoch {
    decisions: u64,
    candidate_rows: u64,
    mean_ranking_loss: f64,
    top_route_accuracy_including_ties: f64,
}

#[derive(Serialize)]
pub(crate) struct Receipt {
    epochs: Vec<Epoch>,
    held_out: Option<Epoch>,
    sha256: String,
    parameter_count: usize,
    optimizer: &'static str,
    teacher_temperature: f32,
    target_batch_rows: usize,
}

struct Batch {
    inputs: Array2<f32>,
    teacher: Vec<f32>,
    groups: Vec<Range<usize>>,
}

fn next_batch(data: &mut DataReader, target_rows: usize) -> Result<Option<Batch>> {
    let mut features = Vec::with_capacity(target_rows * INPUTS);
    let mut teacher = Vec::with_capacity(target_rows);
    let mut groups = Vec::new();
    while teacher.len() < target_rows {
        let Some(group) = data.next_group()? else {
            break;
        };
        let start = teacher.len();
        teacher.extend(group.scores);
        features.extend(group.features);
        groups.push(start..teacher.len());
    }
    if groups.is_empty() {
        return Ok(None);
    }
    let inputs = Array2::from_shape_vec((teacher.len(), INPUTS), features)?;
    Ok(Some(Batch {
        inputs,
        teacher,
        groups,
    }))
}

struct Network {
    parameters: Vec<f32>,
}

struct Forward {
    first: Array2<f32>,
    second: Array2<f32>,
    logits: Array1<f32>,
}

impl Network {
    fn new(checkpoint: Option<&Policy>, seed: u64) -> Self {
        if let Some(checkpoint) = checkpoint {
            return Self {
                parameters: checkpoint.parameters().to_vec(),
            };
        }
        let mut random = Random(seed);
        let mut parameters = vec![0.0; PARAMETERS];
        for (range, fan_in) in [(0..W1, INPUTS), (B1..W2, HIDDEN_1), (B2..W3, HIDDEN_2)] {
            let bound = (6.0 / fan_in as f32).sqrt();
            for weight in &mut parameters[range] {
                let ratio = (random.next() >> 40) as f32 / (1_u32 << 24) as f32;
                *weight = (2.0 * ratio - 1.0) * bound;
            }
        }
        Self { parameters }
    }

    fn first_weights(&self) -> ArrayView2<'_, f32> {
        ArrayView2::from_shape((HIDDEN_1, INPUTS), &self.parameters[..W1])
            .expect("first layer shape")
    }

    fn second_weights(&self) -> ArrayView2<'_, f32> {
        ArrayView2::from_shape((HIDDEN_2, HIDDEN_1), &self.parameters[B1..W2])
            .expect("second layer shape")
    }

    fn forward(&self, input: &Array2<f32>) -> Forward {
        let mut first = input.dot(&self.first_weights().t());
        first += &ArrayView1::from(&self.parameters[W1..B1]);
        first.mapv_inplace(|value| value.max(0.0));
        let mut second = first.dot(&self.second_weights().t());
        second += &ArrayView1::from(&self.parameters[W2..B2]);
        second.mapv_inplace(|value| value.max(0.0));
        let output_weights = ArrayView1::from(&self.parameters[B2..W3]);
        let logits = second.dot(&output_weights) + self.parameters[W3];
        Forward {
            first,
            second,
            logits,
        }
    }

    fn gradients(&self, inputs: &Array2<f32>, forward: &Forward, logits: &Array1<f32>) -> Vec<f32> {
        let output_weights = ArrayView1::from(&self.parameters[B2..W3]);
        let mut second = logits
            .view()
            .insert_axis(Axis(1))
            .dot(&output_weights.insert_axis(Axis(0)));
        second.zip_mut_with(&forward.second, |grad, &value| {
            if value <= 0.0 {
                *grad = 0.0;
            }
        });
        let mut first = second.dot(&self.second_weights());
        first.zip_mut_with(&forward.first, |grad, &value| {
            if value <= 0.0 {
                *grad = 0.0;
            }
        });
        let mut gradients = Vec::with_capacity(PARAMETERS);
        gradients.extend(first.t().dot(inputs).iter().copied());
        gradients.extend(first.sum_axis(Axis(0)));
        gradients.extend(second.t().dot(&forward.first).iter().copied());
        gradients.extend(second.sum_axis(Axis(0)));
        gradients.extend(forward.second.t().dot(logits));
        gradients.push(logits.sum());
        gradients
    }
}

struct Adam {
    first: Vec<f32>,
    second: Vec<f32>,
    beta1_power: f32,
    beta2_power: f32,
}

impl Adam {
    fn new() -> Self {
        Self {
            first: vec![0.0; PARAMETERS],
            second: vec![0.0; PARAMETERS],
            beta1_power: 1.0,
            beta2_power: 1.0,
        }
    }

    fn step(&mut self, parameters: &mut [f32], gradients: &[f32]) -> Result<()> {
        self.beta1_power *= BETA1;
        self.beta2_power *= BETA2;
        let first_correction = 1.0 - self.beta1_power;
        let second_correction = 1.0 - self.beta2_power;
        for (((parameter, first), second), &gradient) in parameters
            .iter_mut()
            .zip(&mut self.first)
            .zip(&mut self.second)
            .zip(gradients)
        {
            anyhow::ensure!(gradient.is_finite(), "non-finite training gradient");
            *first = BETA1 * *first + (1.0 - BETA1) * gradient;
            *second = BETA2 * *second + (1.0 - BETA2) * gradient * gradient;
            let update =
                (*first / first_correction) / ((*second / second_correction).sqrt() + 1e-8);
            *parameter -= LEARNING_RATE * update;
        }
        Ok(())
    }
}

struct BatchResult {
    gradients: Array1<f32>,
    loss: f64,
    top_matches: u64,
}

fn listwise(teacher: &[f32], logits: &Array1<f32>, groups: &[Range<usize>]) -> BatchResult {
    let mut gradients = Array1::zeros(logits.len());
    let mut loss = 0.0;
    let mut top_matches = 0;
    for range in groups {
        let maximum_teacher = teacher[range.clone()]
            .iter()
            .copied()
            .reduce(f32::max)
            .expect("group has routes");
        let best = range
            .clone()
            .max_by(|&a, &b| logits[a].total_cmp(&logits[b]).then_with(|| b.cmp(&a)))
            .expect("group has routes");
        top_matches += u64::from(teacher[best] == maximum_teacher);
        let maximum_logit = logits[best];
        let logit_sum = range
            .clone()
            .map(|row| (logits[row] - maximum_logit).exp())
            .sum::<f32>();
        let teacher_sum = range
            .clone()
            .map(|row| ((teacher[row] - maximum_teacher) / TEACHER_TEMPERATURE).exp())
            .sum::<f32>();
        for row in range.clone() {
            let target =
                ((teacher[row] - maximum_teacher) / TEACHER_TEMPERATURE).exp() / teacher_sum;
            let log_model = logits[row] - maximum_logit - logit_sum.ln();
            loss -= f64::from(target) * f64::from(log_model);
            gradients[row] = (log_model.exp() - target) / groups.len() as f32;
        }
    }
    BatchResult {
        gradients,
        loss,
        top_matches,
    }
}

fn epoch(
    data: &mut DataReader,
    network: &mut Network,
    mut adam: Option<&mut Adam>,
    target_rows: usize,
) -> Result<Epoch> {
    let mut metrics = Epoch::default();
    let mut top_matches = 0;
    while let Some(batch) = next_batch(data, target_rows)? {
        let forward = network.forward(&batch.inputs);
        let result = listwise(&batch.teacher, &forward.logits, &batch.groups);
        anyhow::ensure!(result.loss.is_finite(), "non-finite ranking loss");
        if let Some(adam) = adam.as_deref_mut() {
            let gradients = network.gradients(&batch.inputs, &forward, &result.gradients);
            adam.step(&mut network.parameters, &gradients)?;
        }
        metrics.candidate_rows += batch.teacher.len() as u64;
        metrics.decisions += batch.groups.len() as u64;
        metrics.mean_ranking_loss += result.loss;
        top_matches += result.top_matches;
    }
    anyhow::ensure!(metrics.decisions > 0, "dataset contains no decisions");
    metrics.mean_ranking_loss /= metrics.decisions as f64;
    metrics.top_route_accuracy_including_ties = top_matches as f64 / metrics.decisions as f64;
    Ok(metrics)
}

pub(crate) fn train(
    path: &Path,
    held_out: Option<&Path>,
    checkpoint: Option<&Policy>,
    epochs: u8,
    batch_size: usize,
    seed: u64,
) -> Result<(Policy, Receipt)> {
    let mut adam = Adam::new();
    let mut network = Network::new(checkpoint, seed);
    let mut reports = Vec::with_capacity(usize::from(epochs));
    for _ in 0..epochs {
        let mut data = DataReader::open(path, Split::Train)?;
        reports.push(epoch(&mut data, &mut network, Some(&mut adam), batch_size)?);
    }
    let held_out = held_out
        .map(|path| {
            let mut data = DataReader::open(path, Split::HeldOut)?;
            epoch(&mut data, &mut network, None, batch_size)
        })
        .transpose()?;
    let policy = Policy::from_parameters(&network.parameters)
        .map_err(|error| anyhow::anyhow!("export model: {error:?}"))?;
    let receipt = Receipt {
        epochs: reports,
        held_out,
        sha256: crate::report::checksum(&policy),
        parameter_count: PARAMETERS,
        optimizer: "Adam",
        teacher_temperature: TEACHER_TEMPERATURE,
        target_batch_rows: batch_size,
    };
    Ok((policy, receipt))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adam_reduces_ranking_loss_and_the_native_export_preserves_order() {
        let mut inputs = Array2::zeros((4, INPUTS));
        inputs[[0, 1]] = 1.0;
        inputs[[1, 0]] = 1.0;
        inputs[[2, 0]] = 1.0;
        inputs[[3, 2]] = 1.0;
        let teacher = [1.0, -1.0, -1.0, 1.0];
        let groups = [0..2, 2..4];
        let mut net = Network::new(None, 7);
        let start = listwise(&teacher, &net.forward(&inputs).logits, &groups).loss;
        let mut adam = Adam::new();
        for _ in 0..35 {
            let forward = net.forward(&inputs);
            let result = listwise(&teacher, &forward.logits, &groups);
            let gradients = net.gradients(&inputs, &forward, &result.gradients);
            adam.step(&mut net.parameters, &gradients).unwrap();
        }
        let end = listwise(&teacher, &net.forward(&inputs).logits, &groups).loss;
        assert!(
            end < start,
            "Adam must reduce grouped ranking loss: {start} → {end}"
        );
        let policy = Policy::from_parameters(&net.parameters).unwrap();
        let first = inputs.row(0).to_vec().try_into().unwrap();
        let second = inputs.row(1).to_vec().try_into().unwrap();
        assert!(policy.score(&first) > policy.score(&second));
    }
}
