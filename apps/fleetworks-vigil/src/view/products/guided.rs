//! Discovery reads the same filtered arrivals as Vigil Studio. A historical
//! match is a lead, independent of the decision recorded on an observation.
use fleetworks_contracts::watch::{nonempty, Kind, Observation as Record, WindowReply};
use fleetworks_ui::discovery::{self, Observation};
use rune::{El, Tx};

use super::{note, stack, Product, Screen, WatchState};
use crate::view::kit;

pub(super) const TAB: &str = "watch-guided-discovery";
const LIMIT: usize = 256;

fn window<'a>(rows: impl Iterator<Item = &'a Record>) -> impl Iterator<Item = &'a Record> {
    // Input is newest arrival first. A coverage gap is not an activity sample.
    rows.take(LIMIT)
        .filter(|r| r.id != 0 && r.kind != Kind::Gap)
}

fn retained(reply: &WindowReply, warnings_only: bool) -> impl Iterator<Item = &Record> {
    window(
        reply
            .snapshot
            .observations
            .iter()
            .rev()
            .filter(move |r| !warnings_only || r.warning.is_some()),
    )
}

pub(super) fn continuous(previous: &WindowReply, next: &WindowReply, warnings_only: bool) -> bool {
    let Some(anchor) = retained(previous, warnings_only).next() else {
        return false;
    };
    retained(next, warnings_only)
        .any(|r| r.id == anchor.id && r.kind == anchor.kind && r.at_ms == anchor.at_ms)
}

fn observation(record: &Record) -> Observation {
    let subject = (!record.subject.is_empty()).then_some(record.subject.as_str());
    // Keep identifier domains separate. An interface cannot identify an app
    // or a destination, even if a legacy record has an unrelated host field.
    let (kind, identity) = match record.kind {
        Kind::Request => (
            "Send attempt",
            nonempty(&record.host).map(|host| format!("Request host · {host}")),
        ),
        Kind::File => ("File revision", subject.map(|s| format!("File · {s}"))),
        Kind::Removed => ("Removal", subject.map(|s| format!("File · {s}"))),
        Kind::Interface => ("Interface", subject.map(|s| format!("Interface · {s}"))),
        Kind::Socket => (
            "Socket",
            nonempty(&record.app).map(|app| format!("Socket app · {app}")),
        ),
        Kind::Lookup => ("Lookup", None),
        Kind::Gap => ("Coverage gap", None),
    };
    let value = (record.kind == Kind::Interface
        && (1..=3_600_000).contains(&record.duration_ms)
        && record.duration_ms <= record.at_ms)
        .then(|| record.sent as f64 * 1000.0 / record.duration_ms as f64);
    let detail = match value {
        Some(rate) => format!("{rate:.1} B/s sent over {} ms", record.duration_ms),
        None if record.kind == Kind::Request => "Registered attempt · Outcome unknown".into(),
        None => format!("{:.120}", record.detail),
    };
    Observation {
        id: record.id.to_string(),
        label: format!("#{} · {:.64}", record.id, subject.unwrap_or(kind)),
        kind: kind.into(),
        detail,
        at_ms: i64::try_from(record.at_ms).ok().filter(|ms| *ms > 0),
        identity,
        value,
        evidence: discovery::Evidence::Vigil,
    }
}

fn active(state: &WatchState) -> bool {
    state.screen == Screen::Patterns
        && state.studio.product == Product::Discovery
        && state.confirmation.is_none()
        && state.reply.is_some()
        && !state.stale()
}

fn source(state: &WatchState, key: &str) -> Option<u64> {
    if !active(state) {
        return None;
    }
    let id = key.parse::<u64>().ok()?;
    let reply = state.reply.as_ref()?;
    let records = &reply.snapshot.observations;
    if records.iter().filter(|r| r.id == id).count() != 1 {
        return None;
    }
    // Recheck the current window, including the active filter. An exact
    // response for a previously viewed record must never expand this scope.
    retained(reply, state.warnings_only)
        .any(|r| r.id == id)
        .then_some(id)
}

