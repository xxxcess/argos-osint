//! Incremental, read-only observations of a single Embedded workstation.
//!
//! Called on the blocking pool. A paged walk discovers changes, while large
//! revisions share a second round-robin hashing budget. Neither walk nor
//! content reads follow links. No file bodies are retained between samples.

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};
use std::sync::LazyLock;

use fleetworks_contracts::watch::{Kind, Observation};
use regex::bytes::Regex;
use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
use sha2::{Digest, Sha256};
use url::Url;

const WALK_ENTRIES: usize = 512;
const MAX_EVENTS: usize = 24;
const MAX_FILES: usize = 4096;
const MAX_PENDING: usize = 16;
const MAX_DEPTH: usize = 16;
const MAX_PATH: usize = 384;
const BLOCK: usize = 64 * 1024;
const SLICE: u64 = 8 * 1024 * 1024;
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW);
const EICAR_SHA256: &str = "275a021bbfb6489e54d471899f7db9d1663fc695ec2fe2a2c4538aabf651fd0f";

#[derive(Clone, Copy, Eq, PartialEq)]
struct Revision {
    inode: u64,
    bytes: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Revision {
    fn read(file: &File) -> io::Result<Self> {
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            inode: meta.ino(),
            bytes: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }
}

struct Frame {
    relative: String,
    directory: Dir,
}

struct Pending {
    path: String,
    revision: Revision,
    digest: Sha256,
    offset: u64,
    host: Option<String>,
    disguised: bool,
}

#[derive(Default)]
pub(super) struct Collector {
    identity: Option<(u64, u64)>,
    directories: Vec<Frame>,
    // Only a fully observed revision is cached. The flag marks this walk.
    known: BTreeMap<String, (Revision, bool)>,
    missing: VecDeque<String>,
    pending: VecDeque<Pending>,
}

fn gap(at_ms: u64) -> Observation {
    Observation {
        at_ms,
        kind: Kind::Gap,
        subject: "Scoped files".into(),
        detail: "Partial scan · unreadable, changing or unsupported entries".into(),
        ..Observation::default()
    }
}

impl Collector {
    pub(super) fn sample(&mut self, root: &Path, now_ms: u64) -> Vec<Observation> {
        let Ok(dir) = open_root(root) else {
            return vec![gap(now_ms)];
        };
        let Ok(stat) = fs::fstat(&dir) else {
            return vec![gap(now_ms)];
        };
        #[allow(clippy::unnecessary_cast)]
        let identity = (stat.st_dev as u64, stat.st_ino);
        if *self.identity.get_or_insert(identity) != identity {
            return vec![gap(now_ms)];
        }

        let mut events = Vec::new();
        let mut partial = false;
        let mut buffer = vec![0; BLOCK];
        if let Some(mut job) = self.pending.pop_front() {
            match job.advance(&dir, &mut buffer, SLICE) {
                Ok(true) => self.commit(job, now_ms, &mut events),
                Ok(false) => self.pending.push_back(job),
                Err(_) => partial = true,
            }
        }
        let mut budget = SLICE;
        for _ in 0..WALK_ENTRIES {
            if events.len() >= MAX_EVENTS || budget < BLOCK as u64 {
                break;
            }
            if let Some(path) = self.missing.pop_front() {
                // An iterator can miss a concurrent rename. Confirm absence
                // relative to the selected root before reporting a removal.
                match open_file(&dir, &path) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        self.known.remove(&path);
                        events.push(Observation {
                            at_ms: now_ms,
                            kind: Kind::Removed,
                            subject: path,
                            detail: "File removed".into(),
                            ..Observation::default()
                        });
                    }
                    Err(_) => partial = true,
                    Ok(_) => {}
                }
                continue;
            }
            if self.directories.is_empty() {
                let Ok(directory) = Dir::read_from(&dir) else {
                    return vec![gap(now_ms)];
                };
                self.directories.push(Frame {
                    relative: String::new(),
                    directory,
                });
            }
            let entry = self.next_entry(&dir);
            if self.directories.is_empty() {
                partial |= entry.is_err();
                for (path, (_, seen)) in &mut self.known {
                    if !*seen {
                        self.missing.push_back(path.clone());
                    }
                    *seen = false;
                }
                if self.missing.is_empty() {
                    break;
                }
                continue;
            }
            let path = match entry {
                Ok(Some(path)) => path,
                Ok(None) => continue,
                Err(_) => {
                    partial = true;
                    continue;
                }
            };
            let Ok(file) = open_file(&dir, &path) else {
                partial = true;
                continue;
            };
            let Ok(revision) = Revision::read(&file) else {
                partial = true;
                continue;
            };
            if let Some((previous, seen)) = self.known.get_mut(&path) {
                *seen = true;
                if *previous == revision {
                    continue;
                }
            } else if self.known.len() + self.pending.len() >= MAX_FILES {
                partial = true;
                continue;
            }
            if self.pending.iter().any(|job| job.path == path) {
                continue;
            }
            if revision.bytes > budget && self.pending.len() >= MAX_PENDING {
                partial = true;
                continue;
            }
            let mut job = Pending {
                path,
                revision,
                digest: Sha256::new(),
                offset: 0,
                host: None,
                disguised: false,
            };
            let result = job.advance(&dir, &mut buffer, budget);
            budget -= revision.bytes.min(budget);
            match result {
                Ok(true) => self.commit(job, now_ms, &mut events),
                Ok(false) => {
                    events.push(job.event(now_ms, "Hash pending", None));
                    self.pending.push_back(job);
                }
                Err(_) => partial = true,
            }
        }
        if partial {
            events.push(gap(now_ms));
        }
        // Discard this entire page if the selected directory moved.
        if open_root(root)
            .and_then(|fd| same_object(&dir, &fd))
            .is_err()
        {
            return vec![gap(now_ms)];
        }
        events
    }

    fn commit(&mut self, job: Pending, at_ms: u64, events: &mut Vec<Observation>) {
        let action = if self.known.contains_key(&job.path) {
            "Changed"
        } else {
            "Observed"
        };
        let digest = format!("{:x}", job.digest.clone().finalize());
        events.push(job.event(at_ms, action, Some(digest)));
        self.known.insert(job.path, (job.revision, true));
    }

    fn next_entry(&mut self, root: &OwnedFd) -> io::Result<Option<String>> {
        let depth = self.directories.len();
        let frame = self.directories.last_mut().expect("active directory");
        let entry = match frame.directory.read() {
            Some(Ok(entry)) => entry,
            other => {
                self.directories.pop();
                return other.transpose().map(|_| None).map_err(Into::into);
            }
        };
        let name = entry
            .file_name()
            .to_str()
            .map_err(|_| io::ErrorKind::InvalidData)?;
        if excluded(name) {
            return Ok(None);
        }
        let relative = if frame.relative.is_empty() {
            name.to_owned()
        } else {
            format!("{}/{name}", frame.relative)
        };
        if relative.len() > MAX_PATH || name.chars().any(char::is_control) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let parent = frame.directory.fd()?;
        let status = fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
        match FileType::from_raw_mode(status.st_mode) {
            FileType::Directory => {
                if depth >= MAX_DEPTH {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let fd = open_child(root, &relative, DIRECTORY)?;
                self.directories.push(Frame {
                    relative,
                    directory: Dir::new(fd)?,
                });
                Ok(None)
            }
            FileType::RegularFile if status.st_nlink == 1 => Ok(Some(relative)),
            _ => Ok(None),
        }
    }
}

