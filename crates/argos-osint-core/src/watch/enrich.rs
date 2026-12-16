//! Optional Watch enrichment. Only the two explicit, access-checked commands
//! may perform network I/O. Matching and status reads are always local.

mod http;
mod ranges;

use std::collections::VecDeque;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Result};
use chrono::Utc;
use fleetworks_contracts::watch::{Kind, Observation};
use reqwest::StatusCode;
use tokio::sync::Mutex;

use self::http::Request;
use self::ranges::Ranges;

const DAY: Duration = Duration::from_secs(86_400);
const HASH_INTERVAL: Duration = Duration::from_secs(15);
const HASH_TTL: Duration = Duration::from_secs(3_600);
const HASH_SOURCE: &str = "CIRCL hashlookup · https://www.circl.lu/services/hashlookup/ · CC BY";

#[derive(Default)]
pub(super) struct Enrichment {
    list: Option<Arc<Ranges>>,
    hashes: VecDeque<HashResult>,
    last_lookup: Option<Instant>,
}

struct HashResult {
    hash: String,
    present: bool,
    checked: Instant,
}

// Only public list data and the download budget can be shared between
// owners. Each must explicitly opt in before the list is attached.
struct Feed {
    attempted: Option<Instant>,
    list: Option<Arc<Ranges>>,
}

static PUBLIC_FEED: Mutex<Feed> = Mutex::const_new(Feed {
    attempted: None,
    list: None,
});

impl Feed {
    async fn refresh<F>(
        &mut self,
        mut fetch: impl FnMut(Request<'static>) -> F,
    ) -> Result<Arc<Ranges>>
    where
        F: Future<Output = Result<(StatusCode, Vec<u8>)>>,
    {
        if self.attempted.is_some_and(|at| at.elapsed() < DAY) {
            return self
                .list
                .clone()
                .filter(|list| list.current(Utc::now().timestamp()))
                .ok_or_else(|| {
                    anyhow::anyhow!("IP list unavailable. Downloads are limited to once a day")
                });
        }
        // Reserve before the first request, including on cancellation.
        self.attempted = Some(Instant::now());
        let (_, v4) = fetch(Request::DropV4).await?;
        let (_, v6) = fetch(Request::DropV6).await?;
        let list =
            tokio::task::spawn_blocking(move || Ranges::parse(&v4, &v6, Utc::now().timestamp()))
                .await
                .map_err(|_| anyhow::anyhow!("IP list processing unavailable"))?
                .map_err(|_| anyhow::anyhow!("Invalid or stale IP list. Previous list retained"))?;
        let list = Arc::new(list);
        self.list = Some(Arc::clone(&list));
        Ok(list)
    }
}

impl Enrichment {
    /// Called only after the user requests an update. Never send any device
    /// observations to the provider of the public lists.
    pub(super) async fn refresh(&mut self) -> Result<String> {
        let mut feed = PUBLIC_FEED
            .try_lock()
            .map_err(|_| anyhow::anyhow!("IP list refresh already in progress"))?;
        self.list = Some(feed.refresh(http::fetch).await?);
        Ok(self.status())
    }

    /// A positive result is an advisory range match. Negative results
    /// include missing coverage and cannot establish safety.
    pub(super) fn matches(&self, ip: &str) -> bool {
        self.list.as_ref().is_some_and(|list| {
            ip.parse()
                .is_ok_and(|address| list.contains(address, Utc::now().timestamp()))
        })
    }

    pub(super) fn status(&self) -> String {
        self.list.as_ref().map_or_else(
            || "IP list unavailable · no range checks".to_string(),
            |list| list.status(Utc::now().timestamp()),
        )
    }

    /// The caller verifies owner, record ID and the exact user-approved
    /// digest. The transport receives only the digest from that stored row.
    pub(super) async fn lookup(&mut self, row: &Observation) -> Result<String> {
        self.lookup_with(row, http::fetch).await
    }

