//! Deterministic checks and temporal joins. Never treat a host mention as
//! execution or assign interface counters to an application.
use super::host_memory;
use super::model;
use fleetworks_contracts::watch::nonempty;
use fleetworks_contracts::watch::Action;
use fleetworks_contracts::watch::Decision;
use fleetworks_contracts::watch::Kind;
use fleetworks_contracts::watch::Observation;
use std::collections::BTreeSet;

const SECOND: u64 = 1000;
const MINUTE: u64 = 60 * SECOND;
const HOUR: u64 = 60 * MINUTE;
const MAX_LINKS: usize = 8;

fn within(earlier: &Observation, event: &Observation, duration: u64) -> bool {
    earlier.id < event.id
        && event
            .at_ms
            .checked_sub(earlier.at_ms)
            .is_some_and(|ms| ms <= duration)
}

fn same_destination(a: &Observation, b: &Observation) -> bool {
    nonempty(&a.host).is_some() && a.host == b.host || nonempty(&a.ip).is_some() && a.ip == b.ip
}

fn baseline(history: &[Observation], row: &Observation) -> (u64, u64, Vec<u64>) {
    let mut sent = 0_u64;
    let mut ms = 0_u64;
    let mut ids = Vec::new();
    for old in history.iter().rev() {
        if !within(old, row, HOUR) {
            continue;
        }
        if old.kind == Kind::Gap && (old.subject == row.subject || old.subject == "Interfaces") {
            break;
        }
        if old.kind == Kind::Interface && old.subject == row.subject && old.duration_ms > 0 {
            ms = ms.saturating_add(old.duration_ms);
            sent = sent.saturating_add(old.sent);
            if ids.len() < MAX_LINKS {
                ids.push(old.id);
            }
        }
    }
    (sent, ms, ids)
}

pub fn check(history: &[Observation], row: &Observation, action: Action) -> (String, Vec<u64>) {
    let past = history.iter().rev().filter(|old| within(old, row, HOUR));
    let mut links = Vec::new();
    let mut note = |old: &Observation| {
        if links.len() < MAX_LINKS {
            links.push(old.id);
        }
    };
    let result = match action {
        Action::FileHistory => {
            let mut paths = BTreeSet::new();
            let mut revisions = BTreeSet::new();
            for old in past.filter(|old| old.kind == Kind::File && nonempty(&old.sha256).is_some())
            {
                if old.sha256 == row.sha256 {
                    paths.insert(&old.subject);
                    note(old);
                } else if old.subject == row.subject {
                    revisions.insert(&old.sha256);
                    note(old);
                }
            }
            format!(
                "Same digest at {} earlier paths · {} other digests at this path in the retained hour.",
                paths.len(), revisions.len()
            )
        }
        Action::LinkHost => {
            let mut matches = 0;
            for old in past.filter(|old| {
                matches!(
                    (old.kind, row.kind),
                    (Kind::File, Kind::Request) | (Kind::Request, Kind::File)
                ) && within(old, row, 10 * MINUTE)
                    && (host_memory::matches(old, row)
                        || (row.kind == Kind::File
                            && nonempty(&old.host).is_some()
                            && old.host == row.host))
            }) {
                note(old);
                matches += 1;
            }
            format!(
                "{matches} matching file/request observations within 10 minutes. Cause unknown."
            )
        }
        Action::Baseline => {
            let (sent, ms, ids) = baseline(history, row);
            if ms < MINUTE || row.duration_ms == 0 {
                return (
                    format!(
                        "Learning · {} seconds of prior interface coverage",
                        ms / SECOND
                    ),
                    ids,
                );
            }
            return (
                format!(
                    "Sent {} B/s vs {} B/s across {} observed seconds on this interface.",
                    row.sent.saturating_mul(SECOND) / row.duration_ms,
                    sent.saturating_mul(SECOND) / ms,
                    ms / SECOND
                ),
                ids,
            );
        }
        Action::Applications => {
            let mut known = BTreeSet::new();
            let mut unknown = 0;
            for old in past.filter(|old| old.kind == Kind::Socket && within(old, row, MINUTE)) {
                note(old);
                if let Some(name) = nonempty(&old.app) {
                    known.insert(name);
                } else {
                    unknown += 1;
                }
            }
            format!("Previous minute · {} application identities, {unknown} unattributed socket records. Per-app bytes unavailable.",known.len())
        }
        Action::Destination => {
            let mut count = 0;
            for old in past.filter(|old| same_destination(old, row)) {
                note(old);
                count += 1;
            }
            format!(
                "{count} prior destination observations in the retained hour. Reputation unknown."
            )
        }
        Action::ReviewJob => {
            let job = nonempty(&row.job_id);
            let mut attempts = 0;
            let mut unknown = 0;
            for old in past.filter(|old| {
                old.kind == Kind::Request
                    && old.subject == row.subject
                    && same_destination(old, row)
            }) {
                let previous = nonempty(&old.job_id);
                if job.is_none() || job == previous {
                    note(old);
                    attempts += 1;
                } else if previous.is_none() {
                    unknown += 1;
                }
            }
            if job.is_some() {
                format!(
                    "{attempts} earlier attempts by this job at this destination. {unknown} earlier attempts by the same tool have unknown job identity. Response unknown."
                )
            } else {
                format!(
                    "{attempts} earlier attempts by the same tool at this destination. Job identity and response unknown."
                )
            }
        }
        Action::Wait => "No additional local check selected. Resume on new evidence.".to_owned(),
    };
    (result, links)
}

