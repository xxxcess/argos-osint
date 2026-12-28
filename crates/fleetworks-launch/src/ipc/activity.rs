//! Best-effort BBK activity for Venture's display. These hints have no
//! authority to launch, inspect, or control a match. Only fixed categories
//! and bounded numeric pairs cross this channel. No user strings,
//! record IDs, game state or hidden event counts cross this channel.
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};

use anyhow::{ensure, Result};
use sha2::{Digest, Sha256};

use crate::Product;
use fleetworks_bbk_contracts::telemetry::Decision;

const DECISION_VERSION: u8 = 2;
const LIMIT: usize = 384;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ActivityHint {
    Operation(Activity),
    Decision(Decision),
}

fn decision_packet(d: Decision, issued: u64) -> Option<Vec<u8>> {
    if !d.is_valid() {
        return None;
    }
    let mut bytes = Vec::with_capacity(192);
    bytes.push(DECISION_VERSION);
    bytes.extend(issued.to_be_bytes());
    serde_json::to_writer(&mut bytes, &d).ok()?;
    (bytes.len() <= LIMIT).then_some(bytes)
}

fn hint(packet: &[u8], now: u64) -> Option<ActivityHint> {
    if packet.first() != Some(&DECISION_VERSION) {
        return ActivityOperation::decode(packet, now).map(ActivityHint::Operation);
    }
    let issued = u64::from_be_bytes(packet.get(1..9)?.try_into().ok()?);
    if now.checked_sub(issued)? > MAX_AGE_SECS || packet.len() > LIMIT {
        return None;
    }
    let decision: Decision = serde_json::from_slice(&packet[9..]).ok()?;
    decision
        .is_valid()
        .then_some(ActivityHint::Decision(decision))
}

/// Training tools have no player instance. Opt in explicitly, once per process.
/// Use the same private local socket, with no discovery or persistent queue.
pub fn report_training_decision(decision: Decision) {
    static SINK: std::sync::LazyLock<Option<Channel>> = std::sync::LazyLock::new(|| {
        let workspace = std::env::var("FLEETWORKS_CLOUD_WORKSPACE").ok()?;
        if !crate::identifier(&workspace) {
            return None;
        }
        let uid = rust_uid();
        let directory = PathBuf::from(format!("/tmp/fleetworks-{uid}"));
        let meta = directory.symlink_metadata().ok()?;
        if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
            return None;
        }
        Channel::open(Product::Bbk, &workspace, &directory.join("trainer")).ok()
    });
    if let Some(channel) = SINK.as_ref() {
        channel.report(decision);
    }
}

fn rust_uid() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

const VERSION: u8 = 1;
const LEN: usize = 10;
const MAX_AGE_SECS: u64 = 5;

/// One unit of work observed by the local player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Activity {
    pub operation: ActivityOperation,
    pub units: u32,
}

/// Closed vocabulary. Each event describes one command, never a unit or target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ActivityOperation {
    BbkPlanning = 1,
    BbkCommitted = 2,
    BbkRejected = 3,
}

impl ActivityOperation {
    fn packet(self, issued: u64) -> [u8; LEN] {
        let mut packet = [0; LEN];
        packet[0] = VERSION;
        packet[1] = self as u8;
        packet[2..].copy_from_slice(&issued.to_be_bytes());
        packet
    }

    fn decode(packet: &[u8], now: u64) -> Option<Activity> {
        let [VERSION, code, stamp @ ..] = packet else {
            return None;
        };
        let issued = u64::from_be_bytes(stamp.try_into().ok()?);
        if now.checked_sub(issued)? > MAX_AGE_SECS {
            return None;
        }
        let operation = match code {
            1 => Self::BbkPlanning,
            2 => Self::BbkCommitted,
            3 => Self::BbkRejected,
            _ => return None,
        };
        Some(Activity {
            operation,
            units: 1,
        })
    }
}

pub(super) enum Channel {
    Publisher(UnixDatagram, PathBuf),
    Viewer {
        socket: UnixDatagram,
        _bound: BoundPath,
    },
    Disabled,
}

impl Channel {
    // Called under the product/workspace instance lock. Reuse the private
    // launch directory, while avoiding writes to the other product's data.
    pub(super) fn open(product: Product, workspace: &str, launch: &Path) -> Result<Self> {
        if product == Product::Vigil {
            return Ok(Self::Disabled);
        }
        let scope = crate::root()?.join(workspace);
        let digest = Sha256::digest(scope.as_os_str().as_encoded_bytes());
        let path = launch.with_file_name(format!("{digest:x}.a"));
        if product == Product::Bbk {
            let socket = UnixDatagram::unbound()?;
            socket.set_nonblocking(true)?;
            return Ok(Self::Publisher(socket, path));
        }
        if let Ok(meta) = path.symlink_metadata() {
            ensure!(meta.file_type().is_socket() && meta.uid() == launch.metadata()?.uid());
            fs::remove_file(&path)?;
        }
        let socket = UnixDatagram::bind(&path)?;
        let inode = path.symlink_metadata()?.ino();
        let bound = BoundPath { path, inode };
        fs::set_permissions(&bound.path, fs::Permissions::from_mode(0o600))?;
        socket.set_nonblocking(true)?;
        Ok(Self::Viewer {
            socket,
            _bound: bound,
        })
    }