    async fn lookup_with<'a, F>(
        &mut self,
        row: &'a Observation,
        fetch: impl FnOnce(Request<'a>) -> F,
    ) -> Result<String>
    where
        F: Future<Output = Result<(StatusCode, Vec<u8>)>>,
    {
        ensure!(row.kind == Kind::File, "Select a file observation");
        let hash = row
            .sha256
            .as_deref()
            .filter(|value| http::valid_digest(value))
            .ok_or_else(|| anyhow::anyhow!("Only a full SHA-256 digest can be checked"))?;
        self.hashes
            .retain(|record| record.checked.elapsed() < HASH_TTL);
        if let Some(previous) = self.hashes.iter().find(|record| record.hash == hash) {
            let age = previous.checked.elapsed().as_secs();
            return Ok(hash_summary(
                previous.present,
                &format!("cached {age}s ago"),
            ));
        }
        ensure!(
            self.last_lookup
                .is_none_or(|at| at.elapsed() >= HASH_INTERVAL),
            "Digest checks are limited to one every 15 seconds"
        );
        self.last_lookup = Some(Instant::now());
        let (status, body) = fetch(Request::Hash(hash)).await?;
        // Never forward provider strings, such as file names or comments,
        // into the evidence graph. Both outcomes must echo the exact digest.
        let data: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|_| anyhow::anyhow!("Invalid digest response. Result unknown"))?;
        let present = match status {
            StatusCode::OK
                if data["SHA-256"]
                    .as_str()
                    .is_some_and(|id| id.eq_ignore_ascii_case(hash)) =>
            {
                true
            }
            StatusCode::NOT_FOUND
                if data["message"] == "Non existing SHA-256"
                    && data["query"]
                        .as_str()
                        .is_some_and(|id| id.eq_ignore_ascii_case(hash)) =>
            {
                false
            }
            _ => bail!("Unverified digest response. Result unknown"),
        };
        if self.hashes.len() == 128 {
            self.hashes.pop_front();
        }
        self.hashes.push_back(HashResult {
            hash: hash.to_owned(),
            present,
            checked: Instant::now(),
        });
        Ok(hash_summary(present, "online"))
    }
}

