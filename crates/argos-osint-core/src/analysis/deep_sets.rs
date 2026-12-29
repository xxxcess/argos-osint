//! CPU candidate ranking from observed profile sets and paired field evidence.

use std::collections::BTreeMap;

use anyhow::{ensure, Result};
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ModelActivation;
use fleetworks_contracts::analysis::ModelActivationStatus;
use fleetworks_contracts::analysis::ModelArtifactSource;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[path = "change_fallback.rs"]
mod change_fallback;
#[path = "sampled_policy.rs"]
pub mod sampled_policy;

pub const FEATURE_SCHEMA: &str = "dataset-profile-pairs-v1";
pub const MAX_ARTIFACT_BYTES: usize = 256 * 1024;
pub const SUPPORTED_LENSES: [Lens; 3] = [
    Lens::ChangeInvestigation,
    Lens::EntityLinkReview,
    Lens::ModelReadiness,
];

const WIDTH: usize = 16;
const COLUMN_WIDTH: usize = 12;
const PAIR_WIDTH: usize = 4;
const HEAD_WIDTH: usize = 2 * WIDTH + SUPPORTED_LENSES.len();
const MAX_FIELDS: usize = 64;
const MAX_PAIRS: usize = MAX_FIELDS * (MAX_FIELDS - 1) / 2;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateSet {
    pub lens: Lens,
    pub eligible: bool,
    pub columns: Vec<[f32; COLUMN_WIDTH]>,
    pub pairs: Vec<[f32; PAIR_WIDTH]>,
}

impl CandidateSet {
    fn valid(&self) -> bool {
        SUPPORTED_LENSES.contains(&self.lens)
            && (1..=MAX_FIELDS).contains(&self.columns.len())
            && self.pairs.len() <= MAX_PAIRS
            && self
                .columns
                .iter()
                .flatten()
                .chain(self.pairs.iter().flatten())
                .all(|value| (0.0..=1.0).contains(value))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Dense {
    weights: Vec<Vec<f32>>,
    bias: Vec<f32>,
}

impl Dense {
    fn valid(&self, input: usize, output: usize) -> bool {
        self.bias.len() == output
            && self.weights.len() == output
            && self.weights.iter().all(|row| row.len() == input)
            && self
                .bias
                .iter()
                .chain(self.weights.iter().flatten())
                .all(|value| value.abs() <= 64.0)
    }

    fn output(&self, input: &[f32], index: usize) -> f32 {
        self.weights[index]
            .iter()
            .zip(input)
            .map(|(weight, value)| weight * value)
            .sum::<f32>()
            + self.bias[index]
    }

    fn pooled<const D: usize>(&self, values: &[[f32; D]]) -> [f32; WIDTH] {
        let mut pooled = [0.0; WIDTH];
        if values.is_empty() {
            return pooled;
        }
        for value in values {
            for (index, result) in pooled.iter_mut().enumerate() {
                *result += self.output(value, index).max(0.0);
            }
        }
        pooled.map(|sum| sum / values.len() as f32)
    }
}

const COMPLETE_TEACHER: &str = "f88b80297b0d1fb41a40770449dc476325cd63319410a4d63668c96019d82c5c";

const SAMPLED_TEACHER: &str = "4ef2fcc386bc130a578033e278dd3d5b235c82f5cc2039cb92e8e98a4aa04a35";

// Sparse heads fitted by tools/dataset-scenarios/distill_studio.py. A changed
// checkpoint always uses the full scorer, including sampled v2.
fn student_mask(digest: &str) -> Option<u16> {
    match digest {
        COMPLETE_TEACHER => Some(0x75be),
        SAMPLED_TEACHER => Some(0xe07f),
        _ => None,
    }
}

pub(crate) fn distilled_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var_os("FLEETWORKS_DISTILLED_STUDIO").as_deref()
            == Some(std::ffi::OsStr::new("1"))
    })
}

