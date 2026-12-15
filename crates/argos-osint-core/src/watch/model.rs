//! Watch's read-only action policy. Each step pools an unordered set of
//! observations from one age range. A GRU processes those sets oldest first,
//! then the focus event. A score never authorizes a tool or creates a warning.

use std::sync::LazyLock;

use fleetworks_contracts::watch::nonempty;
use fleetworks_contracts::watch::Action;
use fleetworks_contracts::watch::InferenceCoverage;
use fleetworks_contracts::watch::InferenceReason;
use fleetworks_contracts::watch::InferenceReceipt;
use fleetworks_contracts::watch::InferenceScores;
use fleetworks_contracts::watch::Kind;
use fleetworks_contracts::watch::Observation;
use serde::Deserialize;
use sha2::Digest;
use sha2::Sha256;

pub const VERSION: &str = "watch-event-gru-v1";
const FEATURE_SCHEMA: &str = "watch-event-features-v1";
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Weights {
    event: [[f32; FEATURES.len() + 1]; WIDTH],
    gates: [[f32; WIDTH * 2 + 1]; WIDTH * 2],
    state: [[f32; WIDTH * 2 + 1]; WIDTH],
    out: [[f32; WIDTH + 1]; ACTIONS.len()],
}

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
static POLICY: LazyLock<Option<Model>> =
    LazyLock::new(|| Model::load(include_bytes!("model/v1.json")));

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

/// Rank intersected local candidates, retaining Wait even if the caller
/// omitted it. Missing weights and low confidence fail closed to Wait.
pub(super) fn rank(
    previous: &[Observation],
    focus: &Observation,
    eligible: &[Action],
) -> (Vec<Action>, InferenceReceipt) {
    rank_with_model(previous, focus, eligible, POLICY.as_ref())
}

