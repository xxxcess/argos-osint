//! Established TCP sockets visible in this user's current network namespace.
//! Snapshots can miss short connections. No packets, process arguments,
//! file contents, DNS lookups or outbound requests are involved.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use fleetworks_contracts::watch::sources::{SourceAvailability, SourceKind};
use fleetworks_contracts::watch::{Kind, Observation};

const SAMPLE_MS: u64 = SourceKind::TCP_INTERVAL_MS;
const REFRESH_MS: u64 = 300_000;
const TABLE_BYTES: u64 = 128 * 1024;
const MAX_ROWS: usize = 512;
const MAX_PROCESSES: usize = 512;
const MAX_FDS: usize = 8192;
const MAX_EVENTS: usize = 32;

type Endpoint = (SocketAddr, Option<String>);
type Snapshot = BTreeMap<Endpoint, u64>;

#[derive(Default)]
pub(super) struct Sockets {
    sampled_at: Option<u64>,
    published: BTreeMap<Endpoint, (u64, u64)>,
    last_gap: Option<(&'static str, u64)>,
}

impl Sockets {
    pub(super) fn sample(
        &mut self,
        now_ms: u64,
        events: &mut Vec<Observation>,
    ) -> Option<SourceAvailability> {
        if let Some(elapsed) = self.sampled_at.and_then(|last| now_ms.checked_sub(last)) {
            if elapsed < SAMPLE_MS {
                return None;
            }
        } else {
            self.published.clear();
            self.last_gap = None;
        }
        self.sampled_at = Some(now_ms);
        let coverage = match snapshot(Path::new("/proc")) {
            Ok((current, partial)) => self.record(current, partial, now_ms, events),
            Err(error) => {
                self.published.clear();
                self.report_gap("TCP snapshot unavailable", now_ms, events);
                if error.kind() == io::ErrorKind::PermissionDenied {
                    SourceAvailability::Denied
                } else {
                    SourceAvailability::Interrupted
                }
            }
        };
        Some(coverage)
    }

    fn record(
        &mut self,
        current: Snapshot,
        partial: bool,
        now_ms: u64,
        events: &mut Vec<Observation>,
    ) -> SourceAvailability {
        self.published.retain(|key, _| current.contains_key(key));
        let mut emitted = 0;
        for (key, count) in current {
            if self
                .published
                .get(&key)
                .is_some_and(|(n, at)| count == *n && now_ms.saturating_sub(*at) < REFRESH_MS)
            {
                continue;
            }
            if emitted >= MAX_EVENTS {
                self.report_gap("TCP changes exceeded the sample budget", now_ms, events);
                return SourceAvailability::Partial;
            }
            events.push(Observation {
                at_ms: now_ms,
                kind: Kind::Socket,
                source: Some(SourceKind::TcpSockets),
                subject: key.0.to_string(),
                ip: Some(key.0.ip().to_string()),
                app: key.1.clone(),
                detail: format!("{count} established TCP · snapshot only"),
                count,
                ..Observation::default()
            });
            self.published.insert(key, (count, now_ms));
            emitted += 1;
        }
        if partial {
            self.report_gap("Socket coverage or attribution incomplete", now_ms, events);
            SourceAvailability::Partial
        } else {
            self.last_gap = None;
            SourceAvailability::Present
        }
    }

