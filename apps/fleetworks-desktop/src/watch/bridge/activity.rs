//! Project completed broker commands into content-free cloud events. No extra
//! collector, status request or lease renewal is needed for the visualization.
use fleetworks_contracts::watch::{Command, InferenceReason, Kind, Snapshot};
use tokio::sync::mpsc;

use crate::cloud::Signal;
use crate::telemetry::LiveDecision;

pub(super) const CAPACITY: usize = 16;

pub(super) struct Event {
    pub signal: Signal,
    pub label: &'static str,
    pub units: u64,
    pub details: Vec<LiveDecision>,
}

pub(super) struct Trace<'a> {
    events: &'a mpsc::Sender<Event>,
    active: bool,
    newest: u64,
}

impl<'a> Trace<'a> {
    pub(super) fn new(events: &'a mpsc::Sender<Event>) -> Self {
        Self {
            events,
            active: false,
            newest: 0,
        }
    }

    fn emit(&self, signal: Signal, label: &'static str, units: u64) {
        self.emit_batch(signal, label, units, Vec::new());
    }

    fn emit_batch(
        &self,
        signal: Signal,
        label: &'static str,
        units: u64,
        details: Vec<LiveDecision>,
    ) {
        if units > 0 {
            // Never backpressure a window or delay a lease pulse for graphics.
            let _ = self.events.try_send(Event {
                signal,
                label,
                units,
                details,
            });
        }
    }

    pub(super) fn failed(&self) {
        self.emit(Signal::Warning, "Vigil request failed", 1);
    }

    pub(super) fn finish(&mut self, confirmed: bool) {
        if std::mem::take(&mut self.active) {
            if confirmed {
                self.emit(Signal::Verified, "Monitoring stopped", 1);
            } else {
                self.emit(Signal::Warning, "Monitoring interrupted", 1);
            }
        }
    }

    pub(super) fn observe(&mut self, command: &Command, snapshot: &Snapshot, owned: bool) {
        if owned && snapshot.enabled {
            if !self.active {
                self.active = true;
                self.emit(Signal::Process, "Monitoring started", 1);
            }
            // The rolling snapshot can include retained rows from older sessions.
            // Without a boundary, never infer that such rows just arrived.
            if let Some(boundary) = snapshot.session_after_id {
                self.observe_batch(snapshot, boundary.max(self.newest));
            }
        } else {
            self.finish(matches!(command, Command::WindowStop { .. }) && !snapshot.enabled);
        }

        // A manual check can also run on retained history while sampling is off.
        match command {
            Command::RecheckCorrelation { id }
                if snapshot
                    .correlation_recheck
                    .as_ref()
                    .is_some_and(|check| check.observation_id == *id) =>
            {
                self.emit(Signal::Aggregate, "Correlation rechecked", 1);
            }
            Command::Run { .. } if snapshot.result.is_some() => {
                self.emit(Signal::Process, "Observation checked", 1);
            }
            _ => {}
        }
    }

