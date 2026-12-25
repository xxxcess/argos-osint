//! Passive, bounded observations. Each interface has an independent counter
//! series. Tunnel bytes can also appear on the physical interface, so these
//! deltas are never summed across interfaces or attributed to a socket.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;

use fleetworks_contracts::watch::sources::{
    SourceAvailability, SourceCatalog, SourceKind, SourceSelection,
};
use fleetworks_contracts::watch::{Kind, Observation};
use sha2::{Digest, Sha256};
use sysinfo::{IpNetwork, Networks};

#[cfg(target_os = "linux")]
mod linux;
mod requests;
pub use requests::{attempt, ToolEvents};

const MAX_INTERFACES: usize = 8;
const MAX_INTERVAL_MS: u64 = 30_000;

/// Network state for a single active workstation session on the blocking pool.
#[derive(Default)]
pub(super) struct Collector {
    counters: BTreeMap<String, Counters>,
    interfaces: bool,
    inbox: Option<Arc<requests::Inbox>>,
    #[cfg(target_os = "linux")]
    sockets: Option<linux::Sockets>,
    #[cfg(not(target_os = "linux"))]
    report_unsupported: bool,
}

impl Collector {
    #[cfg(all(
        test,
        any(
            all(target_os = "linux", target_arch = "x86_64"),
            all(
                target_os = "macos",
                any(target_arch = "x86_64", target_arch = "aarch64")
            )
        )
    ))]
    pub(super) fn has_request_subscription(&self) -> bool {
        self.inbox.is_some()
    }

    /// Start a fresh session for a registered workstation. Dropping the
    /// collector also drops its queue and detaches ongoing requests.
    #[must_use]
    pub(super) fn selected(
        events: &ToolEvents,
        owner: &str,
        sources: SourceSelection,
        legacy: bool,
    ) -> Self {
        #[cfg(target_os = "linux")]
        let _ = legacy;
        Self {
            interfaces: sources.interfaces,
            inbox: sources.registered_requests.then(|| events.subscribe(owner)),
            #[cfg(target_os = "linux")]
            sockets: sources.tcp_sockets.then(linux::Sockets::default),
            #[cfg(not(target_os = "linux"))]
            report_unsupported: legacy,
            ..Self::default()
        }
    }

    /// Run on the blocking pool. Only delta intervals after a valid first
    /// reading count towards a baseline. At most 64 observations per pass.
    pub(super) fn sample(&mut self, now_ms: u64, catalog: &mut SourceCatalog) -> Vec<Observation> {
        let mut events = Vec::new();
        if let Some(inbox) = &self.inbox {
            inbox.drain(now_ms, &mut events);
            let gaps = gap_count(&events);
            catalog.record(
                SourceKind::RegisteredRequests,
                if gaps == 0 {
                    SourceAvailability::Present
                } else {
                    SourceAvailability::Partial
                },
                now_ms,
                gaps,
            );
        }
        if self.interfaces {
            self.sample_interfaces(now_ms, catalog, &mut events);
        }
        #[cfg(target_os = "linux")]
        if let Some(availability) = self
            .sockets
            .as_mut()
            .and_then(|sockets| sockets.sample(now_ms, &mut events))
        {
            catalog.record(
                SourceKind::TcpSockets,
                availability,
                now_ms,
                u64::from(availability != SourceAvailability::Present),
            );
        }
        #[cfg(not(target_os = "linux"))]
        if std::mem::take(&mut self.report_unsupported) {
            events.push(gap(
                now_ms,
                SourceKind::TcpSockets,
                "TCP snapshots",
                "Application attribution and socket visibility unavailable on this platform",
            ));
        }
        events
    }

    fn sample_interfaces(
        &mut self,
        now_ms: u64,
        catalog: &mut SourceCatalog,
        events: &mut Vec<Observation>,
    ) {
        // Refresh from a new list to drop disconnected interfaces, including
        // interfaces whose old counters would mask an unreadable current sample.
        let networks = Networks::new_with_refreshed_list();
        let mut current = BTreeMap::new();
        let mut truncated = false;
        for (name, data) in &networks {
            if name == "lo" || name == "lo0" {
                continue;
            }
            let Some(key) = context(name, data.ip_networks()) else {
                continue;
            };
            current.insert(
                key,
                Counters {
                    at_ms: now_ms,
                    sent: data.total_transmitted(),
                    received: data.total_received(),
                    packets_in: data.total_packets_received(),
                    packets_out: data.total_packets_transmitted(),
                },
            );
            if current.len() > MAX_INTERFACES {
                current.pop_last();
                truncated = true;
            }
        }
        let first = events.len();
        let contexts = current.len();
        self.observe_counters(current, truncated, now_ms, events);
        let gaps = gap_count(&events[first..]);
        let intervals = events.len() - first - gaps as usize;
        let availability = if contexts == 0 {
            SourceAvailability::Interrupted
        } else if gaps > 0 {
            SourceAvailability::Partial
        } else if intervals == 0 {
            SourceAvailability::Starting
        } else if intervals < contexts {
            SourceAvailability::Partial
        } else {
            SourceAvailability::Present
        };
        catalog.record(SourceKind::Interfaces, availability, now_ms, gaps);
    }

    fn observe_counters(
        &mut self,
        current: BTreeMap<String, Counters>,
        truncated: bool,
        now_ms: u64,
        events: &mut Vec<Observation>,
    ) {
        if current.is_empty() {
            events.push(gap(
                now_ms,
                SourceKind::Interfaces,
                "Interfaces",
                "No observable non-loopback interface",
            ));
        } else if truncated {
            events.push(gap(
                now_ms,
                SourceKind::Interfaces,
                "Interfaces",
                "Interface observation limit reached",
            ));
        }
        let dropped = self
            .counters
            .keys()
            .filter(|key| !current.contains_key(*key))
            .count();
        if dropped > 0 {
            let mut row = gap(
                now_ms,
                SourceKind::Interfaces,
                "Interfaces",
                "Previous network context no longer visible",
            );
            row.count = dropped as u64;
            events.push(row);
        }
        for (key, current_reading) in &current {
            if let Some(last) = self.counters.get(key) {
                events.push(current_reading.interval(key, last).unwrap_or_else(|| {
                    gap(
                        now_ms,
                        SourceKind::Interfaces,
                        key,
                        "Counter reset or time gap · baseline restarted",
                    )
                }));
            }
        }
        self.counters = current;
    }
}

