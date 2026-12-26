//! Observe only real send attempts within a registered tool job. The inbox belongs
//! to one Watch session, so in-flight jobs cannot leak across a stop / restart.

use std::future::Future;
use std::sync::{Arc, Mutex, Weak};

use chrono::Utc;
use fleetworks_contracts::watch::sources::SourceKind;
use fleetworks_contracts::watch::{Kind, Observation};
use url::Url;

const LIMIT: usize = 16;

/// Kept on the repository shared between the Embedded worker and Watch.
#[derive(Default)]
pub struct ToolEvents(Mutex<Vec<Weak<Inbox>>>);

pub(super) struct Inbox {
    owner: String,
    pending: Mutex<Pending>,
}

#[derive(Default)]
struct Pending {
    requests: Vec<Observation>,
    skipped: u64,
}

struct Invocation {
    inbox: Weak<Inbox>,
    job_id: String,
}

tokio::task_local! {
    static TOOL: Invocation;
}

impl ToolEvents {
    pub(super) fn subscribe(&self, owner: &str) -> Arc<Inbox> {
        let inbox = Arc::new(Inbox {
            owner: owner.to_owned(),
            pending: Mutex::default(),
        });
        let mut list = self.0.lock().expect("Watch subscription lock poisoned");
        list.retain(|item| item.upgrade().is_some_and(|old| old.owner != owner));
        list.push(Arc::downgrade(&inbox));
        inbox
    }

    /// Bind only the captured job origin. No manual parameters supply ownership.
    pub async fn scope<T>(&self, owner: &str, job_id: &str, run: impl Future<Output = T>) -> T {
        let matching = self.0.lock().ok().and_then(|list| {
            list.iter()
                .find(|item| item.upgrade().is_some_and(|active| active.owner == owner))
                .cloned()
        });
        match matching {
            Some(inbox) => {
                let invocation = Invocation {
                    inbox,
                    job_id: job_id.to_owned(),
                };
                TOOL.scope(invocation, run).await
            }
            None => run.await,
        }
    }
}

/// Called at the executor's send boundary, after cache, quota and dedup checks.
/// The URL path, query, credentials, request body and response never enter Watch.
pub fn attempt(tool: &str, url: &Url) {
    let _ = TOOL.try_with(|invocation| {
        let Some(inbox) = invocation.inbox.upgrade() else {
            return;
        };
        let Some(host) = url.host_str() else {
            return;
        };
        let Ok(mut pending) = inbox.pending.lock() else {
            return;
        };
        if pending.requests.len() >= LIMIT || host.len() > 253 {
            pending.skipped = pending.skipped.saturating_add(1);
            return;
        }
        pending.requests.push(Observation {
            kind: Kind::Request,
            source: Some(SourceKind::RegisteredRequests),
            at_ms: Utc::now().timestamp_millis().max(0) as u64,
            subject: tool.to_owned(),
            detail: format!("HTTP attempt · {} · outcome unknown", invocation.job_id),
            host: Some(host.trim_end_matches('.').to_ascii_lowercase()),
            app: Some("Fleetworks".into()),
            job_id: Some(invocation.job_id.clone()),
            count: 1,
            ..Observation::default()
        });
    });
}

impl Inbox {
    pub(super) fn drain(&self, now_ms: u64, events: &mut Vec<Observation>) {
        let Ok(mut pending) = self.pending.lock() else {
            events.push(super::gap(
                now_ms,
                SourceKind::RegisteredRequests,
                "Tool requests",
                "Observation queue unavailable",
            ));
            return;
        };
        events.append(&mut pending.requests);
        if pending.skipped > 0 {
            let mut gap = super::gap(
                now_ms,
                SourceKind::RegisteredRequests,
                "Tool requests",
                "Requests exceeded the capture budget",
            );
            gap.count = std::mem::take(&mut pending.skipped);
            events.push(gap);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn requests_filter_by_registered_owner_and_strip_sensitive_fields() {
        let url = Url::parse("https://account:pw@Relay.invalid/path?token=secret#part").unwrap();
        let registry = ToolEvents::default();
        let inbox = registry.subscribe("A");
        attempt("outside-task", &url);
        registry
            .scope("B", "other", async { attempt("other", &url) })
            .await;
        registry
            .scope("A", "only", async { attempt("tool", &url) })
            .await;
        let mut rows = Vec::new();
        inbox.drain(1, &mut rows);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].subject, "tool");
        assert_eq!(rows[0].host.as_deref(), Some("relay.invalid"));
        let json = serde_json::to_string(&rows).unwrap();
        assert!(!["account", "secret", "/path", "#part"]
            .iter()
            .any(|s| json.contains(*s)));
    }

    #[tokio::test]
    async fn restart_does_not_rebind_an_existing_call_and_overflow_is_explicit() {
        let url = Url::parse("https://example.invalid/").unwrap();
        let registry = ToolEvents::default();
        let first = registry.subscribe("A");
        let next = registry
            .scope("A", "old", async {
                drop(first);
                let next = registry.subscribe("A");
                attempt("old", &url);
                next
            })
            .await;
        registry
            .scope("A", "new", async {
                for _ in 0..LIMIT + 2 {
                    attempt("new", &url);
                }
            })
            .await;
        let mut events = Vec::new();
        next.drain(9, &mut events);
        assert_eq!(events.len(), LIMIT + 1);
        assert_eq!(events[0].subject, "new");
        assert_eq!(events[LIMIT].kind, Kind::Gap);
        assert_eq!(events[LIMIT].count, 2);
        events.clear();
        next.drain(10, &mut events);
        assert!(events.is_empty());
    }

    #[tokio::test]
    async fn stop_acknowledgement_and_opt_out_capture_zero_requests_and_isolate_jobs() {
        let url = Url::parse("https://relay.invalid/check").unwrap();
        let registry = ToolEvents::default();

        // Opt-out: no subscription for owner -> zero captures.
        registry
            .scope("opt-out-owner", "job-0", async {
                attempt("sync", &url);
            })
            .await;

        // Concurrent jobs while subscribed preserve exact per-job attribution.
        let inbox = registry.subscribe("owner-a");
        let first = registry.scope("owner-a", "job-alpha", async {
            attempt("sync", &url);
        });
        let second = registry.scope("owner-a", "job-beta", async {
            attempt("sync", &url);
        });
        tokio::join!(first, second);
        let mut rows = Vec::new();
        inbox.drain(5, &mut rows);
        assert_eq!(rows.len(), 2);
        let jobs: Vec<_> = rows
            .iter()
            .filter_map(|row| row.job_id.as_deref())
            .collect();
        assert!(jobs.contains(&"job-alpha"));
        assert!(jobs.contains(&"job-beta"));

        // Stop acknowledgement drops the inbox; zero captures occur afterwards.
        drop(inbox);
        registry
            .scope("owner-a", "job-after-stop", async {
                attempt("sync", &url);
            })
            .await;
        let fresh_after_restart = registry.subscribe("owner-a");
        let mut post_restart = Vec::new();
        fresh_after_restart.drain(6, &mut post_restart);
        assert!(post_restart.is_empty());
    }
}
