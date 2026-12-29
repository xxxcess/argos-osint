//! Watch's read-only action policy. Student builds score pooled causal
//! relations directly. Research builds retain the GRU and optional cascade.
//! A score never authorizes a tool or creates a warning.

#[cfg(not(fleetworks_distilled))]
mod distilled;
#[cfg(fleetworks_distilled)]
mod release;
#[cfg(fleetworks_distilled)]
use release::Model;
#[cfg(fleetworks_distilled)]
pub const VERSION: &str = "watch-distilled-relations-v2";
#[cfg(fleetworks_distilled)]
pub(super) const DISTILLED_SCHEMA: &str = VERSION;
#[cfg(fleetworks_distilled)]
const FEATURE_SCHEMA: &str = VERSION;
#[cfg(fleetworks_distilled)]
const BUNDLED_CHECKPOINT: &[u8] = include_bytes!("model/release-v2.json");
#[cfg(not(fleetworks_distilled))]
pub(super) use distilled::SCHEMA as DISTILLED_SCHEMA;
#[cfg(any(test, feature = "embedded"))]
mod replay;
#[cfg_attr(not(test), allow(dead_code))]
pub(super) mod summary;

#[cfg(feature = "embedded")]
pub use replay::verify_model_replay;
#[cfg(feature = "embedded")]
pub use replay::ModelReplayReport;

use std::sync::LazyLock;

use fleetworks_contracts::watch::nonempty;
use fleetworks_contracts::watch::Action;
use fleetworks_contracts::watch::ActionProducer;
use fleetworks_contracts::watch::InferenceCompetition;
use fleetworks_contracts::watch::InferenceCoverage;
use fleetworks_contracts::watch::InferenceReason;
use fleetworks_contracts::watch::InferenceReceipt;
use fleetworks_contracts::watch::InferenceScores;
use fleetworks_contracts::watch::Kind;
use fleetworks_contracts::watch::Observation;
use fleetworks_contracts::watch::PolicyActivation;
use fleetworks_contracts::watch::PolicyInventory;
use serde::Deserialize;
use sha2::Digest;
use sha2::Sha256;

#[cfg(not(fleetworks_distilled))]
pub const VERSION: &str = "watch-event-gru-v1";
#[cfg(not(fleetworks_distilled))]
const FEATURE_SCHEMA: &str = "watch-event-features-v1";
#[cfg(not(fleetworks_distilled))]
const WIDTH: usize = 12;
const ACTIONS: [Action; 7] = Action::INFERENCE_ORDER;
const HISTORY_LIMIT: usize = 32;
const BUCKET_SIZE: usize = 8;
const MILLION: f32 = 1_000_000.0;
const FEATURES: [&str; 21] = [
    "file",
    "removed",
    "interface",
    "socket",
    "request",
    "gap",
    "lookup",
    "host",
    "ip",
    "sha256",
    "app",
    "same_host",
    "same_ip",
    "same_digest",
    "same_subject",
    "same_app",
    "sent_rate",
    "received_rate",
    "sample_seconds",
    "age",
    "focus",
];

#[cfg(not(fleetworks_distilled))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Weights {
    event: [[f32; FEATURES.len() + 1]; WIDTH],
    gates: [[f32; WIDTH * 2 + 1]; WIDTH * 2],
    state: [[f32; WIDTH * 2 + 1]; WIDTH],
    out: [[f32; WIDTH + 1]; ACTIONS.len()],
}

#[cfg(not(fleetworks_distilled))]
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    schema: String,
    training_sha256: String,
    threshold: f32,
    features: [String; FEATURES.len()],
    actions: [Action; ACTIONS.len()],
    weights: Weights,
    #[serde(skip)]
    checkpoint_sha256: String,
}

// Embedded weights only. No file path supplied by the workstation is opened.
#[cfg(not(fleetworks_distilled))]
const BUNDLED_CHECKPOINT: &[u8] = include_bytes!("model/v1.json");
static BUNDLE_SHA256: LazyLock<String> =
    LazyLock::new(|| format!("{:x}", Sha256::digest(BUNDLED_CHECKPOINT)));
static POLICY: LazyLock<Option<Model>> = LazyLock::new(|| Model::load(BUNDLED_CHECKPOINT));

pub fn inventory() -> PolicyInventory {
    PolicyInventory {
        bundled_sha256: BUNDLE_SHA256.clone(),
        loaded_sha256: POLICY.as_ref().map(|model| model.checkpoint_sha256.clone()),
        staging_supported: false,
        unavailable_fallback: ActionProducer::UnavailableWaitV1,
    }
}

fn rate(bytes: u64, seconds: f32) -> f32 {
    if seconds > 0.0 {
        ((1.0 + bytes as f32 / seconds).log2() / 30.0).min(1.0)
    } else {
        0.0
    }
}

fn features(event: &Observation, focus: &Observation, current: bool) -> [f32; FEATURES.len()] {
    let duration = event.duration_ms as f32 / 1000.0;
    let age = focus.at_ms.saturating_sub(event.at_ms) as f32 / 1000.0;
    let same = |a: &Option<String>, b: &Option<String>| !current && nonempty(a).is_some() && a == b;
    let flag = |on: bool| f32::from(u8::from(on));
    [
        flag(event.kind == Kind::File),
        flag(event.kind == Kind::Removed),
        flag(event.kind == Kind::Interface),
        flag(event.kind == Kind::Socket),
        flag(event.kind == Kind::Request),
        flag(event.kind == Kind::Gap),
        flag(event.kind == Kind::Lookup),
        flag(nonempty(&event.host).is_some()),
        flag(nonempty(&event.ip).is_some()),
        flag(nonempty(&event.sha256).is_some()),
        flag(nonempty(&event.app).is_some()),
        flag(same(&event.host, &focus.host)),
        flag(same(&event.ip, &focus.ip)),
        flag(same(&event.sha256, &focus.sha256)),
        flag(!current && !event.subject.is_empty() && event.subject == focus.subject),
        flag(same(&event.app, &focus.app)),
        rate(event.sent, duration),
        rate(event.received, duration),
        (duration / 60.0).min(1.0),
        (1.0 + age).log2() / 12.0,
        flag(current),
    ]
}