fn gap_count(events: &[Observation]) -> u64 {
    events.iter().filter(|row| row.kind == Kind::Gap).count() as u64
}

fn gap(at_ms: u64, source: SourceKind, subject: &str, detail: &str) -> Observation {
    Observation {
        kind: Kind::Gap,
        source: Some(source),
        at_ms,
        subject: subject.to_owned(),
        detail: detail.to_owned(),
        ..Observation::default()
    }
}

// This is a context hint, not an SSID or a guarantee that two subnets are
// distinct networks. Ignore host bits, temporary IPv6 addresses and MACs.
fn context(name: &str, networks: &[IpNetwork]) -> Option<String> {
    let prefix = networks
        .iter()
        .filter_map(|network| {
            let bits = network.prefix;
            let subnet = match network.addr {
                IpAddr::V4(ip) if (1..=32).contains(&bits) && !ip.is_link_local() => IpAddr::V4(
                    std::net::Ipv4Addr::from_bits(ip.to_bits() & (u32::MAX << (32 - bits))),
                ),
                IpAddr::V6(ip) if (1..=128).contains(&bits) && !ip.is_unicast_link_local() => {
                    IpAddr::V6(std::net::Ipv6Addr::from_bits(
                        ip.to_bits() & (u128::MAX << (128 - bits)),
                    ))
                }
                _ => return None,
            };
            (!network.addr.is_loopback() && !network.addr.is_unspecified())
                .then_some((subnet, bits))
        })
        .min()?;
    let digest = Sha256::digest(format!("{name}/{}/{}", prefix.0, prefix.1));
    let tag = u64::from_be_bytes(digest[..8].try_into().expect("SHA-256 prefix"));
    Some(format!("{name} · {:012x}", tag >> 16))
}

struct Counters {
    at_ms: u64,
    sent: u64,
    received: u64,
    packets_in: u64,
    packets_out: u64,
}