    fn observe_batch(&mut self, snapshot: &Snapshot, after: u64) {
        let (mut files, mut network, mut gaps, mut lookups) = (0, 0, 0, 0);
        let (mut waiting, mut unavailable, mut warnings) = (0, 0, 0);
        let mut decisions = Vec::new();
        // Use a fixed cutoff across this batch. The newest row may come first.
        for row in snapshot.observations.iter().filter(|row| row.id > after) {
            self.newest = self.newest.max(row.id);
            match row.kind {
                Kind::File | Kind::Removed => files += 1,
                Kind::Socket | Kind::Interface | Kind::Request => network += 1,
                Kind::Gap => gaps += 1,
                Kind::Lookup => lookups += 1,
            }
            if let Some(decision) = &row.decision {
                match decision.inference.as_ref().map(|receipt| receipt.reason) {
                    Some(InferenceReason::WaitOnlyEligible) => waiting += 1,
                    Some(InferenceReason::ModelUnavailable) => unavailable += 1,
                    _ => decisions.push((row.id, decision)),
                }
            }
            warnings += u64::from(row.warning.is_some() && !row.reviewed);
        }
        self.emit(Signal::Transfer, "File activity observed", files);
        self.emit(Signal::Transfer, "Network activity observed", network);
        self.emit(Signal::Process, "Lookup results recorded", lookups);
        // Preserve the aggregate even when the rolling snapshot exceeds the
        // detail budget. Project only typed scores, never observation text.
        decisions.sort_unstable_by_key(|(id, _)| *id);
        let mut details: Vec<_> = decisions
            .iter()
            .rev()
            .filter_map(|(id, choice)| super::decision::project(*id, choice))
            .take(CAPACITY)
            .collect();
        details.reverse();
        self.emit_batch(
            Signal::Aggregate,
            "Decisions recorded",
            decisions.len() as u64,
            details,
        );
        self.emit(Signal::Aggregate, "Only waiting was eligible", waiting);
        self.emit(Signal::Warning, "Policy unavailable, waiting", unavailable);
        self.emit(Signal::Warning, "Coverage gaps", gaps);
        self.emit(Signal::Warning, "New warnings", warnings);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fleetworks_contracts::watch::{Decision, Observation};

    fn row(id: u64, kind: Kind) -> Observation {
        Observation {
            id,
            kind,
            subject: "private".into(),
            ..Observation::default()
        }
    }

    #[test]
    fn only_new_owned_observations_emit_and_empty_pulses_stay_quiet() {
        let (tx, mut rx) = mpsc::channel(CAPACITY);
        let mut trace = Trace::new(&tx);
        let mut snapshot = Snapshot {
            enabled: true,
            session_after_id: Some(20),
            observations: vec![
                Observation {
                    warning: Some("private".into()),
                    decision: Some(Decision::default()),
                    ..row(23, Kind::Socket)
                },
                row(22, Kind::Removed),
                row(21, Kind::File),
                row(20, Kind::Gap),
            ],
            ..Snapshot::default()
        };
        trace.observe(&Command::Status, &snapshot, false);
        assert!(rx.try_recv().is_err());
        let pulse = Command::WindowPulse { lease: 7 };
        trace.observe(&pulse, &snapshot, true);
        trace.observe(&pulse, &snapshot, true);
        for expected in [
            ("Monitoring started", 1),
            ("File activity observed", 2),
            ("Network activity observed", 1),
            ("Decisions recorded", 1),
            ("New warnings", 1),
        ] {
            let event = rx.try_recv().unwrap();
            assert_eq!((event.label, event.units), expected);
        }
        assert!(rx.try_recv().is_err());
        snapshot.observations.insert(0, row(24, Kind::Gap));
        trace.observe(&pulse, &snapshot, true);
        assert!(matches!(rx.try_recv().unwrap().signal, Signal::Warning));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn missing_boundary_and_lease_changes_cannot_replay_history() {
        let (tx, mut rx) = mpsc::channel(CAPACITY);
        let mut trace = Trace::new(&tx);
        let mut snapshot = Snapshot {
            enabled: true,
            observations: vec![row(10, Kind::File)],
            ..Snapshot::default()
        };
        trace.observe(&Command::WindowPulse { lease: 1 }, &snapshot, true);
        assert_eq!(rx.try_recv().unwrap().label, "Monitoring started");
        assert!(rx.try_recv().is_err());
        snapshot.enabled = false;
        trace.observe(&Command::WindowStop { lease: 1 }, &snapshot, false);
        assert_eq!(rx.try_recv().unwrap().label, "Monitoring stopped");
        snapshot.enabled = true;
        snapshot.session_after_id = Some(10);
        trace.observe(&Command::WindowPulse { lease: 2 }, &snapshot, true);
        trace.finish(false);
        assert_eq!(rx.try_recv().unwrap().label, "Monitoring started");
        assert_eq!(rx.try_recv().unwrap().label, "Monitoring interrupted");
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_full_graphics_queue_never_blocks_or_replays_dropped_batches() {
        let (tx, mut rx) = mpsc::channel(1);
        let mut trace = Trace::new(&tx);
        let snapshot = Snapshot {
            enabled: true,
            session_after_id: Some(0),
            observations: vec![row(1, Kind::File)],
            ..Snapshot::default()
        };
        let command = Command::WindowPulse { lease: 1 };
        trace.observe(&command, &snapshot, true);
        assert_eq!(rx.try_recv().unwrap().label, "Monitoring started");
        trace.observe(&command, &snapshot, true);
        assert!(rx.try_recv().is_err());
    }
}

#[cfg(test)]
mod decision_tests {
    use super::*;
    use fleetworks_contracts::watch::{
        Action, Decision, InferenceCompetition, InferenceReceipt, InferenceScores, Observation,
    };

    fn recorded(id: u64, reason: InferenceReason) -> Observation {
        let fallback = matches!(
            reason,
            InferenceReason::ModelUnavailable | InferenceReason::WaitOnlyEligible
        );
        let guarded = reason == InferenceReason::LowConfidence;
        let mut ranked = vec![Action::Baseline, Action::Applications, Action::Wait];
        if fallback {
            ranked = vec![Action::Wait];
        } else if guarded {
            ranked.rotate_right(1);
        }
        Observation {
            id,
            kind: Kind::Interface,
            subject: "private interface".into(),
            detail: "private details".into(),
            decision: Some(Decision {
                selected: ranked[0],
                ranked,
                model: "private metadata".into(),
                result: "private result".into(),
                related: vec![999_999_999],
                inference: Some(InferenceReceipt {
                    version: 1,
                    cutoff_id: id,
                    reason,
                    eligible_mask: if reason == InferenceReason::WaitOnlyEligible {
                        64
                    } else {
                        76
                    },
                    scores: (!fallback).then_some(InferenceScores {
                        top_action: Action::Baseline,
                        confidence_millionths: if guarded { 450_000 } else { 600_000 },
                        threshold_millionths: 500_000,
                        competition: Some(InferenceCompetition {
                            runner_up_action: Action::Applications,
                            runner_up_confidence_millionths: if guarded {
                                350_000
                            } else {
                                250_000
                            },
                            wait_confidence_millionths: if guarded { 200_000 } else { 150_000 },
                        }),
                        ..InferenceScores::default()
                    }),
                    ..InferenceReceipt::default()
                }),
            }),
            ..Observation::default()
        }
    }

    #[test]
    fn owned_competitions_are_ordered_private_and_emitted_once() {
        let (tx, mut rx) = mpsc::channel(CAPACITY);
        let mut trace = Trace::new(&tx);
        let snapshot = Snapshot {
            enabled: true,
            session_after_id: Some(50),
            observations: vec![
                recorded(52, InferenceReason::LowConfidence),
                recorded(51, InferenceReason::ModelSelected),
                recorded(50, InferenceReason::LowConfidence),
            ],
            ..Snapshot::default()
        };
        trace.observe(&Command::Status, &snapshot, false);
        assert!(rx.try_recv().is_err());
        let pulse = Command::WindowPulse { lease: 15 };
        trace.observe(&pulse, &snapshot, true);
        trace.observe(&pulse, &snapshot, true);
        let mut live = Vec::new();
        while let Ok(event) = rx.try_recv() {
            live.extend(event.details);
        }
        assert_eq!(live.len(), 2);
        assert!(live.iter().all(LiveDecision::is_valid));
        assert!(!format!("{live:?}").contains("private"));
        assert!(!format!("{live:?}").contains("999999999"));
        let selected = &live[0];
        assert_eq!(
            selected.options,
            ["Compare traffic", "Profile applications"]
        );
        assert_eq!(selected.before, Some([0.60, 0.25]));
        assert_eq!(selected.winner, 0);
        let guarded = &live[1];
        assert_eq!(guarded.options, ["Compare traffic", "Wait for evidence"]);
        assert_eq!(guarded.before, Some([0.45, 0.20]));
        assert_eq!(guarded.initial, Some(0));
        assert_eq!(guarded.winner, 1);
        assert_eq!(guarded.after, None);
        assert!(guarded.story[1].contains("Profile applications"));
        assert!(guarded.story[1].contains("35.00%"));
        assert!(guarded.influence.contains("50.00%"));
    }

    #[test]
    fn older_receipts_fallbacks_and_manual_checks_never_invent_new_scores() {
        let (tx, mut rx) = mpsc::channel(CAPACITY);
        let mut trace = Trace::new(&tx);
        let mut old = recorded(1, InferenceReason::ModelSelected);
        old.decision
            .as_mut()
            .unwrap()
            .inference
            .as_mut()
            .unwrap()
            .scores
            .as_mut()
            .unwrap()
            .competition = None;
        let snapshot = Snapshot {
            enabled: true,
            session_after_id: Some(0),
            result: Some("private recheck".into()),
            observations: vec![
                old,
                recorded(2, InferenceReason::WaitOnlyEligible),
                recorded(3, InferenceReason::ModelUnavailable),
            ],
            ..Snapshot::default()
        };
        trace.observe(
            &Command::Run {
                id: 1,
                action: Action::Baseline,
            },
            &snapshot,
            true,
        );
        let mut labels = Vec::new();
        while let Ok(event) = rx.try_recv() {
            assert!(event.details.is_empty());
            labels.push(event.label);
        }
        assert!(labels.contains(&"Only waiting was eligible"));
        assert!(labels.contains(&"Policy unavailable, waiting"));
        assert!(labels.contains(&"Observation checked"));
    }
}
