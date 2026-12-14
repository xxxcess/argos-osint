//! Parse the two DROP JSON-lines files atomically, preserving provider dates
//! and attribution with the effective address intervals. See
//! https://www.spamhaus.org/blocklists/do-not-route-or-peer/

use std::net::IpAddr;

use anyhow::{ensure, Result};
use serde::Deserialize;

const MAX_AGE_SECS: i64 = 26 * 3600;

#[derive(Deserialize)]
struct Metadata {
    timestamp: i64,
    copyright: String,
}

#[derive(Deserialize)]
struct Entry<'a> {
    cidr: &'a str,
}

pub(super) struct Ranges {
    intervals: Vec<(IpAddr, IpAddr)>,
    v4: Metadata,
    v6: Metadata,
}

impl Ranges {
    pub(super) fn parse(v4: &[u8], v6: &[u8], now: i64) -> Result<Self> {
        let mut intervals = Vec::new();
        let v4 = parse_file(v4, true, &mut intervals)?;
        let v6 = parse_file(v6, false, &mut intervals)?;
        intervals.sort_unstable();
        // Keep disjoint ranges for a logarithmic lookup even on busy devices.
        let mut merged: Vec<(IpAddr, IpAddr)> = Vec::new();
        for (start, end) in intervals {
            if let Some(last) = merged.last_mut().filter(|last| start <= last.1) {
                last.1 = last.1.max(end);
            } else {
                merged.push((start, end));
            }
        }
        let list = Self {
            intervals: merged,
            v4,
            v6,
        };
        ensure!(list.current(now), "Stale IP range list");
        Ok(list)
    }

    fn issued(&self) -> i64 {
        self.v4.timestamp.min(self.v6.timestamp)
    }

    pub(super) fn current(&self, now: i64) -> bool {
        self.v4.timestamp.max(self.v6.timestamp) <= now.saturating_add(300)
            && now.saturating_sub(self.issued()) < MAX_AGE_SECS
    }

    pub(super) fn contains(&self, ip: IpAddr, now: i64) -> bool {
        if !self.current(now) {
            return false;
        }
        let ip = ip.to_canonical();
        let i = self.intervals.partition_point(|(_, end)| *end < ip);
        self.intervals.get(i).is_some_and(|(start, _)| *start <= ip)
    }

    pub(super) fn status(&self, now: i64) -> String {
        let age = now.saturating_sub(self.issued()).max(0) / 3600;
        let state = if self.current(now) {
            "active"
        } else {
            "expired, matching paused"
        };
        let source = if self.v4.copyright == self.v6.copyright {
            self.v4.copyright.clone()
        } else {
            format!("{} / {}", self.v4.copyright, self.v6.copyright)
        };
        format!(
            "The Spamhaus Project · {} ranges · {age}h old · {state} · {source}",
            self.intervals.len()
        )
    }
}

fn parse_file(body: &[u8], v4: bool, ranges: &mut Vec<(IpAddr, IpAddr)>) -> Result<Metadata> {
    let mut lines = std::str::from_utf8(body)?
        .lines()
        .filter(|line| !line.trim().is_empty());
    let footer = lines
        .next_back()
        .ok_or_else(|| anyhow::anyhow!("Missing list footer"))?;
    let metadata: Metadata = serde_json::from_str(footer)?;
    ensure!(
        !metadata.copyright.trim().is_empty()
            && metadata.copyright.len() <= 256
            && !metadata.copyright.chars().any(char::is_control),
        "Invalid list attribution"
    );
    let before = ranges.len();
    for line in lines {
        ensure!(ranges.len() < 32_768, "IP range list too large");
        let entry: Entry<'_> = serde_json::from_str(line)?;
        let (address, bits) = entry
            .cidr
            .split_once('/')
            .ok_or_else(|| anyhow::anyhow!("Missing CIDR length"))?;
        let prefix: u32 = bits.parse()?;
        let start: IpAddr = address.parse()?;
        ensure!(start.is_ipv4() == v4, "Unexpected address family");
        let end = match start {
            IpAddr::V4(ip) => {
                ensure!((8..=32).contains(&prefix), "Invalid IPv4 prefix");
                let hosts = u32::MAX.checked_shr(prefix).unwrap_or(0);
                ensure!(u32::from(ip) & hosts == 0, "Unaligned IPv4 network");
                IpAddr::V4((u32::from(ip) | hosts).into())
            }
            IpAddr::V6(ip) => {
                ensure!((16..=128).contains(&prefix), "Invalid IPv6 prefix");
                let hosts = u128::MAX.checked_shr(prefix).unwrap_or(0);
                ensure!(u128::from(ip) & hosts == 0, "Unaligned IPv6 network");
                IpAddr::V6((u128::from(ip) | hosts).into())
            }
        };
        ranges.push((start, end));
    }
    ensure!(ranges.len() > before, "Empty IP range list");
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::*;

    const V4: &[u8] = br#"{"cidr":"192.0.2.0/24"}
{"cidr":"192.0.2.128/26"}
{"timestamp":100000,"copyright":"test"}"#;
    const V6: &[u8] = br#"{"cidr":"2001:db8::/48"}
{"timestamp":100100,"copyright":"test"}"#;

    #[test]
    fn honors_range_boundaries_and_stops_matching_expired_lists() {
        let list = Ranges::parse(V4, V6, 100200).expect("fresh lists");
        for ip in [
            "192.0.2.0",
            "192.0.2.255",
            "::ffff:192.0.2.1",
            "2001:db8::42",
        ] {
            let address = ip.parse().expect("test IP");
            assert!(list.contains(address, 100200), "{ip}");
            assert!(!list.contains(address, 100000 + MAX_AGE_SECS), "{ip}");
        }
        for ip in ["192.0.1.255", "192.0.3.0", "2001:db8:1::"] {
            assert!(!list.contains(ip.parse().expect("test IP"), 100200), "{ip}");
        }
    }

    #[test]
    fn rejects_stale_incomplete_or_malformed_updates() {
        assert!(Ranges::parse(V4, V6, 100000 + MAX_AGE_SECS).is_err());
        assert!(Ranges::parse(V4, V6, 200).is_err());
        assert!(Ranges::parse(V6, V4, 100200).is_err());
        assert!(Ranges::parse(&V4[..25], V6, 100200).is_err());
        for cidr in ["0.0.0.0/0", "192.0.2.2/24", "192.0.2.0/40"] {
            let list = format!(
                r#"{{"cidr":"{cidr}"}}
{{"timestamp":100000,"copyright":"test"}}"#
            );
            assert!(Ranges::parse(list.as_bytes(), V6, 100200).is_err());
        }
    }
}