    pub(super) fn publish(&self, operation: ActivityOperation) {
        if let Self::Publisher(socket, path) = self {
            if let Ok(now) = crate::now() {
                // No retry, backlog or connection to maintain if Venture is closed.
                let _ = socket.send_to(&operation.packet(now), path);
            }
        }
    }

    pub(super) fn report(&self, decision: Decision) {
        if let Self::Publisher(socket, path) = self {
            if let Some(bytes) = crate::now()
                .ok()
                .and_then(|now| decision_packet(decision, now))
            {
                let _ = socket.send_to(&bytes, path);
            }
        }
    }

    pub(super) fn poll(&self) -> Option<Activity> {
        // A legacy consumer can still receive its next operation hint.
        for _ in 0..16 {
            if let ActivityHint::Operation(op) = self.poll_hint()? {
                return Some(op);
            }
        }
        None
    }

    pub(super) fn poll_hint(&self) -> Option<ActivityHint> {
        let Self::Viewer { socket, .. } = self else {
            return None;
        };
        // One extra byte catches truncation of oversized datagrams.
        let mut packet = [0; LIMIT + 1];
        let n = socket.recv(&mut packet).ok()?;
        hint(&packet[..n], crate::now().ok()?)
    }
}

pub(super) struct BoundPath {
    path: PathBuf,
    inode: u64,
}

impl Drop for BoundPath {
    fn drop(&mut self) {
        if self
            .path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_socket() && m.ino() == self.inode)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lab_datagram_reports_a_reversal_without_identifiers() {
        use fleetworks_bbk_contracts::telemetry::{Basis, Mode};
        let (sender, receiver) = UnixDatagram::pair().unwrap();
        let mut packet = vec![2];
        packet.extend(100_u64.to_be_bytes());
        packet.extend(br#"{"mode":"Kingdoms","options":["Probe","Probe"],"before":[1.0,0.8333333333333334],"after":[0.7081964083214323,0.7180106836087268],"initial":0,"winner":1,"basis":"CueFusion"}"#);
        sender.send(&packet).unwrap();
        let mut buf = [0; LIMIT + 1];
        let n = receiver.recv(&mut buf).unwrap();
        let Some(ActivityHint::Decision(d)) = hint(&buf[..n], 101) else {
            panic!("valid lab packet rejected");
        };
        assert_eq!(d.mode, Mode::Kingdoms);
        assert_eq!(d.basis, Basis::CueFusion);
        assert_eq!((d.initial, d.winner), (Some(0), 1));
        assert!(d.after.unwrap()[1] > d.after.unwrap()[0]);
    }

    #[test]
    fn rejects_invalid_decision_datagrams_and_keeps_legacy_operations() {
        use fleetworks_bbk_contracts::telemetry::{Basis, Choice, Mode};
        let mut d = Decision {
            mode: Mode::Control,
            options: [Choice::Zone, Choice::Hold],
            before: Some([3., 1.]),
            after: Some([1., 2.]),
            initial: Some(0),
            winner: 1,
            basis: Basis::Neural,
        };
        let mut bytes = decision_packet(d, 40).unwrap();
        assert_eq!(hint(&bytes, 41), Some(ActivityHint::Decision(d)));
        assert!(hint(&bytes, 39).is_none());
        assert!(hint(&bytes, 46).is_none());
        for i in 0..bytes.len() {
            assert!(hint(&bytes[..i], 40).is_none());
        }
        bytes.extend([0; LIMIT]);
        assert!(hint(&bytes, 40).is_none());
        d.winner = 2;
        assert!(decision_packet(d, 40).is_none());
        d.winner = 0;
        d.after = Some([f64::NAN, 2.]);
        assert!(decision_packet(d, 40).is_none());
        assert!(matches!(
            hint(&ActivityOperation::BbkPlanning.packet(40), 40),
            Some(ActivityHint::Operation(_))
        ));
    }

    #[test]
    fn rejects_unknown_expired_future_and_malformed_activity() {
        let mut packet = ActivityOperation::BbkCommitted.packet(40);
        assert!(ActivityOperation::decode(&packet, 46).is_none());
        assert!(ActivityOperation::decode(&packet, 39).is_none());
        assert!(ActivityOperation::decode(&packet[..LEN - 1], 40).is_none());
        assert!(ActivityOperation::decode(&[&packet[..], &[0]].concat(), 40).is_none());
        packet[1] = 255;
        assert!(ActivityOperation::decode(&packet, 40).is_none());
        packet[1] = 1;
        packet[0] = 0;
        assert!(ActivityOperation::decode(&packet, 40).is_none());
    }
}