impl Counters {
    fn interval(&self, subject: &str, before: &Self) -> Option<Observation> {
        let duration_ms = self.at_ms.checked_sub(before.at_ms)?;
        if !(1..=MAX_INTERVAL_MS).contains(&duration_ms) {
            return None;
        }
        let sent = self.sent.checked_sub(before.sent)?;
        let received = self.received.checked_sub(before.received)?;
        let count = self
            .packets_in
            .checked_sub(before.packets_in)?
            .saturating_add(self.packets_out.checked_sub(before.packets_out)?);
        Some(Observation {
            at_ms: self.at_ms,
            kind: Kind::Interface,
            source: Some(SourceKind::Interfaces),
            subject: subject.to_owned(),
            detail: format!("{sent} B sent · {received} B received · {count} packets"),
            sent,
            received,
            count,
            duration_ms,
            ..Observation::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_can_move_to_the_blocking_pool() {
        fn assert_send<T: Send>() {}
        assert_send::<Collector>();
    }

    #[test]
    fn addresses_in_one_subnet_share_a_context_and_host_bits_are_omitted() {
        let key = |name: &str, text: &str, prefix| {
            context(
                name,
                &[IpNetwork {
                    addr: text.parse().unwrap(),
                    prefix,
                }],
            )
        };
        let first = key("en0", "192.0.2.3", 24).unwrap();
        assert!(first.starts_with("en0 · "));
        assert!(!first.contains("192.0.2."));
        assert_eq!(first, key("en0", "192.0.2.12", 24).unwrap());
        assert_ne!(first, key("en0", "198.51.100.3", 24).unwrap());
        assert_ne!(first, key("utun0", "192.0.2.3", 24).unwrap());
        assert_eq!(key("en0", "2001:db8::3", 64), key("en0", "2001:db8::5", 64));
        assert_eq!(key("en0", "::1", 128), None);
    }

    #[test]
    fn boot_counts_resets_and_missing_time_do_not_become_transfer_bursts() {
        let mut collector = Collector::default();
        let mut observe = |at_ms, sent| {
            let mut events = Vec::new();
            let reading = Counters {
                at_ms,
                sent,
                received: 500,
                packets_in: sent / 10,
                packets_out: 0,
            };
            collector.observe_counters(
                BTreeMap::from([("en0".into(), reading)]),
                false,
                at_ms,
                &mut events,
            );
            events
        };
        assert!(observe(1000, 1_000_000).is_empty());
        let row = &observe(6000, 1_000_070)[0];
        assert_eq!(
            (row.kind, row.sent, row.received, row.count, row.duration_ms),
            (Kind::Interface, 70, 0, 7, 5000)
        );
        assert_eq!(observe(11000, 10)[0].kind, Kind::Gap);
        assert_eq!(observe(16000, 60)[0].sent, 50);
        assert_eq!(observe(16000, 80)[0].kind, Kind::Gap);
        assert_eq!(observe(60_000, 200_000)[0].kind, Kind::Gap);
        assert_eq!(observe(65_000, 200_000)[0].sent, 0);
    }

    #[test]
    fn network_unavailability_and_disconnect_emit_explicit_gaps_never_safe_state() {
        let mut collector = Collector::default();
        let mut unavailable = Vec::new();
        collector.observe_counters(BTreeMap::new(), false, 1000, &mut unavailable);
        assert_eq!(unavailable.len(), 1);
        assert_eq!(unavailable[0].kind, Kind::Gap);
        assert_eq!(unavailable[0].subject, "Interfaces");
        assert!(unavailable[0]
            .detail
            .contains("No observable non-loopback interface"));
        assert!(!unavailable[0].detail.to_ascii_lowercase().contains("safe"));

        // Seed one interface, then drop it to simulate network disconnect.
        let reading = Counters {
            at_ms: 2000,
            sent: 100,
            received: 200,
            packets_in: 1,
            packets_out: 1,
        };
        let mut seeded = Vec::new();
        collector.observe_counters(
            BTreeMap::from([("en0 · 0123456789ab".into(), reading)]),
            false,
            2000,
            &mut seeded,
        );
        assert!(seeded.is_empty());

        let mut disconnected = Vec::new();
        collector.observe_counters(BTreeMap::new(), false, 7000, &mut disconnected);
        assert!(disconnected.iter().all(|row| row.kind == Kind::Gap));
        assert!(disconnected.iter().any(|row| {
            row.subject == "Interfaces"
                && row
                    .detail
                    .contains("Previous network context no longer visible")
                && row.count == 1
        }));
    }

    #[test]
    fn interface_observations_leave_app_and_host_unassigned() {
        let before = Counters {
            at_ms: 1000,
            sent: 100,
            received: 200,
            packets_in: 1,
            packets_out: 1,
        };
        let after = Counters {
            at_ms: 6000,
            sent: 600,
            received: 900,
            packets_in: 5,
            packets_out: 6,
        };
        let row = after
            .interval("en0 · 0123456789ab", &before)
            .expect("valid interval");
        assert_eq!(row.kind, Kind::Interface);
        assert!(row.app.is_none());
        assert!(row.host.is_none());
        assert!(row.ip.is_none());
        assert!(!row.detail.to_ascii_lowercase().contains("safe"));
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn non_linux_collector_explicitly_labels_missing_socket_visibility() {
        let sources = SourceSelection::default();
        let mut catalog = SourceCatalog::new(&[], sources);
        let tool_events = ToolEvents::default();
        let mut collector = Collector::selected(&tool_events, "test", sources, true);
        let events = collector.sample(1000, &mut catalog);
        let socket_gap = events
            .iter()
            .find(|row| row.kind == Kind::Gap && row.subject == "TCP snapshots")
            .expect("explicit socket visibility gap on non-Linux");
        assert!(socket_gap.detail.contains(
            "Application attribution and socket visibility unavailable on this platform"
        ));
        assert!(!socket_gap.detail.to_ascii_lowercase().contains("safe"));
    }
}
