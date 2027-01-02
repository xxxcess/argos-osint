//! Ephemeral file→request index. Only IDs are candidates; the caller must
//! resolve them in the same owner scope and verify the actual observation.
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;

use fleetworks_contracts::watch::{Kind, Observation};

use super::model::summary::LINK_WINDOW_MS;

const SLOTS: usize = 2_171;
const WIDTH: usize = 30;
type Entry = [u8; WIDTH];

/// One index per capture epoch. Drop on stop, reset or source change.
/// Two independent per-instance keys prevent sharing host fingerprints.
pub struct FileHosts {
    keys: [RandomState; 2],
    entries: Box<[Entry]>,
    next: usize,
    sweep: usize,
}

const _: () = assert!(size_of::<FileHosts>() + SLOTS * WIDTH <= 64 * 1024);

impl Default for FileHosts {
    fn default() -> Self {
        Self {
            keys: [RandomState::new(), RandomState::new()],
            entries: vec![[0; WIDTH]; SLOTS].into_boxed_slice(),
            next: 0,
            sweep: 0,
        }
    }
}

fn host(row: &Observation) -> Option<&str> {
    row.host
        .as_deref()
        .map(|s| s.trim_end_matches('.'))
        .filter(|s| !s.is_empty())
}

fn timestamp(entry: &Entry) -> u64 {
    let mut bytes = [0; 8];
    bytes[..6].copy_from_slice(&entry[16..22]);
    u64::from_le_bytes(bytes)
}

pub(super) fn matches(file: &Observation, request: &Observation) -> bool {
    file.kind == Kind::File
        && request.kind == Kind::Request
        && file.id != 0
        && file.id < request.id
        && request
            .at_ms
            .checked_sub(file.at_ms)
            .is_some_and(|ms| ms <= LINK_WINDOW_MS)
        && host(file)
            .zip(host(request))
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
}

impl FileHosts {
    fn key(&self, row: &Observation) -> Option<[u8; 16]> {
        let value = host(row)?.to_ascii_lowercase();
        let mut key = [0; 16];
        for (bytes, hasher) in key.chunks_exact_mut(8).zip(&self.keys) {
            bytes.copy_from_slice(&hasher.hash_one(&value).to_le_bytes());
        }
        Some(key)
    }

    /// Record only after persistence succeeds. Consecutive bursts share
    /// two slots so one busy host cannot displace all other links.
    pub fn observe(&mut self, row: &Observation) {
        let stale = &mut self.entries[self.sweep];
        if row.at_ms.saturating_sub(timestamp(stale)) > LINK_WINDOW_MS {
            stale.fill(0);
        }
        self.sweep = (self.sweep + 1) % SLOTS;
        if row.kind != Kind::File || row.id == 0 || row.at_ms >= 1 << 48 {
            return;
        }
        let Some(key) = self.key(row) else { return };
        let last = (self.next + SLOTS - 1) % SLOTS;
        let prior = (last + SLOTS - 1) % SLOTS;
        if self.entries[last].starts_with(&key) && self.entries[prior].starts_with(&key) {
            self.next = last;
        }
        let entry = &mut self.entries[self.next];
        entry[..16].copy_from_slice(&key);
        entry[16..22].copy_from_slice(&row.at_ms.to_le_bytes()[..6]);
        entry[22..].copy_from_slice(&row.id.to_le_bytes());
        self.next = (self.next + 1) % SLOTS;
    }