fn affine(weights: &[f32], values: &[f32]) -> f32 {
    let mut output = weights[values.len()];
    for (weight, value) in weights.iter().zip(values) {
        output += weight * value;
    }
    output
}

#[cfg(not(fleetworks_distilled))]
fn sigmoid(x: f32) -> f32 {
    (1.0 + (-x).exp()).recip()
}

struct History<'a> {
    buckets: [[Option<&'a Observation>; BUCKET_SIZE]; 4],
    coverage: InferenceCoverage,
}

fn retain<'a>(previous: &'a [Observation], focus: &Observation) -> History<'a> {
    let mut buckets = [[None; BUCKET_SIZE]; 4];
    let mut sizes = [0; 4];
    let mut coverage = InferenceCoverage {
        dropped_by_history_limit: u16::try_from(previous.len().saturating_sub(HISTORY_LIMIT))
            .unwrap_or(u16::MAX),
        ..InferenceCoverage::default()
    };
    // Keep the trained arrival-window semantics. Later timestamps cannot
    // contribute, even when their arrival slots consume part of the window.
    for event in previous.iter().rev().take(HISTORY_LIMIT) {
        if focus.id != 0 && event.id >= focus.id {
            coverage.excluded_by_arrival_cutoff += 1;
            continue;
        }
        let bucket = match focus.at_ms.checked_sub(event.at_ms) {
            Some(0..=15_000) => 3,
            Some(15_001..=60_000) => 2,
            Some(60_001..=600_000) => 1,
            Some(600_001..=3_600_000) => 0,
            _ => {
                coverage.excluded_by_time_cutoff += 1;
                continue;
            }
        };
        let gap = u8::from(event.kind == Kind::Gap);
        coverage.observed_gaps += gap;
        if sizes[bucket] < BUCKET_SIZE {
            buckets[bucket][sizes[bucket]] = Some(event);
            sizes[bucket] += 1;
            coverage.retained += 1;
            coverage.retained_gaps += gap;
        } else {
            coverage.dropped_by_bucket_limit += 1;
        }
    }
    History { buckets, coverage }
}

#[cfg(not(fleetworks_distilled))]
impl Model {
    fn load(bytes: &[u8]) -> Option<Self> {
        let mut model: Self = serde_json::from_slice(bytes).ok()?;
        let w = &model.weights;
        let valid = model.schema == VERSION
            && model.actions == ACTIONS
            && model.features == FEATURES
            && (0.5..=1.0).contains(&model.threshold)
            && model.training_sha256.len() == 64
            && model.training_sha256.bytes().all(|b| b.is_ascii_hexdigit())
            && w.event
                .iter()
                .flatten()
                .chain(w.gates.iter().flatten())
                .chain(w.state.iter().flatten())
                .chain(w.out.iter().flatten())
                .all(|x| x.abs() <= 32.0);
        if !valid {
            return None;
        }
        model.checkpoint_sha256 = format!("{:x}", Sha256::digest(bytes));
        Some(model)
    }

    fn step(&self, frame: [f32; WIDTH], hidden: [f32; WIDTH]) -> [f32; WIDTH] {
        let mut inputs = [0.0; WIDTH * 2];
        inputs[..WIDTH].copy_from_slice(&frame);
        inputs[WIDTH..].copy_from_slice(&hidden);
        let gates = self
            .weights
            .gates
            .each_ref()
            .map(|w| sigmoid(affine(w, &inputs)));
        for (value, reset) in inputs[WIDTH..].iter_mut().zip(&gates[WIDTH..]) {
            *value *= reset;
        }
        std::array::from_fn(|i| {
            let candidate = affine(&self.weights.state[i], &inputs).tanh();
            (1.0 - gates[i]) * hidden[i] + gates[i] * candidate
        })
    }

    fn logits(&self, history: &History<'_>, focus: &Observation) -> [f32; ACTIONS.len()] {
        let mut state = [0.0; WIDTH];
        for bucket in &history.buckets {
            let mut set = [0.0; WIDTH];
            let mut size = 0_u8;
            for event in bucket.iter().flatten() {
                size += 1;
                let values = features(event, focus, false);
                for (sum, weights) in set.iter_mut().zip(&self.weights.event) {
                    *sum += affine(weights, &values).tanh();
                }
            }
            let scale = f32::from(size.max(1)).sqrt().recip();
            state = self.step(set.map(|v| v * scale), state);
        }
        let values = features(focus, focus, true);
        let frame = self
            .weights
            .event
            .each_ref()
            .map(|w| affine(w, &values).tanh());
        let state = self.step(frame, state);
        self.weights.out.each_ref().map(|w| affine(w, &state))
    }
}