fn rank_with_model(
    previous: &[Observation],
    focus: &Observation,
    eligible: &[Action],
    model: Option<&Model>,
) -> (Vec<Action>, InferenceReceipt) {
    let permitted = focus.eligible();
    let mask = ACTIONS.iter().enumerate().fold(0, |mask, (i, action)| {
        if *action == Action::Wait || (eligible.contains(action) && permitted.contains(action)) {
            mask | (1 << i)
        } else {
            mask
        }
    });
    let history = retain(previous, focus);
    let mut receipt = InferenceReceipt {
        version: 1,
        feature_schema: FEATURE_SCHEMA.into(),
        checkpoint_sha256: model.map(|model| model.checkpoint_sha256.clone()),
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
        receipt.reason = InferenceReason::ModelUnavailable;
        return (vec![Action::Wait], receipt);
    };
    let mut ranked: Vec<_> = ACTIONS
        .into_iter()
        .zip(model.logits(&history, focus))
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
    receipt.scores = Some(InferenceScores {
        top_action,
        top_logit_millionths: (best * MILLION).round() as i32,
        runner_up_margin_millionths: ((best - ranked[1].1) * MILLION).round() as i32,
        confidence_millionths: (confidence * MILLION).round() as u32,
        threshold_millionths: (model.threshold * MILLION).round() as u32,
    });
    receipt.reason = if confidence < model.threshold {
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
    use std::fs::File;
    use std::io::BufRead;
    use std::io::BufReader;
    use std::time::Instant;

    #[derive(Deserialize)]
    struct Probe {
        events: Vec<Observation>,
        logits: [f32; ACTIONS.len()],
        selected: Action,
    }

    #[derive(Deserialize)]
    struct ReplayManifest {
        schema: String,
        cases: usize,
        legacy_cases: usize,
        legacy_sha256: String,
        checkpoint_sha256: String,
    }

    #[derive(Deserialize)]
    struct ReplayCase {
        case_id: String,
        caller_eligible: Vec<Action>,
        eligible_mask: u8,
        #[serde(flatten)]
        probe: Probe,
    }

    fn probes() -> Vec<Probe> {
        serde_json::from_slice(include_bytes!("model/probes.json")).expect("Python Watch fixtures")
    }

    #[test]
    #[ignore = "requires JSONL exported with tools/watch-trainer/train.py --native-replay"]
    fn native_replay_parity() {
        let path = env::var_os("FLEETWORKS_VIGIL_REPLAY").expect("native replay JSONL path");
        let mut lines = BufReader::new(File::open(path).expect("open replay JSONL")).lines();
        let header = lines
            .next()
            .expect("replay manifest")
            .expect("read manifest");
        let manifest: ReplayManifest = serde_json::from_str(&header).expect("parse manifest");
        let cold_start = Instant::now();
        let model = POLICY.as_ref().expect("bundled policy");
        let cold_ns = cold_start.elapsed().as_nanos();
        assert_eq!(manifest.schema, "watch-native-replay-v1");
        assert_eq!(manifest.checkpoint_sha256, model.checkpoint_sha256);
        assert_eq!(manifest.legacy_cases, 1600);
        assert_eq!(
            manifest.legacy_sha256,
            "6345b8c188a4404e555eb4e1f30fff70360deacbc1783f24207fdb7cb07d7648"
        );

        let mut processed = 0;
        let mut timings = Vec::new();
        let mut max_logit_difference = 0.0_f32;
        for line in lines {
            let case: ReplayCase = serde_json::from_str(&line.expect("read native replay row"))
                .expect("parse native replay row");
            let (focus, prior) = case.probe.events.split_last().expect("focus record");
            let start = Instant::now();
            let (ranked, receipt) = rank(prior, focus, &case.caller_eligible);
            if case.eligible_mask.count_ones() > 1 {
                timings.push(start.elapsed().as_nanos());
            }
            assert_eq!(
                receipt.eligible_mask, case.eligible_mask,
                "{}",
                case.case_id
            );
            assert_eq!(ranked[0], case.probe.selected, "{}", case.case_id);
            for (actual, expected) in model
                .logits(&retain(prior, focus), focus)
                .into_iter()
                .zip(case.probe.logits)
            {
                let difference = (actual - expected).abs();
                assert!(
                    difference < 0.0001,
                    "{}: {actual} vs {expected}",
                    case.case_id
                );
                max_logit_difference = max_logit_difference.max(difference);
            }
            processed += 1;
        }
        assert_eq!(processed, manifest.cases);
        assert!(processed > manifest.legacy_cases);
        assert!(!timings.is_empty());
        timings.sort_unstable();
        let percentile = |p: usize| timings[(p * timings.len()).div_ceil(100) - 1];
        println!(
            "{} {} debug_assertions={} cases={processed} max_logit_difference={max_logit_difference:.8} policy_init_ns={cold_ns} warm_multi_choice_cases={} warm_rank_wall_ns_p50={} p95={} p99={}",
            env::consts::OS,
            env::consts::ARCH,
            cfg!(debug_assertions),
            timings.len(),
            percentile(50),
            percentile(95),
            percentile(99),
        );
    }

    #[test]
    fn exported_observations_reproduce_cpu_scores_and_selections() {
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
    fn reports_model_wait_confidence_fallback_and_unavailable_separately() {
        let cases = probes();
        let (focus, prior) = cases[0].events.split_last().unwrap();
        let mut model = Model::load(include_bytes!("model/v1.json")).unwrap();
        model.weights.out = [[0.0; WIDTH + 1]; ACTIONS.len()];

        model.threshold = 0.5;
        let (ranked, receipt) = rank_with_model(prior, focus, &focus.eligible(), Some(&model));
        assert_eq!(ranked[0], Action::FileHistory);
        assert_eq!(receipt.reason, InferenceReason::ModelSelected);
        let scores = receipt.scores.unwrap();
        assert_eq!(scores.runner_up_margin_millionths, 0);
        assert_eq!(scores.confidence_millionths, scores.threshold_millionths);

        model.weights.out[0][WIDTH] = 0.25;
        model.threshold = 0.75;

        let (ranked, receipt) = rank_with_model(prior, focus, &focus.eligible(), Some(&model));
        assert_eq!(ranked[0], Action::Wait);
        assert_eq!(receipt.reason, InferenceReason::LowConfidence);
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
        assert!(receipt.scores.is_none());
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
            Some("ec42f91af66e82940ade563b378bc36be6580dae858c1c338dee4925f1176fbd")
        );
        let json = serde_json::to_string(&receipt).unwrap();
        assert!(json.len() < 768, "{} bytes", json.len());
        assert!(!json.contains("private-tool"));
        assert!(!json.contains("private-job"));
        assert!(!json.contains("host.invalid"));
    }
}