// All omitted terms are nonpositive after ReLU. Summing in the teacher's
// original order keeps the bound monotone even under f32 rounding. Use it
// only to certify abstention. Every passing score must be exact.
fn selective_head(
    input: &[f32],
    hidden: &Dense,
    scorer: &Dense,
    mask: Option<u16>,
    cutoff: f32,
) -> (f32, bool) {
    let mut activations = [0.0; WIDTH];
    let evaluate = |i| hidden.output(input, i).max(0.0);
    // Bundled compact heads have no teacher tail. Evaluate only stored units.
    if hidden.bias.len() < WIDTH {
        let active = &mut activations[..hidden.bias.len()];
        for (i, value) in active.iter_mut().enumerate() {
            *value = evaluate(i);
        }
        return (scorer.output(active, 0), false);
    }
    if let Some(mask) = mask {
        for (i, value) in activations.iter_mut().enumerate() {
            if mask & (1 << i) != 0 || scorer.weights[0][i] >= 0.0 {
                *value = evaluate(i);
            }
        }
        let upper = scorer.output(&activations, 0);
        if upper.is_finite() && upper <= cutoff {
            return (upper, true);
        }
        for (i, value) in activations.iter_mut().enumerate() {
            if mask & (1 << i) == 0 && scorer.weights[0][i] < 0.0 {
                *value = evaluate(i);
            }
        }
    } else {
        activations = std::array::from_fn(evaluate);
    }
    (scorer.output(&activations, 0), false)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Qualification {
    held_out_cases: usize,
    supported_cases: usize,
    correct: usize,
    unsupported_launches: usize,
    useful_verified_choices: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Provenance {
    fixtures_sha256: String,
    #[serde(rename = "seed")]
    _seed: u64,
    training_cases: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ParityCase {
    candidate_sets: Vec<CandidateSet>,
    expected_logits: Vec<f32>,
    expected_choice: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    distilled_from: Option<String>,
    version: u16,
    feature_schema: String,
    lenses: [Lens; SUPPORTED_LENSES.len()],
    abstain_logit: f32,
    columns: Dense,
    pairs: Dense,
    hidden: Dense,
    scorer: Dense,
    provenance: Provenance,
    qualification: Qualification,
    parity_cases: Vec<ParityCase>,
}

/// Independently activated complete and sampled checkpoints.
#[derive(Debug)]
pub struct DeepSetsPolicy {
    complete: Option<CompleteModel>,
    complete_activation: ModelActivation,
    sampled: Option<sampled_policy::Model>,
    sampled_activation: ModelActivation,
}

impl DeepSetsPolicy {
    /// Validate a complete-profile checkpoint against its exported parity cases.
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let mut policy = Self::unavailable();
        let complete = CompleteModel::from_json(bytes)?;
        let mut activation = ModelActivation::new(ModelActivationStatus::Loaded);
        activation.requested = Some(complete.identity.clone());
        policy.complete = Some(complete);
        policy.record_complete_activation(activation);
        Ok(policy)
    }

    /// Build a policy slot without installed checkpoints.
    #[must_use]
    pub fn unavailable() -> Self {
        let mut activation = ModelActivation::new(ModelActivationStatus::Unavailable);
        activation.artifact_source = Some(ModelArtifactSource::Unavailable);
        Self {
            complete: None,
            complete_activation: activation.clone(),
            sampled: None,
            sampled_activation: activation,
        }
    }

    /// Exact complete artifact identity, when a checkpoint passed validation.
    #[must_use]
    pub fn identity(&self) -> Option<&str> {
        self.complete_activation.loaded.as_deref()
    }

    /// Return the index of the highest-scoring validated complete-profile candidate.
    #[must_use]
    pub fn choose(&self, candidates: &[CandidateSet]) -> Option<usize> {
        self.complete.as_ref()?.choose(candidates)
    }

    /// Bind complete-profile activation to the model that passed validation.
    pub fn record_complete_activation(&mut self, mut activation: ModelActivation) {
        activation.loaded = self.complete.as_ref().map(|model| model.identity.clone());
        activation.loaded_digest = self.complete.as_ref().map(|model| model.digest.clone());
        self.complete_activation = activation;
    }

    /// Report the requested and loaded complete-profile artifacts.
    #[must_use]
    pub fn complete_activation(&self) -> &ModelActivation {
        &self.complete_activation
    }

    /// Install the independently qualified sampled-profile head. Rejecting a
    /// replacement leaves the currently loaded model intact.
    pub fn install_sampled(&mut self, bytes: &[u8]) -> Result<()> {
        let model = sampled_policy::Model::load(bytes)?;
        let mut activation = ModelActivation::new(ModelActivationStatus::Loaded);
        activation.requested = Some(model.artifact_digest().to_owned());
        self.sampled = Some(model);
        self.record_sampled_activation(activation);
        Ok(())
    }

    /// Bind sampled-profile activation to the model that passed validation.
    pub fn record_sampled_activation(&mut self, mut activation: ModelActivation) {
        if activation.status == ModelActivationStatus::Unavailable {
            self.sampled = None;
        }
        activation.loaded = self
            .sampled()
            .map(|model| model.artifact_identity().to_owned());
        activation.loaded_digest = self
            .sampled()
            .map(|model| model.artifact_digest().to_owned());
        self.sampled_activation = activation;
    }

    /// Report the requested and actually loaded sampled artifacts.
    #[must_use]
    pub fn sampled_activation(&self) -> &ModelActivation {
        &self.sampled_activation
    }

    pub(crate) fn profile_activation(&self, rows: u64) -> &ModelActivation {
        if rows > sampled_policy::SAMPLE_ROWS as u64 {
            self.sampled_activation()
        } else {
            self.complete_activation()
        }
    }

    pub(crate) fn sampled(&self) -> Option<&sampled_policy::Model> {
        self.sampled.as_ref()
    }

    pub(crate) fn complete(&self) -> Option<&CompleteModel> {
        self.complete.as_ref()
    }
}

#[derive(Debug)]
pub(crate) struct CompleteModel {
    artifact: Artifact,
    identity: String,
    digest: String,
}

impl CompleteModel {
    /// Load the fixed feature schema and confirm inference against the exported cases.
    fn from_json(bytes: &[u8]) -> Result<Self> {
        ensure!(
            !bytes.is_empty() && bytes.len() <= MAX_ARTIFACT_BYTES,
            "analysis policy artifact exceeds its byte limit"
        );
        let artifact: Artifact = serde_json::from_slice(bytes)?;
        let width = match artifact.distilled_from.as_deref() {
            None => WIDTH,
            Some(COMPLETE_TEACHER) => 8,
            Some(_) => anyhow::bail!("unknown complete student lineage"),
        };
        ensure!(
            artifact.version == 1
                && artifact.feature_schema == FEATURE_SCHEMA
                && artifact.lenses == SUPPORTED_LENSES
                && artifact.abstain_logit.abs() <= 64.0
                && artifact.columns.valid(COLUMN_WIDTH, WIDTH)
                && artifact.pairs.valid(PAIR_WIDTH, WIDTH)
                && artifact.hidden.valid(HEAD_WIDTH, width)
                && artifact.scorer.valid(width, 1),
            "analysis policy has an incompatible feature schema or tensor shape"
        );
        let gate = &artifact.qualification;
        let provenance = &artifact.provenance;
        ensure!(
            provenance.training_cases > 0
                && provenance.fixtures_sha256.len() == 64
                && provenance
                    .fixtures_sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit()),
            "analysis policy must identify its training fixture export"
        );
        ensure!(
            (1..=gate.held_out_cases).contains(&gate.supported_cases)
                && gate.correct <= gate.held_out_cases
                && gate.unsupported_launches <= gate.held_out_cases
                && (1..=gate.supported_cases.min(gate.correct))
                    .contains(&gate.useful_verified_choices),
            "analysis policy has inconsistent held-out fixture counts"
        );
        ensure!(
            (1..=16).contains(&artifact.parity_cases.len()),
            "analysis policy requires bounded inference parity cases"
        );
        let digest = format!("{:x}", Sha256::digest(bytes));
        let policy = Self {
            identity: format!("deep-sets-v1:{digest}"),
            digest,
            artifact,
        };
        for case in &policy.artifact.parity_cases {
            ensure!(
                policy.verify_parity(case),
                "analysis policy failed inference parity"
            );
        }
        Ok(policy)
    }

    fn choose(&self, candidates: &[CandidateSet]) -> Option<usize> {
        let mut best = None;
        let mut best_score = self.artifact.abstain_logit;
        for (index, candidate) in candidates.iter().enumerate() {
            if let Some(score) = self.score(candidate).filter(|_| candidate.eligible) {
                if score > best_score {
                    best_score = score;
                    best = Some(index);
                }
            }
        }
        best
    }

    pub(crate) fn identity(&self) -> &str {
        &self.identity
    }

    pub(crate) fn abstain_logit(&self) -> f32 {
        self.artifact.abstain_logit
    }

    pub(crate) fn score(&self, candidate: &CandidateSet) -> Option<f32> {
        self.rank_score(candidate, false).map(|(score, _)| score)
    }

    pub(crate) fn rank_score(
        &self,
        candidate: &CandidateSet,
        distilled: bool,
    ) -> Option<(f32, bool)> {
        if !candidate.valid() {
            return None;
        }
        let lens = SUPPORTED_LENSES
            .iter()
            .position(|&lens| lens == candidate.lens)?;
        let mut input = [0.0; HEAD_WIDTH];
        input[..WIDTH].copy_from_slice(&self.artifact.columns.pooled(&candidate.columns));
        input[WIDTH..2 * WIDTH].copy_from_slice(&self.artifact.pairs.pooled(&candidate.pairs));
        input[2 * WIDTH + lens] = 1.0;
        let mask = if distilled {
            student_mask(&self.digest)
        } else {
            None
        };
        Some(selective_head(
            &input,
            &self.artifact.hidden,
            &self.artifact.scorer,
            mask,
            self.abstain_logit(),
        ))
    }

    fn verify_parity(&self, case: &ParityCase) -> bool {
        if case.candidate_sets.len() != SUPPORTED_LENSES.len()
            || case.expected_logits.len() != 1 + SUPPORTED_LENSES.len()
            || (case.expected_logits[0] - self.artifact.abstain_logit).abs() > 1e-5
        {
            return false;
        }
        let scores_agree = case
            .candidate_sets
            .iter()
            .enumerate()
            .all(|(index, candidate)| {
                candidate.lens == SUPPORTED_LENSES[index]
                    && self.score(candidate).is_some_and(|score| {
                        (score - case.expected_logits[index + 1]).abs() <= 2e-4
                    })
            });
        scores_agree
            && self
                .choose(&case.candidate_sets)
                .map_or("abstain", |index| case.candidate_sets[index].lens.id())
                == case.expected_choice
    }
}

/// Pair evidence summarizes the same bounded sample used for the product plan.
/// Fingerprints support aggregate equality counts and never leave the profile.
pub(crate) fn pair_features(sample: impl Iterator<Item = Option<(u32, u32)>>) -> [f32; PAIR_WIDTH] {
    let mut counts = BTreeMap::<(u32, u32), u32>::new();
    let mut rows = 0;
    let mut shared = 0;
    let mut agree = 0;
    for pair in sample {
        rows += 1;
        if let Some((left, right)) = pair {
            shared += 1;
            agree += u32::from(left == right);
            *counts.entry((left, right)).or_default() += 1;
        }
    }
    let repeat = counts
        .values()
        .filter(|&&count| (2..=24).contains(&count))
        .sum::<u32>();
    let largest = counts.values().copied().max().unwrap_or(0);
    [shared, agree, repeat, largest].map(|count| count as f32 / rows.max(1) as f32)
}

/// Role bits are properties of the validated plan, separate from column evidence.
pub(crate) fn field_features(signals: [f32; 7], roles: [bool; 5]) -> [f32; COLUMN_WIDTH] {
    let mut field = [0.0; COLUMN_WIDTH];
    field[..7].copy_from_slice(&signals);
    field[7..].copy_from_slice(&roles.map(|role| f32::from(u8::from(role))));
    field
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_counts_stay_permutation_invariant_and_ignore_missing_members() {
        let rows = [Some((21, 21)), None, Some((21, 21)), Some((13, 12))];
        assert_eq!(pair_features(rows.into_iter()), [0.75, 0.5, 0.5, 0.5]);
        assert_eq!(
            pair_features(rows.into_iter()),
            pair_features(rows.into_iter().rev())
        );
    }
}

#[cfg(test)]
mod distilled_tests {
    use super::*;

    #[test]
    fn compact_complete_matches_teacher_probes() {
        let teacher = CompleteModel::from_json(include_bytes!(
            "../../../../services/api-host/models/analysis-deep-sets.json"
        ))
        .unwrap();
        let bytes =
            include_bytes!("../../../../services/api-host/models/students/analysis-deep-sets.json");
        let student = CompleteModel::from_json(bytes).unwrap();
        assert_eq!(
            student.artifact.distilled_from.as_ref(),
            Some(&teacher.digest)
        );
        assert_eq!(student.artifact.hidden.bias.len(), 8);
        for input in teacher
            .artifact
            .parity_cases
            .iter()
            .flat_map(|case| &case.candidate_sets)
        {
            assert_eq!(
                student.rank_score(input, true),
                teacher.rank_score(input, false)
            );
        }
        let mut invalid: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        invalid["distilled_from"] = serde_json::Value::Null;
        assert!(CompleteModel::from_json(&serde_json::to_vec(&invalid).unwrap()).is_err());
    }

    #[test]
    fn bundled_masks_certify_or_reconstruct_scores() {
        let complete = CompleteModel::from_json(include_bytes!(
            "../../../../services/api-host/models/analysis-deep-sets.json"
        ))
        .unwrap();
        assert!(student_mask(&complete.digest).is_some());
        assert_eq!(student_mask("different checkpoint"), None);
        for candidate in complete
            .artifact
            .parity_cases
            .iter()
            .flat_map(|case| &case.candidate_sets)
        {
            let exact = complete.score(candidate).unwrap();
            let (result, bounded) = complete.rank_score(candidate, true).unwrap();
            if bounded {
                assert!(exact <= result && result <= complete.abstain_logit());
            } else {
                assert_eq!(exact.to_bits(), result.to_bits());
            }
        }
    }

    #[test]
    fn upper_bound_at_cutoff_rejects_and_near_miss_runs_teacher() {
        let hidden = Dense {
            weights: vec![vec![1.0]; WIDTH],
            bias: vec![0.0; WIDTH],
        };
        let mut weights = vec![0.0; WIDTH];
        weights[0] = 1.0;
        weights[1] = -2.0;
        let scorer = Dense {
            weights: vec![weights],
            bias: vec![0.0],
        };
        assert_eq!(
            selective_head(&[1.0], &hidden, &scorer, Some(0), 1.0),
            (1.0, true)
        );
        assert_eq!(
            selective_head(&[1.0], &hidden, &scorer, Some(0), 0.99),
            (-1.0, false)
        );
        assert_eq!(
            selective_head(&[1.0], &hidden, &scorer, None, 1.0),
            (-1.0, false)
        );
    }
}
