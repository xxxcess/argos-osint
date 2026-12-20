use std::io::BufRead;
use std::time::Instant;

use anyhow::ensure;
use anyhow::Context;
use anyhow::Result;
use serde::Deserialize;
use serde::Serialize;

use super::rank;
use super::retain;
use super::Action;
use super::InferenceReason;
use super::Observation;
use super::ACTIONS;
use super::POLICY;

const LEGACY_CASES: usize = 1_600;
const LEGACY_SHA256: &str = "6345b8c188a4404e555eb4e1f30fff70360deacbc1783f24207fdb7cb07d7648";
const ABSOLUTE_LOGIT_TOLERANCE: f32 = 0.0001;
const MAX_REPLAY_BYTES: u64 = 16 * 1024 * 1024;
const BOUNDARIES: [&str; 19] = [
    "age-15000",
    "age-15001",
    "age-60000",
    "age-60001",
    "age-600000",
    "age-600001",
    "age-3600000",
    "age-3600001",
    "bucket-8",
    "bucket-9",
    "arrival-32",
    "arrival-33",
    "later-time",
    "later-arrival",
    "gap",
    "lookup",
    "removed",
    "empty-fields",
    "caller-mask",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplayManifest {
    schema: String,
    cases: usize,
    legacy_cases: usize,
    legacy_sha256: String,
    checkpoint_sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplayCase {
    case_id: String,
    events: Vec<Observation>,
    caller_eligible: Vec<Action>,
    eligible_mask: u8,
    logits: [f32; ACTIONS.len()],
    selected: Action,
}

/// Serializable result of comparing the bundled Vigil scorer with a Python reference.
#[derive(Debug, Serialize)]
pub struct ModelReplayReport {
    schema: &'static str,
    os: &'static str,
    arch: &'static str,
    debug_assertions: bool,
    checkpoint_sha256: String,
    legacy_sha256: String,
    cases: usize,
    warm_multi_choice_cases: usize,
    absolute_logit_tolerance: f32,
    max_logit_difference: f32,
    policy_init_ns: u128,
    warm_rank_wall_ns_p50: u128,
    warm_rank_wall_ns_p95: u128,
    warm_rank_wall_ns_p99: u128,
}

/// Verify the bundled Vigil scorer and action routing against the frozen
/// Python replay exported by `tools/watch-trainer/train.py --native-replay`.
/// Reads synthetic observations and performs only offline model inference.
///
/// Returns an error for a malformed, mismatched, incomplete or oversized replay.
pub fn verify_model_replay(input: impl BufRead) -> Result<ModelReplayReport> {
    let mut input = input.take(MAX_REPLAY_BYTES + 1);
    let mut lines = (&mut input).lines();
    let header = lines.next().context("Missing Vigil replay manifest")??;
    let manifest: ReplayManifest =
        serde_json::from_str(&header).context("Invalid Vigil replay manifest")?;
    ensure!(
        manifest.schema == "watch-native-replay-v1"
            && manifest.legacy_cases == LEGACY_CASES
            && manifest.legacy_sha256 == LEGACY_SHA256
            && manifest.cases == LEGACY_CASES + BOUNDARIES.len(),
        "Unexpected Vigil replay reference"
    );
    let cold_start = Instant::now();
    let model = POLICY
        .as_ref()
        .context("Bundled Vigil checkpoint is invalid")?;
    let policy_init_ns = cold_start.elapsed().as_nanos();
    ensure!(
        manifest.checkpoint_sha256 == model.checkpoint_sha256,
        "Vigil checkpoint differs from the Python reference"
    );

    let mut timings = Vec::new();
    let mut max_logit_difference = 0.0_f32;
    for (index, expected_id) in (0..LEGACY_CASES)
        .map(|index| format!("legacy-{index}"))
        .chain(BOUNDARIES.into_iter().map(String::from))
        .enumerate()
    {
        let line = lines
            .next()
            .with_context(|| format!("Missing Vigil replay case {index}"))??;
        let case: ReplayCase = serde_json::from_str(&line)
            .with_context(|| format!("Invalid Vigil replay case {index}"))?;
        ensure!(
            case.case_id == expected_id,
            "Unexpected Vigil case at row {index}"
        );
        let (focus, prior) = case
            .events
            .split_last()
            .context("Missing Vigil focus observation")?;
        let start = Instant::now();
        let (ranked, receipt) = rank(prior, focus, &case.caller_eligible);
        if case.eligible_mask.count_ones() > 1 {
            timings.push(start.elapsed().as_nanos());
            ensure!(
                receipt.scores.is_some() && receipt.reason != InferenceReason::ModelUnavailable,
                "{expected_id}: expected a model decision"
            );
        } else {
            ensure!(
                receipt.scores.is_none() && receipt.reason == InferenceReason::WaitOnlyEligible,
                "{expected_id}: expected the single-choice route"
            );
        }
        ensure!(
            receipt.checkpoint_sha256.as_deref() == Some(model.checkpoint_sha256.as_str()),
            "{expected_id}: unexpected checkpoint routing"
        );
        ensure!(
            receipt.eligible_mask == case.eligible_mask,
            "{expected_id}: mask {} differs from {}",
            receipt.eligible_mask,
            case.eligible_mask
        );
        ensure!(
            ranked.first().copied() == Some(case.selected),
            "{expected_id}: selection {:?} differs from {:?}",
            ranked.first(),
            case.selected
        );
        for (action_index, (actual, expected)) in model
            .logits(&retain(prior, focus), focus)
            .into_iter()
            .zip(case.logits)
            .enumerate()
        {
            let difference = (actual - expected).abs();
            ensure!(
                difference < ABSOLUTE_LOGIT_TOLERANCE,
                "{expected_id}: logit {action_index} differs ({actual} vs {expected})"
            );
            max_logit_difference = max_logit_difference.max(difference);
        }
    }
    ensure!(lines.next().is_none(), "Unexpected extra Vigil replay rows");
    ensure!(
        input.limit() > 0,
        "Vigil replay exceeds {MAX_REPLAY_BYTES} bytes"
    );
    ensure!(
        !timings.is_empty(),
        "Vigil replay has no multi-choice cases"
    );
    timings.sort_unstable();
    let percentile = |p: usize| timings[(p * timings.len()).div_ceil(100) - 1];
    Ok(ModelReplayReport {
        schema: "watch-native-replay-report-v1",
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        debug_assertions: cfg!(debug_assertions),
        checkpoint_sha256: model.checkpoint_sha256.clone(),
        legacy_sha256: manifest.legacy_sha256,
        cases: manifest.cases,
        warm_multi_choice_cases: timings.len(),
        absolute_logit_tolerance: ABSOLUTE_LOGIT_TOLERANCE,
        max_logit_difference,
        policy_init_ns,
        warm_rank_wall_ns_p50: percentile(50),
        warm_rank_wall_ns_p95: percentile(95),
        warm_rank_wall_ns_p99: percentile(99),
    })
}
