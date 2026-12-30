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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<[f32; 8]>,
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
    distilled_from: Option<String>,
    schema: String,
    sample_rows: usize,
    fixtures_sha256: String,
    training_cases: usize,
    held_out_cases: usize,
    useful: [usize; 2],
    unsupported: usize,
    threshold: f32,
    #[serde(default)]
    link_threshold: Option<f32>,
    #[serde(default)]
    available: Option<usize>,
    columns: Dense,
    pairs: Dense,
    hidden: Dense,
    scorer: Dense,
    probes: Vec<Probe>,
}

#[derive(Debug)]
pub(crate) struct Model {
    weights: Weights,
    identity: String,
    digest: String,
}

impl Model {
    pub(crate) fn artifact_identity(&self) -> &str {
        &self.identity
    }

    pub(crate) fn artifact_digest(&self) -> &str {
        &self.digest
    }

    pub(crate) fn load(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_ARTIFACT_BYTES,
            "sampled policy too large"
        );
        let weights: Weights = serde_json::from_slice(bytes)?;
        let v2 = weights.schema == "profile-bottom-k-v2";
        let width = match weights.distilled_from.as_deref() {
            None => WIDTH,
            Some(super::SAMPLED_TEACHER) if !v2 => 4,
            Some(_) => anyhow::bail!("unknown sampled student lineage"),
        };
        ensure!(
            (weights.schema == "profile-bottom-k-v1" || v2)
                && v2 == weights.link_threshold.is_some()
                && v2 == weights.available.is_some()
                && (!v2
                    || (weights.training_cases == 80_000
                        && weights.threshold >= 1.0
                        && weights
                            .link_threshold
                            .is_some_and(|v| (1.0..=20.0).contains(&v))
                        && weights.available.is_some_and(|available| {
                            let total = weights.useful[0].saturating_add(weights.useful[1]);
                            total <= available && available <= 10_000 && total * 10 >= 7 * available
                        })
                        && weights.held_out_cases == 10_000
                        && weights.useful.iter().all(|n| *n >= 10)
                        && weights.probes.len() == 4))
                && weights.sample_rows == SAMPLE_ROWS
                && weights.columns.valid(super::COLUMN_WIDTH, WIDTH)
                && weights.pairs.valid(super::PAIR_WIDTH, WIDTH)
                && weights
                    .hidden
                    .valid(if v2 { INPUT + 8 } else { INPUT }, width)
                && weights.scorer.valid(width, 1)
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
        let digest = format!("{:x}", Sha256::digest(bytes));
        let model = Self {
            identity: format!("deep-sets-sample-v{}:{digest}", if v2 { 2 } else { 1 }),
            digest,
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

    pub(crate) fn uses_evidence(&self) -> bool {
        self.weights.schema == "profile-bottom-k-v2"
    }

    pub(crate) fn score(&self, observation: &Observation) -> Option<f32> {
        self.rank_score(observation, false).map(|(score, _)| score)
    }

    pub(crate) fn rank_score(
        &self,
        observation: &Observation,
        distilled: bool,
    ) -> Option<(f32, bool)> {
        let fields = &observation.fields;
        if !fields.valid()
            || !fields.eligible
            || fields.pairs.is_empty()
            || !observation.context.iter().all(|x| (0.0..=1.0).contains(x))
            || observation.context[0] <= 0.0
            || observation.context[0] >= 1.0
        {
            return None;
        }
        let mut input = [0.0; INPUT + 8];
        if self.uses_evidence() {
            let extra = observation.evidence?;
            if !extra.iter().all(|x| (0.0..=1.0).contains(x)) {
                return None;
            }
            input[INPUT..].copy_from_slice(&extra);
        }
        let weights = &self.weights;
        input[..WIDTH].copy_from_slice(&weights.columns.pooled(&fields.columns));
        input[WIDTH..2 * WIDTH].copy_from_slice(&weights.pairs.pooled(&fields.pairs));
        input[2 * WIDTH..INPUT - 2].copy_from_slice(&observation.context);
        match fields.lens {
            Lens::ChangeInvestigation => input[INPUT - 2] = 1.0,
            Lens::EntityLinkReview => input[INPUT - 1] = 1.0,
            _ => return None,
        }
        let mask = if distilled {
            super::student_mask(&self.digest)
        } else {
            None
        };
        let result = super::selective_head(
            &input,
            &weights.hidden,
            &weights.scorer,
            mask,
            self.cutoff(fields.lens),
        );
        result.0.is_finite().then_some(result)
    }

    pub(crate) fn cutoff(&self, lens: Lens) -> f32 {
        if lens == Lens::EntityLinkReview {
            self.weights
                .link_threshold
                .unwrap_or(self.weights.threshold)
        } else {
            self.weights.threshold
        }
    }

    pub(crate) fn rank(&self, observation: &Observation) -> Option<f32> {
        self.score(observation)
            .filter(|v| *v > self.cutoff(observation.fields.lens))
    }
}

#[cfg(test)]
mod distilled_tests {
    use super::*;

    #[test]
    fn compact_sampled_matches_teacher_probes() {
        let teacher = Model::load(include_bytes!(
            "../../../../services/api-host/models/analysis-sampled.json"
        ))
        .unwrap();
        let student = Model::load(include_bytes!(
            "../../../../services/api-host/models/students/analysis-sampled.json"
        ))
        .unwrap();
        assert_eq!(
            student.weights.distilled_from.as_ref(),
            Some(&teacher.digest)
        );
        assert_eq!(student.weights.hidden.bias.len(), 4);
        for probe in &teacher.weights.probes {
            let input = &probe.observation;
            assert_eq!(
                student.rank_score(input, true),
                teacher.rank_score(input, false)
            );
        }
    }

    #[test]
    fn sampled_student_preserves_cutoff_and_falls_back_exactly() {
        let model = Model::load(include_bytes!(
            "../../../../services/api-host/models/analysis-sampled.json"
        ))
        .unwrap();
        assert!(super::super::student_mask(&model.digest).is_some());
        for probe in &model.weights.probes {
            let input = &probe.observation;
            let exact = model.score(input).unwrap();
            let (result, bounded) = model.rank_score(input, true).unwrap();
            if bounded {
                assert!(exact <= result && result <= model.cutoff(input.fields.lens));
            } else {
                assert_eq!(exact.to_bits(), result.to_bits());
            }
        }
    }
}
