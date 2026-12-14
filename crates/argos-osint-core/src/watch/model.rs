//! Watch's read-only action policy. Each step pools an unordered set of
//! observations from one age range. A GRU processes those sets oldest first,
//! then the focus event. A score never authorizes a tool or creates a warning.

use std::sync::LazyLock;

use fleetworks_contracts::watch::{Action, Kind, Observation};
use serde::Deserialize;

pub const VERSION: &str = "watch-event-gru-v1";
const WIDTH: usize = 12;
const ACTIONS: [Action; 7] = [
    Action::FileHistory,
    Action::LinkHost,
    Action::Baseline,
    Action::Applications,
    Action::Destination,
    Action::ReviewJob,
    Action::Wait,
];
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

fn present(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|s| !s.is_empty())
}

fn features(event: &Observation, focus: &Observation, current: bool) -> [f32; FEATURES.len()] {
    let duration = event.duration_ms as f32 / 1000.0;
    let age = focus.at_ms.saturating_sub(event.at_ms) as f32 / 1000.0;
    let same = |a: &Option<String>, b: &Option<String>| !current && present(a) && a == b;
    let flag = |on: bool| f32::from(u8::from(on));
    [
        flag(event.kind == Kind::File),
        flag(event.kind == Kind::Removed),
        flag(event.kind == Kind::Interface),
        flag(event.kind == Kind::Socket),
        flag(event.kind == Kind::Request),
        flag(event.kind == Kind::Gap),
        flag(event.kind == Kind::Lookup),
        flag(present(&event.host)),
        flag(present(&event.ip)),
        flag(present(&event.sha256)),
        flag(present(&event.app)),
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

impl Model {
    fn load(bytes: &[u8]) -> Option<Self> {
        let model: Self = serde_json::from_slice(bytes).ok()?;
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
        valid.then_some(model)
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

    fn logits(&self, previous: &[Observation], focus: &Observation) -> [f32; ACTIONS.len()] {
        // Use monotonic arrival order to truncate. Never use a later wall-clock
        // observation even if it arrived before a delayed focus record.
        let mut sets = [[0.0; WIDTH]; 5];
        let mut sizes = [0_u8; 5];
        let mut append = |i: usize, event: &Observation| {
            if sizes[i] < 8 {
                sizes[i] += 1;
                let values = features(event, focus, i == 4);
                for (sum, weights) in sets[i].iter_mut().zip(&self.weights.event) {
                    *sum += affine(weights, &values).tanh();
                }
            }
        };
        for event in previous.iter().rev().take(32) {
            match focus.at_ms.checked_sub(event.at_ms) {
                Some(0..=15_000) => append(3, event),
                Some(15_001..=60_000) => append(2, event),
                Some(60_001..=600_000) => append(1, event),
                Some(600_001..=3_600_000) => append(0, event),
                _ => {}
            }
        }
        append(4, focus);
        let mut state = [0.0; WIDTH];
        for (set, size) in sets.into_iter().zip(sizes) {
            let scale = f32::from(size.max(1)).sqrt().recip();
            state = self.step(set.map(|v| v * scale), state);
        }
        self.weights.out.each_ref().map(|w| affine(w, &state))
    }
}

/// Rank intersected local candidates, retaining Wait even if the caller
/// omitted it. Missing weights and low confidence fail closed to Wait.
pub fn rank(history: &[Observation], eligible: &[Action]) -> Vec<Action> {
    let (Some((focus, prior)), Some(model)) = (history.split_last(), POLICY.as_ref()) else {
        return vec![Action::Wait];
    };
    let permitted = focus.eligible();
    let logits = model.logits(prior, focus);
    let mut ranked: Vec<_> = ACTIONS
        .into_iter()
        .zip(logits)
        .filter(|(a, _)| *a == Action::Wait || (eligible.contains(a) && permitted.contains(a)))
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let best = ranked[0].1;
    let confidence = ranked
        .iter()
        .map(|(_, score)| (score - best).exp())
        .sum::<f32>()
        .recip();
    if confidence < model.threshold {
        ranked.sort_by_key(|(a, _)| *a != Action::Wait);
    }
    ranked.into_iter().map(|(action, _)| action).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Probe {
        events: Vec<Observation>,
        logits: [f32; ACTIONS.len()],
        selected: Action,
    }

    fn probes() -> Vec<Probe> {
        serde_json::from_slice(include_bytes!("model/probes.json")).expect("Python Watch fixtures")
    }

    #[test]
    fn exported_observations_reproduce_cpu_scores_and_selections() {
        let model = POLICY.as_ref().expect("bundled Watch policy");
        let cases = probes();
        assert_eq!(cases.len(), ACTIONS.len());
        for (probe, action) in cases.iter().zip(ACTIONS) {
            let (focus, prior) = probe.events.split_last().expect("focus record");
            assert_eq!(action, probe.selected);
            let ranked = rank(&probe.events, &focus.eligible());
            assert_eq!(ranked[0], action);
            assert!(ranked.iter().all(|a| focus.eligible().contains(a)));
            for (actual, expected) in model.logits(prior, focus).into_iter().zip(probe.logits) {
                assert!(
                    (actual - expected).abs() < 0.0001,
                    "{action:?}: {actual} vs {expected}"
                );
            }
        }
    }

    #[test]
    fn caller_cannot_inject_actions_or_bypass_abstention() {
        assert_eq!(rank(&[], &ACTIONS), [Action::Wait]);
        let events = &probes()[0].events;
        assert_eq!(
            rank(events, &[Action::Baseline, Action::LinkHost]),
            [Action::Wait]
        );
        assert_eq!(rank(events, &[Action::FileHistory; 3]).len(), 2);
        assert!(Model::load(b"{}").is_none());
    }

    #[test]
    fn future_evidence_and_warning_text_never_reach_features() {
        let model = POLICY.as_ref().expect("bundled policy");
        let mut events = probes().remove(0).events;
        let mut focus = events.pop().expect("focus");
        let cutoff = model.logits(&[], &focus);
        focus.warning = Some("untrusted warning".to_owned());
        focus.detail = "untrusted details".to_owned();
        focus.reviewed = true;
        for row in &mut events {
            row.at_ms = focus.at_ms + 1;
        }
        assert_eq!(cutoff, model.logits(&events, &focus));
    }
}