    fn report_gap(&mut self, reason: &'static str, now_ms: u64, events: &mut Vec<Observation>) {
        if self
            .last_gap
            .is_some_and(|(prior, at)| prior == reason && now_ms.saturating_sub(at) < REFRESH_MS)
        {
            return;
        }
        events.push(super::gap(
            now_ms,
            SourceKind::TcpSockets,
            "TCP snapshots",
            reason,
        ));
        self.last_gap = Some((reason, now_ms));
    }
}

fn snapshot(root: &Path) -> io::Result<(Snapshot, bool)> {
    let uid = fs::metadata(root.join("self"))?.uid();
    let mut partial = false;
    let mut rows = Vec::new();
    let mut available = false;
    let mut denied = false;
    for table in ["self/net/tcp", "self/net/tcp6"] {
        let file = match fs::File::open(root.join(table)) {
            Ok(file) => file,
            Err(error) => {
                denied |= error.kind() == io::ErrorKind::PermissionDenied;
                partial = true;
                continue;
            }
        };
        available = true;
        let mut reader = BufReader::new(file.take(TABLE_BYTES));
        for line in reader.by_ref().lines().skip(1) {
            let Ok(line) = line else {
                partial = true;
                break;
            };
            if let Some(row) = endpoint(&line, uid) {
                if rows.len() >= MAX_ROWS {
                    partial = true;
                    break;
                }
                rows.push(row);
            }
        }
        partial |= reader.into_inner().limit() == 0;
    }
    if !available {
        return Err(if denied {
            io::ErrorKind::PermissionDenied.into()
        } else {
            io::Error::other("TCP tables unavailable")
        });
    }
    let mut owners = HashMap::new();
    if !rows.is_empty() {
        for (_, inode) in &rows {
            owners.insert(*inode, None);
        }
        attribute(root, uid, &mut owners);
    }
    let mut groups = Snapshot::new();
    for (address, inode) in rows {
        let app = owners.get(&inode).cloned().flatten();
        partial |= app.is_none();
        *groups.entry((address, app)).or_default() += 1;
    }
    Ok((groups, partial))
}

fn endpoint(line: &str, uid: u32) -> Option<(SocketAddr, u64)> {
    let mut fields = line.split_ascii_whitespace();
    let remote = fields.nth(2)?;
    if fields.next()? != "01" || fields.nth(3)?.parse::<u32>().ok()? != uid {
        return None;
    }
    let inode = fields.nth(1)?.parse::<u64>().ok()?;
    let (encoded, port) = remote.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    // /proc encodes addresses in native-endian 32-bit words, including IPv6.
    let word = |part: &str| u32::from_str_radix(part, 16).ok().map(u32::to_ne_bytes);
    let ip = match encoded.len() {
        8 => IpAddr::from(word(encoded)?),
        32 if encoded.is_ascii() => {
            let mut bytes = [0_u8; 16];
            for (index, dest) in bytes.chunks_exact_mut(4).enumerate() {
                dest.copy_from_slice(&word(&encoded[index * 8..index * 8 + 8])?);
            }
            IpAddr::from(bytes).to_canonical()
        }
        _ => return None,
    };
    if ip.is_loopback() || ip.is_unspecified() || port == 0 {
        return None;
    }
    Some((SocketAddr::new(ip, port), inode))
}

// Never follow an fd link into the filesystem. Read only a bounded process
// label and only when a socket inode in the table matched.
fn attribute(root: &Path, uid: u32, owners: &mut HashMap<u64, Option<String>>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut remaining = MAX_FDS;
    for entry in entries.take(MAX_PROCESSES).flatten() {
        if entry.file_name().to_string_lossy().parse::<u32>().is_err()
            || !entry.metadata().is_ok_and(|m| m.is_dir() && m.uid() == uid)
        {
            continue;
        }
        let Ok(fds) = fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        let mut label = None;
        for fd in fds {
            if remaining == 0 {
                return;
            }
            remaining -= 1;
            let Ok(fd) = fd else { continue };
            let Ok(target) = fs::read_link(fd.path()) else {
                continue;
            };
            let Some(id) = target
                .to_str()
                .and_then(|s| s.strip_prefix("socket:["))
                .and_then(|s| s.strip_suffix(']'))
                .and_then(|s| s.parse::<u64>().ok())
            else {
                continue;
            };
            let Some(owner) = owners.get_mut(&id) else {
                continue;
            };
            let label = label.get_or_insert_with(|| {
                let mut name = String::new();
                fs::File::open(entry.path().join("comm"))
                    .ok()?
                    .take(64)
                    .read_to_string(&mut name)
                    .ok()?;
                name.retain(|c| !c.is_control());
                (!name.is_empty()).then_some(name)
            });
            *owner = label.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    const TCP4: &str = "0: 00000000:C912 2A7100CB:01BB 01 0:0 0:0 0 7 0 39";
    const TCP6: &str = "0: 00000000:C912 B80D0120000000000000000001000000:01BB 01 0:0 0:0 0 7 0 41";

    #[test]
    #[cfg(target_endian = "little")]
    fn ipv4_and_ipv6_observe_only_owned_non_loopback_established_endpoints() {
        assert_eq!(
            endpoint(TCP4, 7),
            Some(("203.0.113.42:443".parse().unwrap(), 39))
        );
        assert_eq!(
            endpoint(TCP6, 7),
            Some(("[2001:db8::1]:443".parse().unwrap(), 41))
        );
        assert!(endpoint(TCP4, 8).is_none());
        assert!(endpoint(&TCP4.replace(" 01 ", " 0A "), 7).is_none());
        assert!(endpoint(&TCP4.replace("2A7100CB", "0100007F"), 7).is_none());
        assert!(endpoint("malformed", 7).is_none());
    }

    #[test]
    fn a_missing_process_label_keeps_the_socket_but_marks_partial_visibility() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("self/net")).unwrap();
        let uid = fs::metadata(root).unwrap().uid();
        let row = TCP4.replace(" 7 ", &format!(" {uid} "));
        fs::write(root.join("self/net/tcp"), format!("header\n{row}\n")).unwrap();
        fs::write(root.join("self/net/tcp6"), "header\n").unwrap();
        let (observed, partial) = snapshot(root).unwrap();
        assert!(partial);
        assert_eq!(observed.values().sum::<u64>(), 1);
        fs::create_dir_all(root.join("1/fd")).unwrap();
        fs::write(root.join("1/comm"), "Browser\n").unwrap();
        symlink("socket:[39]", root.join("1/fd/5")).unwrap();
        let (observed, partial) = snapshot(root).unwrap();
        assert!(!partial);
        assert_eq!(
            observed.keys().next().unwrap().1.as_deref(),
            Some("Browser")
        );
    }

    #[test]
    fn unchanged_snapshots_are_suppressed_and_later_changes_are_recorded() {
        let mut sockets = Sockets::default();
        let endpoint = ("203.0.113.42:443".parse().unwrap(), None);
        let mut events = Vec::new();
        for (time, count) in [(1000, 1), (16000, 1), (31000, 2)] {
            sockets.record(
                BTreeMap::from([(endpoint.clone(), count)]),
                false,
                time,
                &mut events,
            );
        }
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].count, 2);
        assert_eq!(events[1].at_ms, 31000);
    }
}