/// Build a versioned, expiring, scope-cleared bounded past-only summary for
/// `focus` from strictly causal `previous` observations. Advisory only.
#[cfg_attr(not(test), allow(dead_code))]
#[must_use]
pub(super) fn summarize(
    scope_id: &str,
    epoch: u64,
    previous: &[Observation],
    focus: &Observation,
) -> (summary::SummaryFeatures, summary::SummaryMetadata) {
    let state = summary::BoundedPastSummary::from_history(scope_id, epoch, previous, focus);
    state.features_for(focus)
}

/// Rank intersected local candidates, retaining Wait even if the caller
/// omitted it. Missing weights and low confidence fail closed to Wait.
#[cfg(any(test, feature = "embedded"))]
pub(super) fn rank(
    previous: &[Observation],
    focus: &Observation,
    eligible: &[Action],
) -> (Vec<Action>, InferenceReceipt) {
    rank_with_link(previous, focus, eligible, false)
}

pub(super) fn rank_with_link(
    previous: &[Observation],
    focus: &Observation,
    eligible: &[Action],
    #[cfg_attr(not(fleetworks_distilled), allow(unused_variables))] verified_file: bool,
) -> (Vec<Action>, InferenceReceipt) {
    routed(
        previous,
        focus,
        eligible,
        #[cfg(fleetworks_distilled)]
        verified_file,
        POLICY.as_ref(),
        #[cfg(not(fleetworks_distilled))]
        *distilled::ENABLED,
    )
}

#[cfg(test)]
fn rank_with_model(
    previous: &[Observation],
    focus: &Observation,
    eligible: &[Action],
    model: Option<&Model>,
) -> (Vec<Action>, InferenceReceipt) {
    routed(
        previous,
        focus,
        eligible,
        #[cfg(fleetworks_distilled)]
        false,
        model,
        #[cfg(not(fleetworks_distilled))]
        false,
    )
}

