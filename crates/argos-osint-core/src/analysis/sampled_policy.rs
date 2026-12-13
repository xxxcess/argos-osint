//! Independent Deep Sets weights for incomplete joint samples. V1 weights
//! trained on exhaustive observations never score these inputs.
use anyhow::ensure;
use anyhow::Result;
use fleetworks_contracts::analysis::Lens;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;

use super::CandidateSet;
use super::Dense;
use super::MAX_ARTIFACT_BYTES;
use super::WIDTH;

pub(crate) const SAMPLE_ROWS: usize = 256;
const CONTEXT: usize = 5;
const INPUT: usize = 2 * WIDTH + CONTEXT + 2;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Observation {
    pub fields: CandidateSet,
    /// Sample fraction, joint usability, field sketch overflow fraction,
    /// strongest sampled pair recurrence and recent week balance.
    pub context: [f32; CONTEXT],
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    observation: Observation,
    logit: f32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Weights {
    schema: String,
    sample_rows: usize,
    fixtures_sha256: String,
    training_cases: usize,
    held_out_cases: usize,
    useful: [usize; 2],
    unsupported: usize,
    threshold: f32,
    columns: Dense,
    pairs: Dense,
    hidden: Dense,
    scorer: Dense,
    probes: Vec<Probe>,
}

#[derive(Debug)]
pub(crate) struct Model {
    weights: Weights,
    pub(super) identity: String,
}

impl Model {
    pub(crate) fn load(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_ARTIFACT_BYTES,
            "sampled policy too large"
        );
        let weights: Weights = serde_json::from_slice(bytes)?;
        ensure!(
            weights.schema == "profile-bottom-k-v1"
                && weights.sample_rows == SAMPLE_ROWS
                && weights.columns.valid(super::COLUMN_WIDTH, WIDTH)
                && weights.pairs.valid(super::PAIR_WIDTH, WIDTH)
                && weights.hidden.valid(INPUT, WIDTH)
                && weights.scorer.valid(WIDTH, 1)
                && weights.fixtures_sha256.len() == 64
                && weights
                    .fixtures_sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit())
                && weights.training_cases >= 2_000
                && weights.held_out_cases >= 400
                && weights
                    .useful
                    .iter()
                    .all(|n| (1..=weights.held_out_cases).contains(n))
                && weights.useful[0] <= weights.held_out_cases - weights.useful[1]
                && weights.unsupported == 0
                && (0.0..=20.0).contains(&weights.threshold)
                && (2..=16).contains(&weights.probes.len()),
            "incompatible or unqualified sampled policy"
        );
        let model = Self {
            identity: format!("deep-sets-sample-v1:{:x}", Sha256::digest(bytes)),
            weights,
        };
        for probe in &model.weights.probes {
            ensure!(
                model
                    .score(&probe.observation)
                    .is_some_and(|score| (score - probe.logit).abs() <= 0.0002),
                "sampled policy inference mismatch"
            );
        }
        Ok(model)
    }

    pub(crate) fn replay_matches(
        &self,
        cases: usize,
        useful: [usize; 2],
        unsupported: usize,
    ) -> bool {
        self.weights.held_out_cases == cases
            && self.weights.useful == useful
            && self.weights.unsupported == unsupported
    }

    fn score(&self, observation: &Observation) -> Option<f32> {
        let fields = &observation.fields;
        if !fields.valid()
            || !fields.eligible
            || fields.pairs.is_empty()
            || !observation.context.iter().all(|x| (0.0..=1.0).contains(x))
            || !(0.0 < observation.context[0] && observation.context[0] < 1.0)
        {
            return None;
        }
        let mut input = [0.0; INPUT];
        let weights = &self.weights;
        input[..WIDTH].copy_from_slice(&weights.columns.pooled(&fields.columns));
        input[WIDTH..2 * WIDTH].copy_from_slice(&weights.pairs.pooled(&fields.pairs));
        input[2 * WIDTH..INPUT - 2].copy_from_slice(&observation.context);
        match fields.lens {
            Lens::ChangeInvestigation => input[INPUT - 2] = 1.0,
            Lens::EntityLinkReview => input[INPUT - 1] = 1.0,
            _ => return None,
        }
        let hidden: [f32; WIDTH] =
            std::array::from_fn(|i| weights.hidden.output(&input, i).max(0.0));
        Some(weights.scorer.output(&hidden, 0))
    }

    pub(crate) fn rank(&self, observation: &Observation) -> Option<f32> {
        self.score(observation)
            .filter(|v| *v > self.weights.threshold)
    }
}
