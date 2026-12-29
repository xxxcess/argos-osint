//! Isolated local replay. Run from the accompanying Python driver.
#![allow(dead_code, unexpected_cfgs)]
mod evidence;
mod host_memory;
mod model;
use fleetworks_contracts::watch::{Action, Kind, Observation};
use serde::Deserialize;
use std::io::{self, BufRead};
use std::time::Instant;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    at_ms: u64,
    kind: Kind,
    host: Option<String>,
    subject: String,
    sha256: Option<String>,
    duration_ms: Option<u64>,
    reviewed_action: Option<Action>,
}

fn main() {
    for line in io::stdin().lock().lines() {
        let events: Vec<Event> = serde_json::from_str(&line.unwrap()).unwrap();
        let input: Vec<_> = events
            .iter()
            .enumerate()
            .map(|(i, e)| Observation {
                id: i as u64 + 1,
                at_ms: e.at_ms,
                kind: e.kind,
                subject: e.subject.clone(),
                host: e.host.clone(),
                sha256: e.sha256.clone(),
                duration_ms: e.duration_ms.unwrap_or(0),
                ..Default::default()
            })
            .collect();
        assert!(!input.is_empty() && input.len() <= 8192);
        // Reference is restricted to this session. Same-host evidence does
        // not establish that the file caused a request or that it was harmful.
        let expected: Vec<_> = input
            .iter()
            .enumerate()
            .map(|(i, r)| {
                r.kind == Kind::Request
                    && input[..i].iter().any(|f| {
                        f.kind == Kind::File
                            && f.at_ms <= r.at_ms
                            && r.at_ms - f.at_ms <= 600_000
                            && f.host
                                .as_deref()
                                .zip(r.host.as_deref())
                                .is_some_and(|(a, b)| {
                                    !a.trim_end_matches('.').is_empty()
                                        && a.trim_end_matches('.')
                                            .eq_ignore_ascii_case(b.trim_end_matches('.'))
                                })
                    })
            })
            .collect();
        let mut winners = vec![];
        let mut times = vec![];
        let (mut missing, mut false_evidence, mut unsupported_action) = (0, 0, 0);
        let (mut reviewed, mut correct, mut linked) = (0, 0, 0);
        for pass in 0..21 {
            let mut memory = host_memory::FileHosts::default();
            for (i, e) in input.iter().enumerate() {
                let mut focus = e.clone();
                let start = Instant::now();
                #[cfg(reference)]
                let file = memory
                    .candidate(e)
                    .map(|id| &input[id as usize - 1])
                    .filter(|f| host_memory::matches(f, e));
                #[cfg(not(reference))]
                let file = memory
                    .candidates(e)
                    .map(|id| &input[id as usize - 1])
                    .find(|f| host_memory::matches(f, e));
                evidence::observe_with_file(
                    &input[i.saturating_sub(2048)..i],
                    &mut focus,
                    file,
                    &[],
                );
                memory.observe(e);
                let ns = start.elapsed().as_nanos() as u64;
                let top = focus.decision.as_ref().map_or(Action::Wait, |d| d.selected);
                let verified = file.is_some();
                if pass != 0 {
                    assert_eq!(winners[i], top);
                    times.push(ns);
                    continue;
                }
                winners.push(top);
                assert!(e.eligible().contains(&top));
                if e.kind == Kind::Request {
                    missing += usize::from(expected[i] && !verified);
                    false_evidence += usize::from(verified && !expected[i]);
                    linked += usize::from(top == Action::LinkHost);
                    unsupported_action += usize::from(top == Action::LinkHost && !expected[i]);
                }
                if let Some(label) = events[i].reviewed_action {
                    reviewed += 1;
                    correct += usize::from(label == top);
                }
            }
        }
        times.sort_unstable();
        println!(
            "{}",
            serde_json::json!({
                "events":input.len(), "expected_links":expected.iter().filter(|x| **x).count(),
                "requests":input.iter().filter(|x| x.kind==Kind::Request).count(),
                "missed_evidence":missing, "false_evidence":false_evidence, "linked_requests":linked,
                "unsupported_link_actions":unsupported_action, "reviewed":reviewed,
                "correct_reviewed":correct, "p50_ns":times[times.len()/2],
                "p95_ns":times[times.len()*95/100], "actions":winners
            })
        );
    }
}