fn routed(
    previous: &[Observation],
    focus: &Observation,
    eligible: &[Action],
    #[cfg(fleetworks_distilled)] verified_file: bool,
    model: Option<&Model>,
    #[cfg(not(fleetworks_distilled))] enabled: bool,
) -> (Vec<Action>, InferenceReceipt) {
    let permitted = focus.eligible();
    let mask: u8 = ACTIONS.iter().enumerate().fold(0, |mask, (i, action)| {
        if *action == Action::Wait || (eligible.contains(action) && permitted.contains(action)) {
            mask | (1 << i)
        } else {
            mask
        }
    });
    let history = retain(previous, focus);
    let mut receipt = InferenceReceipt {
        admission: Some(fleetworks_contracts::adaptive::Admission {
            schema: 1,
            domain: fleetworks_contracts::adaptive::Domain::Vigil,
            revision: None,
            arrival_cutoff: None,
            event_cutoff_ms: Some(focus.at_ms),
            // The parent already stores the stable action mask and arrival ID.
            eligible: Vec::new(),
            support: u64::from(history.coverage.retained) + 1,
            work_units: u32::from(mask.count_ones() > 1),
        }),
        version: 1,
        feature_schema: FEATURE_SCHEMA.into(),
        checkpoint_sha256: model.map(|model| model.checkpoint_sha256.clone()),
        activation: Some(if model.is_some() {
            PolicyActivation::Bundled
        } else {
            PolicyActivation::RejectedBundle {
                sha256: BUNDLE_SHA256.clone(),
            }
        }),
        producer: Some(ActionProducer::EligibilityV1),
        cutoff_id: focus.id,
        history_rows: u16::try_from(previous.len()).ok(),
        eligible_mask: mask,
        reason: InferenceReason::WaitOnlyEligible,
        coverage: history.coverage.clone(),
        scores: None,
    };
    if mask.count_ones() == 1 {
        return (vec![Action::Wait], receipt);
    }
    let Some(model) = model else {
        receipt.producer = Some(ActionProducer::UnavailableWaitV1);
        receipt.reason = InferenceReason::ModelUnavailable;
        return (vec![Action::Wait], receipt);
    };
    #[cfg(not(fleetworks_distilled))]
    let student = enabled
        .then(|| distilled::scores(model, &history, focus, mask))
        .flatten();
    #[cfg(not(fleetworks_distilled))]
    let logits = student.unwrap_or_else(|| model.logits(&history, focus));
    #[cfg(fleetworks_distilled)]
    let logits = model.logits_with_link(&history, focus, verified_file);
    let mut ranked: Vec<_> = ACTIONS
        .into_iter()
        .zip(logits)
        .enumerate()
        .filter_map(|(i, entry)| ((mask & (1 << i)) != 0).then_some(entry))
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let (top_action, best) = ranked[0];
    let confidence = ranked
        .iter()
        .map(|(_, score)| (score - best).exp())
        .sum::<f32>()
        .recip();
    // Capture the eligible order before the guard can promote Wait. A guarded
    // action can be outside the top two, so retain its own score separately.
    let scaled = |logit: f32| ((logit - best).exp() * confidence * MILLION).round() as u32;
    let competition = ranked
        .iter()
        .find(|(action, _)| *action == Action::Wait)
        .map(|(_, wait)| InferenceCompetition {
            runner_up_action: ranked[1].0,
            runner_up_confidence_millionths: scaled(ranked[1].1),
            wait_confidence_millionths: scaled(*wait),
        });
    receipt.scores = Some(InferenceScores {
        competition,
        top_action,
        top_logit_millionths: (best * MILLION).round() as i32,
        runner_up_margin_millionths: ((best - ranked[1].1) * MILLION).round() as i32,
        confidence_millionths: (confidence * MILLION).round() as u32,
        threshold_millionths: (model.threshold * MILLION).round() as u32,
    });
    #[cfg(not(fleetworks_distilled))]
    if student.is_some() {
        // The v1 wire enum cannot identify a student. Keep older clients readable.
        receipt.producer = None;
        receipt.feature_schema = distilled::SCHEMA.into();
        receipt.checkpoint_sha256 = Some(distilled::SHA.clone());
    } else {
        receipt.producer = Some(ActionProducer::GruV1);
    }
    #[cfg(fleetworks_distilled)]
    {
        // v1 clients infer the scorer from the schema and checkpoint.
        receipt.producer = None;
    }
    receipt.reason = if confidence < model.threshold {
        receipt.producer = Some(ActionProducer::ConfidenceGuardV1);
        ranked.sort_by_key(|(a, _)| *a != Action::Wait);
        InferenceReason::LowConfidence
    } else if top_action == Action::Wait {
        InferenceReason::ModelWait
    } else {
        InferenceReason::ModelSelected
    };
    let ranked = ranked.into_iter().map(|(action, _)| action).collect();
    (ranked, receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::env;

    #[derive(Deserialize)]
    struct Probe {
        events: Vec<Observation>,
        #[cfg(not(fleetworks_distilled))]
        logits: [f32; ACTIONS.len()],
        selected: Action,
    }

    fn probes() -> Vec<Probe> {
        serde_json::from_slice(include_bytes!("model/probes.json")).expect("Python Watch fixtures")
    }

    #[test]
    #[ignore = "requires --native-replay JSONL from release_vigil.py (student) or train.py (research)"]
    fn native_replay_parity() {
        let path = env::var_os("FLEETWORKS_VIGIL_REPLAY").expect("native replay JSONL path");
        let file = std::fs::File::open(path).expect("open replay JSONL");
        let report =
            replay::verify_model_replay(std::io::BufReader::new(file)).expect("Vigil model parity");
        println!(
            "{}",
            serde_json::to_string(&report).expect("serialize replay report")
        );
    }

    #[test]
    #[cfg(not(fleetworks_distilled))]
    fn rejects_incompatible_vigil_checkpoints() {
        let original: serde_json::Value =
            serde_json::from_slice(BUNDLED_CHECKPOINT).expect("bundled checkpoint JSON");
        for (pointer, invalid) in [
            ("/schema", serde_json::json!("watch-event-gru-v2")),
            ("/features/0", serde_json::json!("request")),
            ("/actions/0", serde_json::json!("wait")),
            ("/training_sha256", serde_json::json!("invalid")),
            ("/threshold", serde_json::json!(0.49)),
            ("/weights/out/0/0", serde_json::json!(32.01)),
            ("/weights/state/0", serde_json::json!([])),
        ] {
            let mut artifact = original.clone();
            *artifact.pointer_mut(pointer).expect("checkpoint field") = invalid;
            let bytes = serde_json::to_vec(&artifact).expect("serialize invalid checkpoint");
            assert!(Model::load(&bytes).is_none(), "accepted {pointer}");
        }
        let mut missing = original;
        missing
            .as_object_mut()
            .expect("checkpoint object")
            .remove("weights");
        let bytes = serde_json::to_vec(&missing).expect("serialize checkpoint without weights");
        assert!(Model::load(&bytes).is_none(), "accepted missing weights");
    }

    #[test]
    fn exported_observations_reproduce_cpu_scores_and_selections() {
        #[cfg(not(fleetworks_distilled))]
        let model = POLICY.as_ref().expect("bundled Watch policy");
        let cases = probes();
        assert_eq!(cases.len(), ACTIONS.len());
        for (probe, action) in cases.iter().zip(ACTIONS) {
            let (focus, prior) = probe.events.split_last().expect("focus record");
            assert_eq!(action, probe.selected);
            let (ranked, receipt) = rank(prior, focus, &focus.eligible());
            assert_eq!(ranked[0], action);
            assert!(ranked.iter().all(|a| focus.eligible().contains(a)));
            assert_eq!(receipt.cutoff_id, focus.id);
            assert_eq!(
                receipt.coverage.retained,
                retain(prior, focus).coverage.retained
            );
            #[cfg(not(fleetworks_distilled))]
            for (actual, expected) in model
                .logits(&retain(prior, focus), focus)
                .into_iter()
                .zip(probe.logits)
            {
                assert!(
                    (actual - expected).abs() < 0.0001,
                    "{action:?}: {actual} vs {expected}"
                );
            }
        }
    }

    #[test]
    fn caller_cannot_inject_actions_or_bypass_abstention() {
        let cases = probes();
        let (focus, prior) = cases[0].events.split_last().unwrap();
        let (ranked, receipt) = rank(prior, focus, &[Action::Baseline, Action::LinkHost]);
        assert_eq!(ranked, [Action::Wait]);
        assert_eq!(receipt.reason, InferenceReason::WaitOnlyEligible);
        assert_eq!(receipt.eligible_mask, 1 << 6);
        assert!(receipt.scores.is_none());
        assert_eq!(rank(prior, focus, &[Action::FileHistory; 3]).0.len(), 2);
        assert!(Model::load(b"{}").is_none());
    }

    #[test]
    fn future_evidence_and_warning_text_never_reach_features() {
        let model = POLICY.as_ref().expect("bundled policy");
        let mut events = probes().remove(0).events;
        let mut focus = events.pop().expect("focus");
        let cutoff = model.logits(&retain(&[], &focus), &focus);
        focus.warning = Some("untrusted warning".to_owned());
        focus.detail = "untrusted details".to_owned();
        focus.job_id = Some("trusted but excluded job identity".to_owned());
        focus.reviewed = true;
        for row in &mut events {
            row.at_ms = focus.at_ms + 1;
        }
        assert_eq!(cutoff, model.logits(&retain(&events, &focus), &focus));
    }

    #[test]
    fn guard_preserves_both_leaders_even_when_wait_ranked_third() {
        let mut weights = serde_json::from_slice::<serde_json::Value>(BUNDLED_CHECKPOINT).unwrap();
        // Use the same constant logits with either output head. The final
        // coefficient in each row is the bias.
        #[cfg(fleetworks_distilled)]
        let head = &mut weights["weights"];
        #[cfg(not(fleetworks_distilled))]
        let head = &mut weights["weights"]["out"];
        for (index, row) in head.as_array_mut().unwrap().iter_mut().enumerate() {
            let values = row.as_array_mut().unwrap();
            values.fill(serde_json::json!(0.0));
            *values.last_mut().unwrap() = serde_json::json!(match index {
                2 => 0.50,
                3 => 0.25,
                _ => 0.0,
            });
        }
        let mut model = Model::load(&serde_json::to_vec(&weights).unwrap()).unwrap();
        model.threshold = 0.5;
        let focus = Observation {
            kind: Kind::Interface,
            ..Observation::default()
        };
        let (ranked, receipt) = rank_with_model(&[], &focus, &focus.eligible(), Some(&model));
        assert_eq!(
            ranked,
            [Action::Wait, Action::Baseline, Action::Applications]
        );
        assert_eq!(receipt.reason, InferenceReason::LowConfidence);
        let scores = receipt.scores.unwrap();
        assert_eq!(scores.top_action, Action::Baseline);
        let pair = scores.competition.unwrap();
        assert_eq!(pair.runner_up_action, Action::Applications);
        assert!(scores.confidence_millionths > pair.runner_up_confidence_millionths);
        assert!(pair.runner_up_confidence_millionths > pair.wait_confidence_millionths);
        let total = scores.confidence_millionths
            + pair.runner_up_confidence_millionths
            + pair.wait_confidence_millionths;
        assert!(total.abs_diff(1_000_000) <= 1);
    }

    #[test]
    #[cfg(not(fleetworks_distilled))]
    fn reports_model_wait_confidence_fallback_and_unavailable_separately() {
        let cases = probes();
        let (focus, prior) = cases[0].events.split_last().unwrap();
        let mut model = Model::load(include_bytes!("model/v1.json")).unwrap();
        model.weights.out = [[0.0; WIDTH + 1]; ACTIONS.len()];

        model.threshold = 0.5;
        let (ranked, receipt) = rank_with_model(prior, focus, &focus.eligible(), Some(&model));
        assert_eq!(ranked[0], Action::FileHistory);
        assert_eq!(receipt.reason, InferenceReason::ModelSelected);
        assert_eq!(receipt.producer, Some(ActionProducer::GruV1));
        let scores = receipt.scores.unwrap();
        assert_eq!(scores.runner_up_margin_millionths, 0);
        assert_eq!(scores.confidence_millionths, scores.threshold_millionths);

        model.weights.out[0][WIDTH] = 0.25;
        model.threshold = 0.75;

        let (ranked, receipt) = rank_with_model(prior, focus, &focus.eligible(), Some(&model));
        assert_eq!(ranked[0], Action::Wait);
        assert_eq!(receipt.reason, InferenceReason::LowConfidence);
        assert_eq!(receipt.producer, Some(ActionProducer::ConfidenceGuardV1));
        let scores = receipt.scores.unwrap();
        assert_eq!(scores.top_action, Action::FileHistory);
        assert_eq!(scores.runner_up_margin_millionths, 250_000);
        assert!(scores.confidence_millionths < scores.threshold_millionths);

        model.weights.out[6][WIDTH] = 8.0;
        let (ranked, receipt) = rank_with_model(prior, focus, &focus.eligible(), Some(&model));
        assert_eq!(ranked[0], Action::Wait);
        assert_eq!(receipt.reason, InferenceReason::ModelWait);
        assert_eq!(receipt.scores.unwrap().top_action, Action::Wait);

        let (ranked, receipt) = rank_with_model(prior, focus, &focus.eligible(), None);
        assert_eq!(ranked, [Action::Wait]);
        assert_eq!(receipt.reason, InferenceReason::ModelUnavailable);
        assert!(receipt.checkpoint_sha256.is_none());
        assert_eq!(receipt.producer, Some(ActionProducer::UnavailableWaitV1));
        assert_eq!(
            receipt.activation,
            Some(PolicyActivation::RejectedBundle {
                sha256: BUNDLE_SHA256.clone()
            })
        );
        assert!(receipt.scores.is_none());
    }

    #[test]
    fn only_eligible_wait_keeps_loaded_identity_without_model_credit() {
        let cases = probes();
        let (focus, prior) = cases[0].events.split_last().unwrap();
        let (_, receipt) = rank(prior, focus, &[Action::Wait]);
        assert_eq!(receipt.producer, Some(ActionProducer::EligibilityV1));
        assert_eq!(receipt.activation, Some(PolicyActivation::Bundled));
        assert_eq!(
            receipt.checkpoint_sha256.as_deref(),
            Some(BUNDLE_SHA256.as_str())
        );
        assert!(receipt.scores.is_none());
        let live = inventory();
        assert_eq!(live.loaded_sha256, receipt.checkpoint_sha256);
        assert_eq!(live.bundled_sha256, *BUNDLE_SHA256);
        assert!(!live.staging_supported);
        let mut legacy = serde_json::to_value(receipt).unwrap();
        legacy.as_object_mut().unwrap().remove("activation");
        legacy.as_object_mut().unwrap().remove("producer");
        let restored: InferenceReceipt = serde_json::from_value(legacy).unwrap();
        assert!(restored.activation.is_none() && restored.producer.is_none());
    }

    #[test]
    fn receipt_accounts_for_dropped_records_and_only_causal_capture_gaps() {
        let focus = Observation {
            id: 40,
            at_ms: 4_000_000,
            kind: Kind::Request,
            subject: "private-tool".into(),
            host: Some("host.invalid".into()),
            job_id: Some("private-job".into()),
            ..Observation::default()
        };
        let mut prior: Vec<_> = (1..=35)
            .map(|id| Observation {
                id,
                at_ms: focus.at_ms - id,
                kind: Kind::Request,
                ..Observation::default()
            })
            .collect();
        prior[3].kind = Kind::Gap;
        prior[20].at_ms = 0;
        prior[23].at_ms = focus.at_ms + 1;
        prior[23].kind = Kind::Gap;
        prior[25].id = focus.id + 1;
        prior[34].kind = Kind::Gap;
        let (_, receipt) = rank(&prior, &focus, &focus.eligible());
        assert_eq!(
            receipt.coverage,
            InferenceCoverage {
                retained: 8,
                dropped_by_history_limit: 3,
                dropped_by_bucket_limit: 21,
                excluded_by_arrival_cutoff: 1,
                excluded_by_time_cutoff: 2,
                observed_gaps: 2,
                retained_gaps: 1,
            }
        );
        assert_eq!(
            receipt.checkpoint_sha256.as_deref(),
            Some(BUNDLE_SHA256.as_str())
        );
        let json = serde_json::to_string(&receipt).unwrap();
        assert_eq!(
            serde_json::from_str::<InferenceReceipt>(&json).unwrap(),
            receipt
        );
        let admission = receipt.admission.as_ref().unwrap();
        assert_eq!(admission.event_cutoff_ms, Some(focus.at_ms));
        assert_eq!(admission.support, 9);
        assert_eq!(receipt.cutoff_id, focus.id);
        assert!(json.len() < 768, "{} bytes", json.len());
        assert!(!json.contains("private-tool"));
        assert!(!json.contains("private-job"));
        assert!(!json.contains("host.invalid"));
    }

    #[test]
    fn bounded_summary_is_versioned_expiring_scope_cleared_and_memory_bounded() {
        use summary::BoundedPastSummary;
        use summary::MAX_FILE_HOSTS;
        use summary::MAX_JOB_HOSTS;
        use summary::RETENTION_WINDOW_MS;
        use summary::SUMMARY_SCHEMA;
        use summary::SUMMARY_VERSION;

        let mut state = BoundedPastSummary::new("workstation-a", 1);
        assert_eq!(state.version(), SUMMARY_VERSION);
        assert!(state.is_empty());

        let base_ms = 10_000_000_u64;
        for i in 1..=200_u64 {
            state.observe(&Observation {
                id: i,
                at_ms: base_ms + i * 100,
                kind: Kind::File,
                subject: format!("staged/{i}.csv"),
                host: Some(format!("file-{i}.invalid")),
                ..Observation::default()
            });
            state.observe(&Observation {
                id: 200 + i,
                at_ms: base_ms + i * 100,
                kind: Kind::Request,
                subject: "sync".into(),
                host: Some(format!("req-{i}.invalid")),
                job_id: Some(format!("job-{}", i % 7)),
                ..Observation::default()
            });
        }
        let focus = Observation {
            id: 500,
            at_ms: base_ms + 30_000,
            kind: Kind::Request,
            subject: "sync".into(),
            host: Some("file-200.invalid".into()),
            job_id: Some("job-1".into()),
            ..Observation::default()
        };
        let (_, meta) = state.features_for(&focus);
        assert_eq!(meta.schema, SUMMARY_SCHEMA);
        assert_eq!(meta.version, SUMMARY_VERSION);
        assert!(meta.active_file_hosts <= MAX_FILE_HOSTS);
        assert!(meta.active_job_hosts <= MAX_JOB_HOSTS);
        assert!(meta.evicted_keys > 0);
        assert!(meta.has_matching_host_link);

        // Expiration after sleep/idle > 1 hour evicts stale keys.
        state.expire(base_ms + RETENTION_WINDOW_MS + 50_000);
        assert!(state.is_empty());

        // Incompatible summary version clears retained state.
        state.observe(&Observation {
            id: 501,
            at_ms: base_ms + RETENTION_WINDOW_MS + 60_000,
            kind: Kind::File,
            subject: "fresh.csv".into(),
            host: Some("fresh.invalid".into()),
            ..Observation::default()
        });
        assert_eq!(state.len(), 1);
        assert!(!state.reconcile_version(SUMMARY_VERSION + 1));
        assert!(state.is_empty());

        // Scope change (owner or restart epoch) clears retained state immediately.
        state.observe(&Observation {
            id: 502,
            at_ms: base_ms + RETENTION_WINDOW_MS + 61_000,
            kind: Kind::File,
            subject: "fresh.csv".into(),
            host: Some("fresh.invalid".into()),
            ..Observation::default()
        });
        assert!(!state.set_scope("workstation-a", 1));
        assert_eq!(state.len(), 1);
        assert!(state.set_scope("workstation-a", 2));
        assert!(state.is_empty());
        assert_eq!(state.scope().epoch, 2);

        state.observe(&Observation {
            id: 503,
            at_ms: base_ms + RETENTION_WINDOW_MS + 62_000,
            kind: Kind::File,
            subject: "fresh.csv".into(),
            host: Some("fresh.invalid".into()),
            ..Observation::default()
        });
        assert!(state.set_scope("workstation-b", 2));
        assert!(state.is_empty());
    }

    #[test]
    fn bounded_summary_strictly_excludes_future_events_and_preserves_attribution() {
        let focus = Observation {
            id: 20,
            at_ms: 2_000_000,
            kind: Kind::Request,
            subject: "sync".into(),
            host: Some("target.invalid".into()),
            job_id: Some("job-alpha".into()),
            ..Observation::default()
        };
        let prior = [
            // Future timestamp (delayed focus) must never leak.
            Observation {
                id: 10,
                at_ms: focus.at_ms + 1,
                kind: Kind::File,
                subject: "future.csv".into(),
                host: Some("target.invalid".into()),
                ..Observation::default()
            },
            // Future arrival ID must never leak.
            Observation {
                id: 21,
                at_ms: focus.at_ms - 1000,
                kind: Kind::File,
                subject: "later-arrival.csv".into(),
                host: Some("target.invalid".into()),
                ..Observation::default()
            },
            // Different job_id at same host must not collide with job-alpha.
            Observation {
                id: 11,
                at_ms: focus.at_ms - 2000,
                kind: Kind::Request,
                subject: "sync".into(),
                host: Some("target.invalid".into()),
                job_id: Some("job-beta".into()),
                ..Observation::default()
            },
            // Unknown job_id at same host must not collide with known job-alpha.
            Observation {
                id: 12,
                at_ms: focus.at_ms - 3000,
                kind: Kind::Request,
                subject: "sync".into(),
                host: Some("target.invalid".into()),
                job_id: None,
                ..Observation::default()
            },
            // Causal gap is preserved; future gap is ignored.
            Observation {
                id: 13,
                at_ms: focus.at_ms - 4000,
                kind: Kind::Gap,
                subject: "TCP snapshots".into(),
                ..Observation::default()
            },
            Observation {
                id: 14,
                at_ms: focus.at_ms + 500,
                kind: Kind::Gap,
                subject: "Future gap".into(),
                ..Observation::default()
            },
        ];

        let (features, meta) = summarize("workstation-a", 1, &prior, &focus);
        assert!(!meta.has_matching_host_link);
        assert!(!meta.has_same_job_retry);
        assert_eq!(meta.observed_gaps, 1);
        assert_eq!(features.same_tool_host_requests_15s, 0.0);
        assert_eq!(features.matching_file_request_pairs_10m, 0.0);
        assert!(features.retained_gaps > 0.0);
    }

    #[test]
    #[ignore = "requires the public chronology JSONL from tools/watch-trainer/export_retention.py"]
    fn replay_public_retention_chronology() {
        let path = env::var_os("FLEETWORKS_VIGIL_CHRONOLOGY").expect("chronology path");
        let rows = std::fs::read_to_string(path).expect("read chronology");
        assert_eq!(
            format!("{:x}", Sha256::digest(rows.as_bytes())),
            "76119792221304385293009c623305ace32781244ccd623cbbaf08ad61236233"
        );
        assert_eq!(rows.lines().count(), 400);
        let mut baseline_misses = 0;
        let mut misses = 0;
        let mut false_links = 0;
        for (index, row) in rows.lines().enumerate() {
            let events: Vec<Observation> = serde_json::from_str(row).expect("public observations");
            let (focus, prior) = events.split_last().expect("focus");
            // The public generator alternates inclusive boundary, expired,
            // future, and recent. No labels or index enter either history arm.
            let positive = matches!(index % 4, 0 | 3);
            let visible = retain(prior, focus)
                .buckets
                .iter()
                .flatten()
                .flatten()
                .any(|event| {
                    event.kind == Kind::File
                        && event.host == focus.host
                        && focus
                            .at_ms
                            .checked_sub(event.at_ms)
                            .is_some_and(|age| age <= 600_000)
                });
            let (features, meta) = summarize("public-replay", 1, prior, focus);
            assert_eq!(meta.cutoff_id, focus.id);
            assert_eq!(meta.cutoff_at_ms, focus.at_ms);
            assert_eq!(
                meta.has_matching_host_link,
                features.matching_file_request_pairs_10m > 0.0
            );
            baseline_misses += usize::from(positive && !visible);
            misses += usize::from(positive && !meta.has_matching_host_link);
            false_links += usize::from(!positive && meta.has_matching_host_link);
        }
        eprintln!("VIG-3 baseline_omitted={baseline_misses}/200 summary_omitted={misses}/200 false_links={false_links}/200");
        assert_eq!(baseline_misses, 125);
        assert!(misses <= 20);
        assert_eq!(false_links, 0);
    }

    #[test]
    fn bounded_summary_eliminates_omitted_positive_links_under_stress_replay() {
        let burst_sizes = [7_usize, 8, 9, 31, 32, 33];
        let mut raw_window_omitted = 0_usize;
        let mut summary_omitted = 0_usize;
        let mut expired_false_links = 0_usize;
        let mut future_false_links = 0_usize;

        for episode in 0..200_usize {
            let now_ms = 5_000_000_u64 + (episode as u64) * 1000;
            let host = format!("stress-{episode}.invalid");
            let file_age = if episode % 2 == 0 { 600_000 } else { 59_999 };
            let noise_count = burst_sizes[episode % burst_sizes.len()];

            let mut events = Vec::with_capacity(noise_count + 2);
            events.push(Observation {
                id: 1,
                at_ms: now_ms - file_age,
                kind: Kind::File,
                subject: "import.csv".into(),
                host: Some(host.clone()),
                sha256: Some("a".repeat(64)),
                ..Observation::default()
            });
            for j in 0..noise_count {
                events.push(Observation {
                    id: (j + 2) as u64,
                    at_ms: now_ms - 16_000 - ((j as u64 * 1237) % 43_000),
                    kind: Kind::Request,
                    subject: "sync".into(),
                    host: Some(format!("{j}.other.invalid")),
                    job_id: Some("bg-job".into()),
                    ..Observation::default()
                });
            }
            let focus = Observation {
                id: (noise_count + 2) as u64,
                at_ms: now_ms,
                kind: Kind::Request,
                subject: "sync".into(),
                host: Some(host.clone()),
                job_id: Some("main-job".into()),
                ..Observation::default()
            };

            let raw_history = retain(&events, &focus);
            let raw_visible = raw_history
                .buckets
                .iter()
                .flatten()
                .flatten()
                .any(|ev| ev.kind == Kind::File && ev.host.as_deref() == Some(host.as_str()));
            if !raw_visible {
                raw_window_omitted += 1;
            }

            let (features, meta) = summarize("workstation-a", 1, &events, &focus);
            if !meta.has_matching_host_link || features.matching_file_request_pairs_10m <= 0.0 {
                summary_omitted += 1;
            }

            // Expired (>10m) and future (-1ms) controls must never produce a link.
            if episode < 100 {
                let mut expired = events.clone();
                expired[0].at_ms = now_ms - 600_001;
                if summarize("workstation-a", 1, &expired, &focus)
                    .1
                    .has_matching_host_link
                {
                    expired_false_links += 1;
                }
                let mut future = events;
                future[0].at_ms = now_ms + 1;
                if summarize("workstation-a", 1, &future, &focus)
                    .1
                    .has_matching_host_link
                {
                    future_false_links += 1;
                }
            }
        }

        assert!(
            raw_window_omitted >= 100,
            "expected stress workload to crowd out raw 32-slot window, got {raw_window_omitted}/200"
        );
        assert!(
            summary_omitted <= 20,
            "bounded summary omitted {summary_omitted}/200 positive links (limit 20/200)"
        );
        assert_eq!(summary_omitted, 0);
        assert_eq!(expired_false_links, 0);
        assert_eq!(future_false_links, 0);
    }

    #[test]
    fn bounded_summary_handles_cold_start_rapid_retries_and_concurrent_jobs() {
        let focus = Observation {
            id: 50,
            at_ms: 9_000_000,
            kind: Kind::Request,
            subject: "sync".into(),
            host: Some("relay.invalid".into()),
            job_id: Some("job-1".into()),
            ..Observation::default()
        };

        // Cold start: empty history yields all-zero features and valid advisory rank.
        let (cold_features, cold_meta) = summarize("workstation-a", 1, &[], &focus);
        assert_eq!(cold_features.as_array(), [0.0; 8]);
        assert!(!cold_meta.has_matching_host_link);
        assert!(!cold_meta.has_same_job_retry);
        let (ranked, receipt) = rank(&[], &focus, &focus.eligible());
        assert!(ranked
            .iter()
            .all(|action| focus.eligible().contains(action)));
        assert_eq!(receipt.cutoff_id, focus.id);

        // Rapid retries by job-1 interleaved with concurrent job-2 and other hosts.
        let mut prior = Vec::new();
        for i in 1..=6_u64 {
            prior.push(Observation {
                id: i * 2,
                at_ms: focus.at_ms - i * 2000,
                kind: Kind::Request,
                subject: "sync".into(),
                host: Some("relay.invalid".into()),
                job_id: Some("job-1".into()),
                ..Observation::default()
            });
            prior.push(Observation {
                id: i * 2 + 1,
                at_ms: focus.at_ms - i * 2000 + 500,
                kind: Kind::Request,
                subject: "sync".into(),
                host: Some("relay.invalid".into()),
                job_id: Some("job-2".into()),
                ..Observation::default()
            });
        }
        prior.push(Observation {
            id: 20,
            at_ms: focus.at_ms - 30_000,
            kind: Kind::Request,
            subject: "sync".into(),
            host: Some("other.invalid".into()),
            job_id: Some("job-1".into()),
            ..Observation::default()
        });

        let (features, meta) = summarize("workstation-a", 1, &prior, &focus);
        assert!(meta.has_same_job_retry);
        assert!(!meta.has_matching_host_link);
        // 6 retries of job-1 are at 2s, 4s, 6s, 8s, 10s, 12s (all within 15s and 60s).
        let expected_count_6 = (7.0_f32).log2() / (33.0_f32).log2();
        let expected_min_age = (1.0_f32 + 2.0).log2() / 12.0;
        let expected_spacing = (1.0_f32 + 2.0).log2() / 12.0;
        let expected_other_1 = (2.0_f32).log2() / (33.0_f32).log2();
        assert!((features.same_tool_host_requests_15s - expected_count_6).abs() < 1e-6);
        assert!((features.same_tool_host_requests_60s - expected_count_6).abs() < 1e-6);
        assert!((features.closest_same_tool_host_age - expected_min_age).abs() < 1e-6);
        assert!((features.mean_same_tool_host_interval - expected_spacing).abs() < 1e-6);
        assert!((features.same_tool_other_host_requests_10m - expected_other_1).abs() < 1e-6);
    }
}
