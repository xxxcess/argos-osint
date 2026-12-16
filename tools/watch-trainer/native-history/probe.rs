pub(super) fn measure() {
    use crate::{Relaxed, LIVE};
    use std::mem::size_of_val;
    use summary::BoundedPastSummary;
    let budget = 65536;
    for seed in 0..5 {
        let mut peak = [0usize; 2];
        let mut missed = [0; 2];
        for i in 0..200 {
            let now = 5_000_000;
            let host = Some(format!("site-{seed}-{i}.invalid"));
            let mut events = vec![Observation {
                id: 1,
                at_ms: now - 600_000,
                kind: Kind::File,
                host: host.clone(),
                subject: "input.csv".into(),
                sha256: Some("a".repeat(64)),
                ..Default::default()
            }];
            let count = [7, 8, 9, 31, 32, 33, 64, 128][(i + seed) % 8];
            for n in 0..count {
                events.push(Observation {
                    id: 2 + n,
                    at_ms: now - 30_000 + n,
                    kind: Kind::Request,
                    subject: "sync".into(),
                    host: Some(format!("{n}-{seed}.other.invalid")),
                    job_id: Some("other".into()),
                    ..Default::default()
                });
            }
            events.push(Observation {
                id: 2 + count,
                at_ms: now - 120,
                kind: Kind::Gap,
                ..Default::default()
            });
            let focus = Observation {
                id: 3 + count,
                at_ms: now,
                kind: Kind::Request,
                host: host.clone(),
                subject: "sync".into(),
                job_id: Some("main".into()),
                ..Default::default()
            };
            let start = LIVE.load(Relaxed);
            {
                let rows = events[events.len().saturating_sub(HISTORY_LIMIT)..].to_vec();
                let h = retain(&rows, &focus);
                let bytes = LIVE.load(Relaxed) - start + size_of_val(&rows) + size_of_val(&h);
                assert!(bytes <= budget);
                peak[0] = peak[0].max(bytes);
                assert_eq!(h.coverage.retained_gaps, 1);
                missed[0] += usize::from(
                    !h.buckets
                        .iter()
                        .flatten()
                        .flatten()
                        .any(|e| e.kind == Kind::File && e.host == host),
                );
            }
            assert_eq!(LIVE.load(Relaxed), start);
            {
                let mut s = BoundedPastSummary::from_history("owner", 1, &events, &focus);
                let (_, m) = s.features_for(&focus);
                let bytes = LIVE.load(Relaxed) - start + size_of_val(&s);
                assert!(bytes <= budget);
                peak[1] = peak[1].max(bytes);
                assert_eq!(
                    (m.cutoff_id, m.cutoff_at_ms, m.observed_gaps),
                    (focus.id, now, 1)
                );
                assert!(!m.has_same_job_retry);
                missed[1] += usize::from(!m.has_matching_host_link);
                assert!(s.set_scope("other", 2));
                assert!(s.is_empty());
            }
            assert_eq!(LIVE.load(Relaxed), start);
            for (id, at_ms) in [(1, now + 1), (1, now - 600_001), (focus.id, now - 10)] {
                events[0].id = id;
                events[0].at_ms = at_ms;
                assert!(
                    !summarize("owner", 1, &events, &focus)
                        .1
                        .has_matching_host_link
                );
            }
        }
        assert!(missed[0] > 0);
        assert_eq!(missed[1], 0);
        println!(
            "offset={seed} cases=200 raw_summary_max_bytes={peak:?} raw_summary_missed={missed:?}"
        );
    }
}
