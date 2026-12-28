//! Best-effort BBK activity for Venture's display. These hints have no
//! authority to launch, inspect, or control a match. No payload strings,
//! record IDs, game state or hidden event counts cross this channel.
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};

use anyhow::{ensure, Result};
use sha2::{Digest, Sha256};

use crate::Product;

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

    pub(super) fn poll(&self) -> Option<Activity> {
        let Self::Viewer { socket, .. } = self else {
            return None;
        };
        // One extra byte catches truncation of oversized datagrams.
        let mut packet = [0; LEN + 1];
        let n = socket.recv(&mut packet).ok()?;
        ActivityOperation::decode(&packet[..n], crate::now().ok()?)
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