pub fn observe(history: &[Observation], row: &mut Observation) {
    observe_with_file(history, row, None, &[]);
}

/// The owner resolves index hits to actual records. Check the complete
/// host and both cutoffs again before admitting the binary feature.
pub fn observe_with_file(
    history: &[Observation],
    row: &mut Observation,
    source: Option<&Observation>,
    pending: &[Observation],
) {
    // Low-volume traffic near zero must not generate huge ratio warnings.
    if row.kind == Kind::Interface && row.sent >= 8 * 1024 * 1024 && row.duration_ms > 0 {
        let (sent, ms, _) = baseline(history, row);
        if ms >= MINUTE
            && u128::from(row.sent) * u128::from(ms)
                > u128::from(sent) * u128::from(row.duration_ms) * 6
            && !history.iter().rev().any(|old| {
                old.kind == Kind::Interface
                    && old.subject == row.subject
                    && old.warning.is_some()
                    && within(old, row, 10 * MINUTE)
            })
        {
            row.warning.get_or_insert_with(|| {
                "Outbound rate exceeds 6× the recent interface baseline".into()
            });
        }
    }
    if matches!(row.kind, Kind::Gap | Kind::Lookup | Kind::Removed) {
        return;
    }
    let mut eligible = row.eligible();
    let mut file = None;
    if row.kind == Kind::Request && nonempty(&row.host).is_some() {
        file = pending
            .iter()
            .rev()
            .find(|f| host_memory::matches(f, row))
            .or_else(|| source.filter(|f| host_memory::matches(f, row)));
        // Repeated requests alone cannot corroborate a file. Reuse the
        // existing retry scan for older sessions with no index entry.
        let mut attempts = 0;
        for old in history.iter().rev() {
            if old.kind == Kind::Request && same_destination(old, row) && within(old, row, MINUTE) {
                attempts += 1;
            } else if file.is_none() && host_memory::matches(old, row) {
                file = Some(old);
            }
            if attempts >= 10 && file.is_some() {
                break;
            }
        }
        if attempts == 9 {
            row.warning.get_or_insert_with(|| {
                "Ten requests to the same host in one minute · review retries".into()
            });
        }
        if file.is_none() {
            // Restrict automatic suggestions only. Explicit rechecks remain
            // available and the inference receipt records the actual mask.
            eligible.retain(|&action| action != Action::LinkHost);
        }
    }
    let (ranked, inference) = model::rank_with_link(history, row, &eligible, file.is_some());
    let selected = ranked
        .first()
        .copied()
        .filter(|a| eligible.contains(a))
        .unwrap_or(Action::Wait);
    let (mut result, mut related) = check(history, row, selected);
    if selected == Action::LinkHost && related.is_empty() {
        if let Some(source) = file {
            (result, related) = check(std::slice::from_ref(source), row, selected);
        }
    }
    row.decision = Some(Decision {
        ranked,
        selected,
        result,
        related,
        model: if inference.feature_schema == model::DISTILLED_SCHEMA {
            model::DISTILLED_SCHEMA
        } else {
            model::VERSION
        }
        .to_owned(),
        inference: Some(inference),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: u64, kind: Kind) -> Observation {
        Observation {
            id,
            kind,
            at_ms: id * SECOND,
            subject: "profile".into(),
            ..Observation::default()
        }
    }

    #[test]
    fn repeated_requests_alone_cannot_recommend_a_file_link() {
        let request = |id| Observation {
            host: Some("origin.invalid".into()),
            subject: format!("asset-{id}"),
            ..event(id, Kind::Request)
        };
        let mut history: Vec<_> = (1..10).map(request).collect();
        let mut focused = request(10);
        observe(&history, &mut focused);
        assert!(focused.warning.is_some());
        assert!(focused.eligible().contains(&Action::LinkHost));
        let decision = focused.decision.unwrap();
        assert!(!decision.ranked.contains(&Action::LinkHost));
        let bit = 1
            << Action::INFERENCE_ORDER
                .iter()
                .position(|a| *a == Action::LinkHost)
                .unwrap();
        assert_eq!(decision.inference.unwrap().eligible_mask & bit, 0);

        history[0].kind = Kind::File;
        let mut focused = request(11);
        observe(&history, &mut focused);
        assert_ne!(
            focused.decision.unwrap().inference.unwrap().eligible_mask & bit,
            0
        );
        history[0].at_ms = focused.at_ms + 1;
        let mut focused = request(11);
        observe(&history, &mut focused);
        assert_eq!(
            focused.decision.unwrap().inference.unwrap().eligible_mask & bit,
            0
        );
    }

    #[test]
    fn correlation_is_bounded_by_arrival_and_observation_time() {
        let file = Observation {
            host: Some("files.example".into()),
            ..event(2, Kind::File)
        };
        let request = Observation {
            host: file.host.clone(),
            ..event(3, Kind::Request)
        };
        let future_time = Observation {
            at_ms: 5000,
            ..file.clone()
        };
        let future_id = Observation {
            id: 4,
            ..file.clone()
        };
        let history = [file, future_time, future_id];
        assert_eq!(check(&history, &request, Action::LinkHost).1, vec![2]);
        let late = Observation {
            at_ms: 11 * MINUTE,
            ..request
        };
        assert!(check(&history, &late, Action::LinkHost).1.is_empty());
    }

    #[test]
    fn compares_both_prior_revisions_and_duplicate_paths() {
        let file = Observation {
            sha256: Some("a".repeat(64)),
            ..event(3, Kind::File)
        };
        let duplicate = Observation {
            id: 1,
            subject: "copy".into(),
            ..file.clone()
        };
        let prior = Observation {
            id: 2,
            sha256: Some("b".repeat(64)),
            ..file.clone()
        };
        let (result, ids) = check(&[duplicate, prior], &file, Action::FileHistory);
        assert_eq!(ids, vec![2, 1]);
        assert!(result.contains("1 earlier paths · 1 other digests"));
    }

    #[test]
    fn rate_requires_continuous_same_interface_coverage() {
        let prior = Observation {
            sent: 100,
            duration_ms: MINUTE,
            ..event(1, Kind::Interface)
        };
        let mut spike = Observation {
            sent: 10 << 20,
            duration_ms: 5000,
            ..event(70, Kind::Interface)
        };
        let other = Observation {
            subject: "another".into(),
            ..prior.clone()
        };
        observe(&[other], &mut spike);
        assert!(spike.warning.is_none());
        observe(&[prior.clone(), event(65, Kind::Gap)], &mut spike);
        assert!(spike.warning.is_none());
        observe(&[prior], &mut spike);
        assert!(spike.warning.is_some());
    }

    #[test]
    fn overlapping_activity_cannot_suppress_retry_rules() {
        let mut history = vec![Observation {
            host: Some("a.example".into()),
            ..event(1, Kind::File)
        }];
        for id in 2..=12 {
            let mut row = Observation {
                host: Some("a.example".into()),
                ..event(id, Kind::Request)
            };
            observe(&history, &mut row);
            assert_eq!(row.warning.is_some(), id == 11);
            assert!(row
                .eligible()
                .contains(&row.decision.as_ref().unwrap().selected));
            assert_eq!(check(&history, &row, Action::LinkHost).1, vec![1]);
            history.push(row);
        }
        let mut gap = event(13, Kind::Gap);
        observe(&history, &mut gap);
        assert!(gap.decision.is_none());
    }

    #[test]
    fn review_links_only_the_known_job_and_labels_missing_identity() {
        let focus = Observation {
            host: Some("relay.invalid".into()),
            job_id: Some("same-job".into()),
            ..event(5, Kind::Request)
        };
        let row = |id, job_id| Observation {
            host: focus.host.clone(),
            job_id,
            ..event(id, Kind::Request)
        };
        let past = [
            row(1, focus.job_id.clone()),
            row(2, Some("another-job".into())),
            row(3, None),
            row(4, Some(String::new())),
        ];
        let (result, links) = check(&past, &focus, Action::ReviewJob);
        assert_eq!(links, [1]);
        assert!(result.contains("2 earlier attempts by the same tool have unknown job identity"));
        assert!(result.contains("Response unknown"));

        let legacy = Observation {
            job_id: None,
            ..focus
        };
        let (result, links) = check(&past, &legacy, Action::ReviewJob);
        assert_eq!(links, [4, 3, 2, 1]);
        assert!(result.contains("Job identity and response unknown"));
    }

    #[test]
    fn unattributed_sockets_and_missing_visibility_never_imply_safe_device() {
        let unattributed = Observation {
            id: 1,
            at_ms: 10_000,
            kind: Kind::Socket,
            subject: "[2001:db8::1]:443".into(),
            ip: Some("2001:db8::1".into()),
            app: None,
            ..Observation::default()
        };
        let interface_row = Observation {
            id: 2,
            at_ms: 20_000,
            kind: Kind::Interface,
            subject: "en0 · 0123456789ab".into(),
            sent: 1024,
            duration_ms: 5000,
            ..Observation::default()
        };
        let (apps_result, app_links) = check(&[unattributed], &interface_row, Action::Applications);
        assert_eq!(app_links, [1]);
        assert!(apps_result.contains("1 unattributed socket records"));
        assert!(apps_result.contains("Per-app bytes unavailable"));
        assert!(!apps_result.to_ascii_lowercase().contains("safe"));

        let request = Observation {
            id: 3,
            at_ms: 25_000,
            kind: Kind::Request,
            subject: "sync".into(),
            host: Some("unknown.invalid".into()),
            ..Observation::default()
        };
        let (dest_result, _) = check(&[], &request, Action::Destination);
        assert!(dest_result.contains("Reputation unknown"));
        assert!(!dest_result.to_ascii_lowercase().contains("safe"));

        let (link_result, _) = check(&[], &request, Action::LinkHost);
        assert!(link_result.contains("Cause unknown"));
    }

    #[test]
    fn expired_history_and_sleep_gaps_never_leak_stale_links_or_baselines() {
        let old_file = Observation {
            id: 1,
            at_ms: 1_000,
            kind: Kind::File,
            subject: "old.csv".into(),
            host: Some("stale.invalid".into()),
            ..Observation::default()
        };
        let old_request = Observation {
            id: 2,
            at_ms: 2_000,
            kind: Kind::Request,
            subject: "sync".into(),
            host: Some("stale.invalid".into()),
            job_id: Some("job-1".into()),
            ..Observation::default()
        };
        let after_sleep = Observation {
            id: 3,
            at_ms: 2_000 + HOUR + SECOND,
            kind: Kind::Request,
            subject: "sync".into(),
            host: Some("stale.invalid".into()),
            job_id: Some("job-1".into()),
            ..Observation::default()
        };
        assert!(check(
            &[old_file, old_request.clone()],
            &after_sleep,
            Action::LinkHost
        )
        .1
        .is_empty());
        assert!(check(&[old_request], &after_sleep, Action::ReviewJob)
            .1
            .is_empty());
    }
}
