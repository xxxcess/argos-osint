//! Ephemeral file→request index. Only IDs are candidates; the caller must
//! resolve them in the same owner scope and verify the actual observation.
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;

use fleetworks_contracts::watch::{Kind, Observation};

use super::model::summary::LINK_WINDOW_MS;

const SLOTS: usize = 4_352;
const BUCKETS: usize = 2_048;

// A one-based link leaves zero for an empty chain. Store the full millisecond
// timestamp so expired and future hits don't trigger reads of older records.
#[derive(Clone, Copy, Default)]
struct Entry {
    tag: [u8; 4],
    time: [u8; 6],
    offset: u16,
    previous: u16,
}

impl Entry {
    fn timestamp(&self) -> u64 {
        let mut bytes = [0; 8];
        bytes[..6].copy_from_slice(&self.time);
        u64::from_le_bytes(bytes)
    }

    fn expire(&mut self) {
        // Earlier arrivals in this chain may still have valid timestamps.
        *self = Self {
            previous: self.previous,
            ..Self::default()
        };
    }
}

/// One private, keyed index per capture epoch. Drop on stop, reset or source
/// change. No host strings or prior decisions are retained here.
pub struct FileHosts {
    key: RandomState,
    entries: Box<[Entry]>,
    heads: Box<[u16]>,
    base: u64,
    next: usize,
    sweep: usize,
    last: Option<u64>,
    repeated: bool,
}

// Maximum retained state of the original index, including the struct.
const _: () = assert!(
    size_of::<FileHosts>() + SLOTS * size_of::<Entry>() + BUCKETS * size_of::<u16>() <= 65_194
);

impl Default for FileHosts {
    fn default() -> Self {
        Self {
            key: RandomState::new(),
            entries: vec![Entry::default(); SLOTS].into_boxed_slice(),
            heads: vec![0; BUCKETS].into_boxed_slice(),
            base: 0,
            next: 0,
            sweep: 0,
            last: None,
            repeated: false,
        }
    }
}

fn host(row: &Observation) -> Option<&str> {
    row.host
        .as_deref()
        .map(|s| s.trim_end_matches('.'))
        .filter(|s| !s.is_empty())
}

