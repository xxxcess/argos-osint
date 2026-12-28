//! Project completed broker commands into content-free cloud events. No extra
//! collector, status request or lease renewal is needed for the visualization.
use fleetworks_contracts::watch::{Command, Kind, Snapshot};
use tokio::sync::mpsc;

use crate::cloud::Signal;

pub(super) const CAPACITY: usize = 16;

pub(super) struct Event {
    pub signal: Signal,
    pub label: &'static str,
    pub units: u64,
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
        if units > 0 {
            // Never backpressure a window or delay a lease pulse for graphics.
            let _ = self.events.try_send(Event {
                signal,
                label,
                units,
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
        let (mut decisions, mut warnings) = (0, 0);
        // Use a fixed cutoff across this batch. The newest row may come first.
        for row in snapshot.observations.iter().filter(|row| row.id > after) {
            self.newest = self.newest.max(row.id);
            match row.kind {
                Kind::File | Kind::Removed => files += 1,
                Kind::Socket | Kind::Interface | Kind::Request => network += 1,
                Kind::Gap => gaps += 1,
                Kind::Lookup => lookups += 1,
            }
            decisions += u64::from(row.decision.is_some());
            warnings += u64::from(row.warning.is_some() && !row.reviewed);
        }
        self.emit(Signal::Transfer, "File activity observed", files);
        self.emit(Signal::Transfer, "Network activity observed", network);
        self.emit(Signal::Process, "Lookup results recorded", lookups);
        self.emit(Signal::Aggregate, "Decisions recorded", decisions);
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