fn excluded(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.starts_with('.')
        || matches!(
            lower.as_str(),
            "surreal"
                | "jobs"
                | "search"
                | "models"
                | "context"
                | "classifier"
                | "auth.json"
                | "quota.json"
                | "resource-preferences.json"
                | "source-epoch"
                | "config.toml"
                | "id_rsa"
                | "id_ed25519"
                | "node_modules"
                | "target"
        )
        || ["secret", "credential", "password", "token"]
            .iter()
            .any(|part| lower.contains(part))
        || [
            ".key", ".pem", ".p12", ".pfx", ".part", ".sqlite", ".sqlite3", ".db", ".env",
        ]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn open_root(root: &Path) -> io::Result<OwnedFd> {
    if !root.is_absolute() || root.parent().is_none() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut current = fs::open("/", DIRECTORY, Mode::empty())?;
    for component in root.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                current = fs::openat(&current, name, DIRECTORY, Mode::empty())?;
            }
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        }
    }
    let metadata = fs::fstat(&current)?;
    if metadata.st_uid != rustix::process::geteuid().as_raw() || metadata.st_mode & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(current)
}

fn same_object(first: &OwnedFd, second: &OwnedFd) -> io::Result<()> {
    let a = fs::fstat(first)?;
    let b = fs::fstat(second)?;
    if a.st_dev != b.st_dev || a.st_ino != b.st_ino {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

// Relative paths come only from the bounded walk, never from a client.
fn open_child(root: &OwnedFd, relative: &str, flags: OFlags) -> io::Result<OwnedFd> {
    let mut parent = root.try_clone()?;
    let base = fs::fstat(root)?;
    let mut names = relative.split('/').peekable();
    while let Some(name) = names.next() {
        if name.is_empty() || name.starts_with('.') {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mode = if names.peek().is_some() {
            DIRECTORY
        } else {
            flags
        };
        let entry = fs::statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let expected = if mode == DIRECTORY {
            FileType::Directory
        } else {
            FileType::RegularFile
        };
        if FileType::from_raw_mode(entry.st_mode) != expected
            || entry.st_uid != base.st_uid
            || entry.st_dev != base.st_dev
            || (expected == FileType::RegularFile && entry.st_nlink != 1)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let child = fs::openat(&parent, name, mode, Mode::empty())?;
        let opened = fs::fstat(&child)?;
        if opened.st_dev != entry.st_dev || opened.st_ino != entry.st_ino {
            return Err(io::ErrorKind::InvalidData.into());
        }
        parent = child;
    }
    Ok(parent)
}

fn open_file(root: &OwnedFd, relative: &str) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    open_child(root, relative, flags).map(File::from)
}

impl Pending {
    fn advance(&mut self, root: &OwnedFd, buffer: &mut [u8], limit: u64) -> io::Result<bool> {
        let mut file = open_file(root, &self.path)?;
        if Revision::read(&file)? != self.revision {
            return Err(io::ErrorKind::InvalidData.into());
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let end = self.revision.bytes.min(self.offset.saturating_add(limit));
        while self.offset < end {
            let count = (end - self.offset).min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..count])?;
            let bytes = &buffer[..count];
            if self.offset == 0 {
                self.host = first_host(bytes, self.revision.bytes == count as u64);
                self.disguised = executable_in_document(&self.path, bytes);
            }
            self.digest.update(bytes);
            self.offset += count as u64;
        }
        if Revision::read(&file)? != self.revision
            || Revision::read(&open_file(root, &self.path)?)? != self.revision
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(self.offset == self.revision.bytes)
    }

    fn event(&self, at_ms: u64, action: &str, sha256: Option<String>) -> Observation {
        let warning = if sha256.as_deref() == Some(EICAR_SHA256) {
            Some("EICAR antivirus test file".into())
        } else if self.disguised {
            Some("Executable header in a document".into())
        } else {
            None
        };
        Observation {
            at_ms,
            kind: Kind::File,
            subject: self.path.clone(),
            detail: format!("{action} · {} bytes", self.revision.bytes),
            host: self.host.clone(),
            count: self.revision.bytes,
            warning,
            sha256,
            ..Observation::default()
        }
    }
}

fn first_host(bytes: &[u8], complete: bool) -> Option<String> {
    static URL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)\bhttps?://[^\s<>"',]+"#).expect("valid HTTP candidate pattern")
    });
    URL.find_iter(bytes).take(32).find_map(|token| {
        if token.len() > 2048 || (!complete && token.end() == bytes.len()) {
            return None;
        }
        let url = Url::parse(std::str::from_utf8(token.as_bytes()).ok()?).ok()?;
        let host = url.host_str()?.trim_end_matches('.');
        if !host.is_empty() && host.len() <= 253 {
            Some(host.to_owned())
        } else {
            None
        }
    })
}

fn executable_in_document(path: &str, bytes: &[u8]) -> bool {
    let Some((_, extension)) = path.rsplit_once('.') else {
        return false;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "csv" | "json" | "txt" | "pdf" | "jpg" | "png"
    ) && (bytes.starts_with(b"\x7fELF")
        || bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe])
        || bytes.starts_with(&[0xfe, 0xed, 0xfa, 0xcf])
        || bytes.starts_with(b"MZ\x90\0"))
}

#[cfg(test)]
mod tests;