fn hash_summary(present: bool, origin: &str) -> String {
    let result = if present {
        "Known-file record found"
    } else {
        "No known-file record"
    };
    format!("{result} ({origin}). File safety unknown. {HASH_SOURCE}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future;

    fn file() -> Observation {
        Observation {
            kind: Kind::File,
            subject: "private/path.csv".to_owned(),
            sha256: Some("a1".repeat(32)),
            ..Observation::default()
        }
    }

    #[tokio::test]
    async fn only_a_file_digest_can_reach_the_provider() {
        let mut state = Enrichment::default();
        let mut row = file();
        row.kind = Kind::Request;
        assert!(state
            .lookup_with(&row, |_| async { panic!("unexpected request") })
            .await
            .is_err());
        row.kind = Kind::File;
        row.sha256 = Some("truncated".into());
        assert!(state
            .lookup_with(&row, |_| async { panic!("unexpected request") })
            .await
            .is_err());
        assert!(state.last_lookup.is_none());
    }

    #[tokio::test]
    async fn one_reviewed_check_is_bound_to_its_digest_and_cached_locally() {
        let mut state = Enrichment::default();
        let row = file();
        let result = state
            .lookup_with(&row, |request| {
                let Request::Hash(digest) = request else {
                    panic!("unexpected feed request")
                };
                assert_eq!(Some(digest), row.sha256.as_deref());
                let body =
                    serde_json::json!({"SHA-256":digest.to_uppercase(),"FileName":"untrusted"});
                future::ready(Ok((StatusCode::OK, body.to_string().into_bytes())))
            })
            .await
            .expect("valid response");
        assert!(result.contains("Known-file record found"));
        assert!(!result.contains("untrusted"));
        let cached = state
            .lookup_with(&row, |_| async { panic!("unexpected second request") })
            .await
            .expect("cache");
        assert!(cached.contains("cached"));
        let other = Observation {
            sha256: Some("00".repeat(32)),
            ..file()
        };
        assert!(state
            .lookup_with(&other, |_| async { panic!("throttled") })
            .await
            .is_err());
    }

    #[tokio::test]
    async fn mismatched_or_generic_errors_never_become_a_miss() {
        for (code, body) in [
            (StatusCode::OK, r#"{"SHA-256":"wrong"}"#),
            (StatusCode::NOT_FOUND, "{}"),
        ] {
            let mut state = Enrichment::default();
            assert!(state
                .lookup_with(&file(), |_| future::ready(Ok((
                    code,
                    body.as_bytes().to_vec()
                ))))
                .await
                .is_err());
            assert!(state.hashes.is_empty());
        }
        let row = file();
        let body = serde_json::json!({"message":"Non existing SHA-256","query":row.sha256});
        let result = Enrichment::default()
            .lookup_with(&row, |_| {
                future::ready(Ok((StatusCode::NOT_FOUND, body.to_string().into_bytes())))
            })
            .await
            .expect("verified absence");
        assert!(result.contains("No known-file record"));
        assert!(result.contains("safety unknown"));
    }

    #[tokio::test]
    async fn reviewed_public_update_is_cached_and_matching_needs_no_network() {
        let mut feed = Feed {
            attempted: None,
            list: None,
        };
        let mut state = Enrichment::default();
        assert!(!state.matches("192.0.2.14"));
        let updated = feed
            .refresh(|request| {
                let cidr = match request {
                    Request::DropV4 => "192.0.2.0/24",
                    Request::DropV6 => "2001:db8::/48",
                    Request::Hash(_) => panic!("No observed indicator is sent during refresh"),
                };
                let timestamp = Utc::now().timestamp();
                let bytes = format!(
                    r#"{{"cidr":"{cidr}"}}
{{"timestamp":{timestamp},"copyright":"Sample"}}"#
                );
                future::ready(Ok((StatusCode::OK, bytes.into_bytes())))
            })
            .await
            .expect("verified list");
        let cached = feed
            .refresh(|_| async { panic!("repeated download") })
            .await
            .expect("cache");
        assert!(Arc::ptr_eq(&updated, &cached));
        state.list = Some(cached);
        assert!(state.matches("192.0.2.14"));
        assert!(state.matches("2001:db8::1"));
        assert!(!state.matches("not an IP"));
        assert!(state.status().contains("Sample"));
    }

    #[tokio::test]
    async fn a_partial_download_is_never_installed_or_retried_immediately() {
        let mut feed = Feed {
            attempted: None,
            list: None,
        };
        let result = feed
            .refresh(|request| {
                future::ready(match request {
                    Request::DropV4 => Ok((StatusCode::OK, b"data".to_vec())),
                    Request::DropV6 => Err(anyhow::anyhow!("offline")),
                    Request::Hash(_) => panic!("unexpected digest"),
                })
            })
            .await;
        assert!(result.is_err());
        assert!(feed.list.is_none());
        assert!(feed
            .refresh(|_| async { panic!("daily limit") })
            .await
            .is_err());
    }

    #[tokio::test]
    async fn offline_opt_out_and_network_unavailability_cause_zero_egress_and_never_imply_safety() {
        let mut state = Enrichment::default();
        assert!(!state.matches("192.0.2.1"));
        let status = state.status();
        assert!(status.contains("IP list unavailable"));
        assert!(!status.to_ascii_lowercase().contains("safe"));

        let err = state
            .lookup_with(&file(), |_| {
                future::ready(Err(anyhow::anyhow!("network unavailable")))
            })
            .await
            .expect_err("offline lookup must fail cleanly");
        assert!(err.to_string().contains("network unavailable"));
        assert!(state.hashes.is_empty());
    }
}