fn investigate(state: &mut WatchState, key: &str, tx: &mut Tx) {
    if let Some(id) = source(state, key) {
        let opener = match tx.focused() {
            Some("discovery-match-source") => "discovery-match-source",
            _ => "discovery-source",
        };
        state.investigate(id, opener.into(), tx);
    }
}

// Resolve only explicit choices against the same filtered and authorized
// window used by the evidence inspector. A displayed gap cannot anchor a route.
pub(super) fn selected(state: &WatchState) -> Option<&Record> {
    let id = source(state, state.studio.discovery.selected_id()?)?;
    retained(state.reply.as_ref()?, state.warnings_only).find(|r| r.id == id)
}

pub(super) fn view(state: &WatchState, rows: &[&Record], width: f32) -> El {
    let samples = window(rows.iter().copied()).map(observation).collect();
    let scope = note(format!(
        "Latest {} matching arrivals · Gaps excluded · Only measured interfaces have a send rate",
        rows.len().min(LIMIT)
    ));
    let patterns = discovery::view::<WatchState>(
        &state.studio.discovery,
        samples,
        width,
        &kit(),
        |s| active(s).then_some(&mut s.studio.discovery),
        investigate,
    );
    if width < 720.0 {
        stack().child(patterns).child(scope)
    } else {
        stack().child(scope).child(patterns)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use fleetworks_contracts::watch::{Snapshot, WindowReply};

    use super::*;

    #[test]
    fn interface_samples_keep_zero_separate_from_missing_and_never_imply_a_host() {
        let mut sample = Record {
            id: 8,
            kind: Kind::Interface,
            subject: "test0".into(),
            host: Some("unrelated.invalid".into()),
            at_ms: 50_000,
            ..Default::default()
        };
        assert_eq!(observation(&sample).value, None);
        assert_eq!(
            observation(&sample).identity.as_deref(),
            Some("Interface · test0")
        );
        sample.duration_ms = 5000;
        assert_eq!(observation(&sample).value, Some(0.0));
        sample.sent = 4000;
        assert_eq!(observation(&sample).value, Some(800.0));
    }

    #[test]
    fn drill_down_rechecks_filter_expiry_and_window_even_when_an_exact_record_exists() {
        let observations = (1..=257)
            .map(|id| Record {
                id,
                kind: Kind::Request,
                warning: (id == 2).then(|| "Review".into()),
                ..Default::default()
            })
            .collect();
        let mut state = WatchState {
            screen: Screen::Patterns,
            reply: Some(WindowReply {
                owned: false,
                maintenance: false,
                snapshot: Snapshot {
                    observations,
                    ..Default::default()
                },
                exact: Some(Record {
                    id: 1,
                    kind: Kind::Request,
                    ..Default::default()
                }),
            }),
            ..Default::default()
        };
        state.studio.product = Product::Discovery;
        let previous = state.reply.as_ref().unwrap();
        let mut next = WindowReply {
            owned: previous.owned,
            maintenance: previous.maintenance,
            snapshot: previous.snapshot.clone(),
            exact: None,
        };
        next.snapshot.observations.push(Record {
            id: 258,
            kind: Kind::Request,
            ..Default::default()
        });
        assert!(continuous(previous, &next, false));
        next.snapshot.observations.retain(|r| r.id == 258);
        assert!(!continuous(previous, &next, false));
        assert_eq!(source(&state, "1"), None);
        assert_eq!(source(&state, "257"), Some(257));
        state.warnings_only = true;
        assert_eq!(source(&state, "257"), None);
        assert_eq!(source(&state, "2"), Some(2));
        state.read_at = Some(Instant::now() - crate::MAX_AGE);
        assert_eq!(source(&state, "2"), None);
    }
}