    /// Return the most recent candidate ID only within the causal window.
    #[must_use]
    pub fn candidate(&self, row: &Observation) -> Option<u64> {
        if row.kind != Kind::Request {
            return None;
        }
        let key = self.key(row)?;
        let (older, newer) = self.entries.split_at(self.next);
        older
            .iter()
            .rev()
            .chain(newer.iter().rev())
            .find_map(|entry| {
                if !entry.starts_with(&key)
                    || row.at_ms.checked_sub(timestamp(entry))? > LINK_WINDOW_MS
                {
                    return None;
                }
                let id = u64::from_le_bytes(entry[22..].try_into().ok()?);
                (id != 0 && id < row.id).then_some(id)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: u64, kind: Kind, host: &str) -> Observation {
        Observation {
            id,
            at_ms: 1_800_000_000_000 + id,
            kind,
            host: Some(host.to_owned()),
            ..Observation::default()
        }
    }
    #[test]
    fn scope_expiry_order_and_churn() {
        let mut memory = FileHosts::default();
        let file = event(1, Kind::File, "Example.Invalid.");
        let mut query = event(4098, Kind::Request, "example.invalid");
        memory.observe(&file);
        for id in 2..=2049 {
            memory.observe(&event(id, Kind::File, &format!("{id}.invalid")));
        }
        query.at_ms = file.at_ms + LINK_WINDOW_MS;
        assert_eq!(memory.candidate(&query), Some(1));
        query.at_ms += 1;
        assert_eq!(memory.candidate(&query), None);
        query.at_ms = file.at_ms - 1;
        assert_eq!(memory.candidate(&query), None);
        query.at_ms = file.at_ms;
        query.id = 1;
        assert_eq!(memory.candidate(&query), None);
        query.id = 4098;
        for id in 2050..4098 {
            memory.observe(&event(id, Kind::File, &format!("{id}.invalid")));
        }
        assert_eq!(memory.candidate(&query), None);
        memory.observe(&file);
        for id in 2..10002 {
            memory.observe(&event(id, Kind::File, "burst.invalid"));
        }
        assert_eq!(memory.candidate(&query), Some(1));
        assert_eq!(FileHosts::default().candidate(&query), None);
    }

    #[cfg(fleetworks_distilled)]
    #[test]
    fn scoped_student_recovers_only_a_verified_file() {
        use crate::watch::evidence::observe_with_file;
        use fleetworks_contracts::watch::Action;
        let file = event(1, Kind::File, "first.invalid");
        let mut query = event(2050, Kind::Request, "first.invalid");
        let history: Vec<_> = (2..=2049)
            .map(|id| event(id, Kind::File, &format!("{id}.invalid")))
            .collect();
        observe_with_file(&history, &mut query, history.first(), &[]);
        assert_ne!(query.decision.take().unwrap().selected, Action::LinkHost);
        observe_with_file(&history, &mut query, Some(&file), &[]);
        let decision = query.decision.unwrap();
        assert_eq!(decision.selected, Action::LinkHost);
        assert_eq!(decision.related, [1]);
        assert_eq!(
            decision.inference.unwrap().scores.unwrap().top_action,
            Action::LinkHost
        );
    }

    #[cfg(fleetworks_distilled)]
    #[test]
    fn live_student_respects_capacity_and_ten_minute_limit() {
        use crate::watch::evidence::observe_with_file;
        use fleetworks_contracts::watch::Action;
        for lag in [2048, 4096] {
            let file = event(1, Kind::File, "first.invalid");
            let mut memory = FileHosts::default();
            memory.observe(&file);
            let history: Vec<_> = (2..=lag + 1)
                .map(|id| event(id, Kind::File, &format!("{id}.invalid")))
                .collect();
            for old in &history {
                memory.observe(old);
            }
            let recent = &history[history.len() - 2048..];
            for age in [600_000, 600_001] {
                for host in ["first.invalid", "negative.invalid"] {
                    let mut query = event(lag + 2, Kind::Request, host);
                    query.at_ms = file.at_ms + age;
                    let hit = memory
                        .candidate(&query)
                        .filter(|id| *id == file.id)
                        .map(|_| &file);
                    observe_with_file(recent, &mut query, hit, &[]);
                    let decision = query.decision.unwrap();
                    let expected = if lag == 2048 && host == "first.invalid" && age == 600_000 {
                        Action::LinkHost
                    } else {
                        Action::Destination
                    };
                    let score = decision.inference.unwrap().scores.unwrap();
                    println!(
                        "{lag} {age} {host} {:?} {}",
                        decision.selected, score.confidence_millionths
                    );
                    assert_eq!(decision.selected, expected);
                    assert_eq!(score.top_action, expected);
                    assert_eq!(decision.related.contains(&1), expected == Action::LinkHost);
                }
            }
        }
    }
}