/// Require the full source row from the current owner, including both cutoffs.
pub fn matches(file: &Observation, request: &Observation) -> bool {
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
    fn hash(&self, row: &Observation) -> Option<u64> {
        let value = host(row)?;
        Some(if value.bytes().any(|b| b.is_ascii_uppercase()) {
            self.key.hash_one(value.to_ascii_lowercase())
        } else {
            self.key.hash_one(value)
        })
    }

    // Rebase instead of wrapping IDs. For a continuous sampler this keeps
    // 32,767 preceding arrivals (ordinary storage holds 8,192) and amortizes
    // the pass over at least 32,768 new arrivals.
    fn rebase(&mut self, id: u64) {
        let new_base = id - (1 << 15);
        let shift = (new_base - self.base).min(u16::MAX as u64) as u16;
        for entry in &mut self.entries {
            if entry.offset > shift {
                entry.offset -= shift;
            } else {
                entry.expire();
            }
        }
        self.base = new_base;
    }

    /// Record only after persistence succeeds. Consecutive bursts share
    /// two slots so one busy host cannot displace all other links.
    pub fn observe(&mut self, row: &Observation) {
        if row.at_ms >= 1 << 48 {
            return;
        }
        let stale = &mut self.entries[self.sweep];
        if row.at_ms.saturating_sub(stale.timestamp()) > LINK_WINDOW_MS {
            stale.expire();
        }
        self.sweep = (self.sweep + 1) % SLOTS;
        if row.kind != Kind::File || row.id <= self.base {
            return;
        }
        let Some(hash) = self.hash(row) else { return };
        if row.id - self.base > u16::MAX as u64 {
            self.rebase(row.id);
        }
        let bucket = hash as usize % BUCKETS;
        let index = if self.last == Some(hash) && self.repeated {
            (self.next + SLOTS - 1) % SLOTS
        } else {
            self.repeated = self.last == Some(hash);
            self.last = Some(hash);
            let index = self.next;
            self.entries[index].previous = self.heads[bucket];
            self.heads[bucket] = (index + 1) as u16;
            self.next = (index + 1) % SLOTS;
            index
        };
        let entry = &mut self.entries[index];
        entry.tag = (hash as u32).to_le_bytes();
        entry.time.copy_from_slice(&row.at_ms.to_le_bytes()[..6]);
        entry.offset = (row.id - self.base) as u16;
    }

    /// Return causal hints newest arrival first. A tag collision or unavailable
    /// record must not mask a valid older match. The caller checks each source.
    pub fn candidates(&self, row: &Observation) -> impl Iterator<Item = u64> + '_ {
        let hash = (row.kind == Kind::Request)
            .then(|| self.hash(row))
            .flatten();
        let mut link = hash.map_or(0, |h| self.heads[h as usize % BUCKETS]);
        let tag = (hash.unwrap_or_default() as u32).to_le_bytes();
        let (id, at) = (row.id, row.at_ms);
        let mut previous_age = 0;
        std::iter::from_fn(move || {
            while link != 0 {
                let index = usize::from(link) - 1;
                // Slots are reused in FIFO order. A link to a slot of equal
                // or younger age crossed the overwrite boundary. Stop there,
                // even if the overwritten slot reused this exact tag.
                let age = (self.next + SLOTS - 1 - index) % SLOTS + 1;
                if age <= previous_age {
                    return None;
                }
                previous_age = age;
                let entry = &self.entries[index];
                link = entry.previous;
                if entry.offset == 0 || entry.tag != tag {
                    continue;
                }
                let target = self.base + u64::from(entry.offset);
                if target < id
                    && at
                        .checked_sub(entry.timestamp())
                        .is_some_and(|ms| ms <= LINK_WINDOW_MS)
                {
                    return Some(target);
                }
            }
            None
        })
    }

    /// Most recent hint only. Use `candidates` when resolving source rows.
    #[must_use]
    pub fn candidate(&self, row: &Observation) -> Option<u64> {
        self.candidates(row).next()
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
        assert!(memory.candidates(&query).any(|id| id == file.id));
        query.at_ms += 1;
        assert!(!memory.candidates(&query).any(|id| id == file.id));
        query.at_ms = file.at_ms - 1;
        assert_eq!(memory.candidate(&query), None);
        query.at_ms = file.at_ms;
        query.id = 1;
        assert_eq!(memory.candidate(&query), None);
        query.id = 4098;
        for id in 2050..=SLOTS as u64 {
            memory.observe(&event(id, Kind::File, &format!("{id}.invalid")));
        }
        assert!(memory.candidates(&query).any(|id| id == file.id));
        memory.observe(&event(SLOTS as u64 + 1, Kind::File, "overflow.invalid"));
        assert!(!memory.candidates(&query).any(|id| id == file.id));
        memory.observe(&file);
        for id in 2..10002 {
            memory.observe(&event(id, Kind::File, "burst.invalid"));
        }
        assert!(memory.candidates(&query).any(|id| id == file.id));
        assert_eq!(FileHosts::default().candidate(&query), None);
    }

    #[test]
    fn expired_or_future_arrivals_do_not_mask_older_valid_matches() {
        let mut index = FileHosts::default();
        let query = event(5, Kind::Request, "FoO.invalid.");
        let first = event(1, Kind::File, "foo.invalid");
        let mut future = event(2, Kind::File, "foo.invalid");
        future.at_ms = query.at_ms + 1;
        index.observe(&first);
        index.observe(&future);
        assert_eq!(index.candidate(&query), Some(first.id));
        let mut stale = event(3, Kind::File, "foo.invalid");
        stale.at_ms = query.at_ms - LINK_WINDOW_MS - 1;
        index.observe(&stale);
        assert_eq!(index.candidate(&query), Some(first.id));
        let mut newer = event(4, Kind::File, "foo.invalid");
        newer.at_ms = query.at_ms;
        index.observe(&newer);
        assert_eq!(index.candidates(&query).collect::<Vec<_>>(), [4, 1]);
        let mut earlier_query = query;
        earlier_query.id = 4;
        assert_eq!(index.candidate(&earlier_query), Some(1));
        assert!(!matches(&newer, &earlier_query));
        assert!(!matches(&future, &earlier_query));
        assert!(!matches(&stale, &earlier_query));
    }

    #[test]
    fn rollover_and_repeated_wrap_keep_exact_source_ids() {
        let mut index = FileHosts::default();
        let start = (1_u64 << 40) + 19;
        for offset in 0..=65_536 {
            let id = start + offset;
            let host = format!("{}.invalid", id % SLOTS as u64);
            index.observe(&event(id, Kind::File, &host));
        }
        let newest = start + 65_536;
        for id in newest + 1 - SLOTS as u64..=newest {
            let host = format!("{}.invalid", id % SLOTS as u64);
            let request = event(newest + 1, Kind::Request, &host);
            // The full host is determined by the ID modulo SLOTS. Exclude
            // other valid hints sharing a compact tag.
            let hits: Vec<_> = index
                .candidates(&request)
                .filter(|hint| *hint % SLOTS as u64 == id % SLOTS as u64)
                .collect();
            assert_eq!(hits, [id]);
        }
    }

    #[test]
    fn a_tag_collision_is_only_a_hint_and_a_missing_row_cannot_mask_a_match() {
        let mut index = FileHosts::default();
        let query = event(4, Kind::Request, "first.invalid");
        let first = event(1, Kind::File, "FIRST.INVALID.");
        index.observe(&first);
        index.observe(&event(2, Kind::File, "second.invalid"));
        index.observe(&event(3, Kind::File, "third.invalid"));
        // Force the same compact tag / bucket. The newest record has gone
        // missing, and the middle one has a different full host.
        let hash = index.hash(&query).unwrap();
        let bucket = hash as usize % BUCKETS;
        index.heads[bucket] = 3;
        for i in 0..3 {
            index.entries[i].tag = (hash as u32).to_le_bytes();
            index.entries[i].previous = i as u16;
        }
        let wrong = event(2, Kind::File, "second.invalid");
        let rows = [first, wrong];
        let found = index.candidates(&query).find_map(|id| {
            rows.get(id as usize - 1)
                .filter(|file| matches(file, &query))
        });
        assert_eq!(found.unwrap().id, 1);
        assert!(!matches(&rows[1], &query));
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
        for lag in [2048, 4096, SLOTS as u64 - 1, SLOTS as u64] {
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
                        .candidates(&query)
                        .find(|id| *id == file.id)
                        .map(|_| &file);
                    observe_with_file(recent, &mut query, hit, &[]);
                    let decision = query.decision.unwrap();
                    let expected =
                        if lag < SLOTS as u64 && host == "first.invalid" && age == 600_000 {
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
