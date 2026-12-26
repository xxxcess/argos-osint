//! Incremental, read-only observations of a single Embedded workstation.
//!
//! Called on the blocking pool. A paged walk discovers changes, while large
//! revisions share a second round-robin hashing budget. Neither walk nor
//! content reads follow links. No file bodies are retained between samples.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path};
use std::sync::LazyLock;

use fleetworks_contracts::watch::sources::{SourceAvailability, SourceCatalog, SourceKind};
use fleetworks_contracts::watch::{Kind, Observation};
use regex::bytes::Regex;
use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags, Stat};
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
        Self::from_stat(fs::fstat(file)?)
    }

    // libc and the Linux raw backend use different integer widths.
    #[allow(clippy::unnecessary_cast)]
    fn from_stat(stat: Stat) -> io::Result<Self> {
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile || stat.st_nlink != 1 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            inode: stat.st_ino as u64,
            bytes: stat.st_size as u64,
            modified: (stat.st_mtime as i64, stat.st_mtime_nsec as i64),
            changed: (stat.st_ctime as i64, stat.st_ctime_nsec as i64),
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
    digest: Option<Sha256>,
    extract_hosts: bool,
    offset: u64,
    host: Option<String>,
    disguised: bool,
}

pub(super) struct Collector {
    hashes: bool,
    hosts: bool,
    coverage: Coverage,
    identity: Option<(u64, u64)>,
    scope_revoked: bool,
    directories: Vec<Frame>,
    // The flag marks this walk. Content availability is tracked separately.
    known: BTreeMap<String, (Revision, bool)>,
    content_missing: BTreeSet<String>,
    missing: VecDeque<String>,
    pending: VecDeque<Pending>,
}

struct Coverage {
    sampled_at_ms: Option<u64>,
    metadata: SourceAvailability,
    content: SourceAvailability,
    metadata_gaps: u64,
    content_gaps: u64,
}

fn gap(at_ms: u64, kind: SourceKind, detail: &str) -> Observation {
    Observation {
        at_ms,
        kind: Kind::Gap,
        source: Some(kind),
        subject: if kind == SourceKind::FileMetadata {
            "Scoped files"
        } else {
            kind.label()
        }
        .into(),
        detail: detail.into(),
        ..Observation::default()
    }
}

impl Collector {
    pub(super) fn new(hashes: bool, hosts: bool) -> Self {
        Self {
            hashes,
            hosts,
            coverage: Coverage {
                sampled_at_ms: None,
                metadata: SourceAvailability::Starting,
                content: SourceAvailability::Starting,
                metadata_gaps: 0,
                content_gaps: 0,
            },
            identity: None,
            scope_revoked: false,
            directories: Vec::new(),
            known: BTreeMap::new(),
            content_missing: BTreeSet::new(),
            missing: VecDeque::new(),
            pending: VecDeque::new(),
        }
    }

    pub(super) fn record_coverage(&self, catalog: &mut SourceCatalog) {
        let Some(now_ms) = self.coverage.sampled_at_ms else {
            return;
        };
        catalog.record(
            SourceKind::FileMetadata,
            self.coverage.metadata,
            now_ms,
            self.coverage.metadata_gaps,
        );
        for kind in [SourceKind::FileHashes, SourceKind::FileHosts] {
            catalog.record(
                kind,
                self.coverage.content,
                now_ms,
                self.coverage.metadata_gaps + self.coverage.content_gaps,
            );
        }
    }

    pub(super) fn sample(&mut self, root: &Path, now_ms: u64) -> Vec<Observation> {
        if self.scope_revoked {
            return Vec::new();
        }
        let dir = match open_root(root) {
            Ok(dir) => dir,
            Err(error) => return self.unavailable(now_ms, error),
        };
        let stat = match fs::fstat(&dir) {
            Ok(stat) => stat,
            Err(error) => return self.unavailable(now_ms, error.into()),
        };
        #[allow(clippy::unnecessary_cast)]
        let identity = (stat.st_dev as u64, stat.st_ino);
        if *self.identity.get_or_insert(identity) != identity {
            return self.unavailable(now_ms, io::ErrorKind::InvalidData.into());
        }

        let continued_scan = !self.directories.is_empty() || !self.missing.is_empty();
        let mut scan_complete = false;
        let mut events = Vec::new();
        let mut metadata_gaps = 0;
        let mut content_gaps = 0;
        let mut buffer = if self.hashes || self.hosts {
            vec![0; BLOCK]
        } else {
            Vec::new()
        };
        if let Some(mut job) = self.pending.pop_front() {
            match job.advance(&dir, &mut buffer, SLICE) {
                Ok(true) => {
                    let digest = job.sha256();
                    events.push(job.event(
                        now_ms,
                        "Hash completed",
                        digest,
                        SourceKind::FileHashes,
                    ));
                    self.content_missing.remove(&job.path);
                }
                Ok(false) => self.pending.push_back(job),
                Err(_) => {
                    content_gaps += 1;
                    self.content_missing.insert(job.path);
                }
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
                match stat_file(&dir, &path) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        self.known.remove(&path);
                        self.content_missing.remove(&path);
                        events.push(Observation {
                            at_ms: now_ms,
                            kind: Kind::Removed,
                            source: Some(SourceKind::FileMetadata),
                            subject: path,
                            detail: "File removed".into(),
                            ..Observation::default()
                        });
                    }
                    Err(_) => metadata_gaps += 1,
                    Ok(_) => {}
                }
                if self.missing.is_empty() {
                    scan_complete = true;
                    break;
                }
                continue;
            }
            if self.directories.is_empty() {
                let directory = match Dir::read_from(&dir) {
                    Ok(directory) => directory,
                    Err(error) => return self.unavailable(now_ms, error.into()),
                };
                self.directories.push(Frame {
                    relative: String::new(),
                    directory,
                });
            }
            let entry = self.next_entry(&dir);
            if self.directories.is_empty() {
                metadata_gaps += u64::from(entry.is_err());
                for (path, (_, seen)) in &mut self.known {
                    if !*seen {
                        self.missing.push_back(path.clone());
                    }
                    *seen = false;
                }
                if self.missing.is_empty() {
                    scan_complete = true;
                    break;
                }
                continue;
            }
            let path = match entry {
                Ok(Some(path)) => path,
                Ok(None) => continue,
                Err(_) => {
                    metadata_gaps += 1;
                    continue;
                }
            };
            let Ok(revision) = stat_file(&dir, &path).and_then(Revision::from_stat) else {
                metadata_gaps += 1;
                continue;
            };
            if let Some((previous, seen)) = self.known.get_mut(&path) {
                *seen = true;
                if *previous == revision {
                    continue;
                }
            } else if self.known.len() >= MAX_FILES {
                metadata_gaps += 1;
                continue;
            }
            if self.pending.iter().any(|job| job.path == path) {
                continue;
            }
            let mut job = Pending {
                path,
                revision,
                digest: self.hashes.then(Sha256::new),
                extract_hosts: self.hosts,
                offset: 0,
                host: None,
                disguised: false,
            };
            let action = self.revision_action(&job.path);
            if buffer.is_empty() {
                events.push(job.event(now_ms, action, None, SourceKind::FileMetadata));
                self.known.insert(job.path, (job.revision, true));
                continue;
            }
            if self.hashes && revision.bytes > budget && self.pending.len() >= MAX_PENDING {
                content_gaps += 1;
                events.push(job.event(now_ms, action, None, SourceKind::FileMetadata));
                self.content_missing.insert(job.path.clone());
                self.known.insert(job.path, (job.revision, true));
                continue;
            }
            let result = job.advance(&dir, &mut buffer, budget);
            let attempted = if self.hashes {
                revision.bytes
            } else {
                revision.bytes.min(BLOCK as u64)
            };
            budget -= attempted.min(budget);
            match result {
                Ok(true) => {
                    let digest = job.sha256();
                    events.push(job.event(now_ms, action, digest, SourceKind::FileMetadata));
                    self.content_missing.remove(&job.path);
                    self.known.insert(job.path, (job.revision, true));
                }
                Ok(false) => {
                    events.push(job.event(now_ms, "Hash pending", None, SourceKind::FileMetadata));
                    self.content_missing.remove(&job.path);
                    self.known.insert(job.path.clone(), (job.revision, true));
                    self.pending.push_back(job);
                }
                Err(_) => {
                    content_gaps += 1;
                    job.host = None;
                    job.disguised = false;
                    events.push(job.event(now_ms, action, None, SourceKind::FileMetadata));
                    self.content_missing.insert(job.path.clone());
                    self.known.insert(job.path, (job.revision, true));
                }
            }
        }
        if metadata_gaps > 0 {
            events.push(gap(
                now_ms,
                SourceKind::FileMetadata,
                "Partial scan · unreadable, changing or unsupported entries",
            ));
        }
        if content_gaps > 0 {
            for (kind, enabled) in [
                (SourceKind::FileHashes, self.hashes),
                (SourceKind::FileHosts, self.hosts),
            ] {
                if enabled {
                    events.push(gap(
                        now_ms,
                        kind,
                        "Some eligible revisions could not be read within scope or budget",
                    ));
                }
            }
        }
        // Discard this entire page if the selected directory moved.
        if let Err(error) = open_root(root).and_then(|fd| same_object(&dir, &fd)) {
            return self.unavailable(now_ms, error);
        }
        let comparable = scan_complete && !continued_scan && metadata_gaps == 0;
        self.coverage = Coverage {
            sampled_at_ms: Some(now_ms),
            metadata: if comparable {
                SourceAvailability::Present
            } else {
                SourceAvailability::Partial
            },
            content: if comparable
                && self.pending.is_empty()
                && self.content_missing.is_empty()
                && content_gaps == 0
            {
                SourceAvailability::Present
            } else {
                SourceAvailability::Partial
            },
            metadata_gaps,
            content_gaps: (self.content_missing.len() as u64).max(content_gaps),
        };
        events
    }

    fn revision_action(&self, path: &str) -> &'static str {
        if self.known.contains_key(path) {
            "Changed"
        } else {
            "Observed"
        }
    }

    fn unavailable(&mut self, now_ms: u64, error: io::Error) -> Vec<Observation> {
        self.scope_revoked = self.identity.is_some();
        self.directories.clear();
        self.known.clear();
        self.content_missing.clear();
        self.missing.clear();
        self.pending.clear();
        let (availability, detail) = if error.kind() == io::ErrorKind::PermissionDenied {
            (
                SourceAvailability::Denied,
                "Workstation file scope permission denied",
            )
        } else {
            (
                SourceAvailability::Interrupted,
                "Workstation file scope unavailable or changed",
            )
        };
        self.coverage = Coverage {
            sampled_at_ms: Some(now_ms),
            metadata: availability,
            content: availability,
            metadata_gaps: 1,
            content_gaps: 0,
        };
        vec![gap(now_ms, SourceKind::FileMetadata, detail)]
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
    if metadata.st_uid != rustix::process::geteuid().as_raw()
        || metadata.st_mode & 0o077 != 0
        || metadata.st_mode & 0o500 != 0o500
    {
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
        let mode = if names.peek().is_some() {
            DIRECTORY
        } else {
            flags
        };
        let expected = if mode == DIRECTORY {
            FileType::Directory
        } else {
            FileType::RegularFile
        };
        let entry = checked_entry(&base, &parent, name, expected)?;
        let child = fs::openat(&parent, name, mode, Mode::empty())?;
        let opened = fs::fstat(&child)?;
        if opened.st_dev != entry.st_dev || opened.st_ino != entry.st_ino {
            return Err(io::ErrorKind::InvalidData.into());
        }
        parent = child;
    }
    Ok(parent)
}

fn checked_entry(
    base: &Stat,
    parent: &OwnedFd,
    name: &str,
    expected: FileType,
) -> io::Result<Stat> {
    if name.is_empty() || name.starts_with('.') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let status = fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(status.st_mode) != expected
        || status.st_uid != base.st_uid
        || status.st_dev != base.st_dev
        || (expected == FileType::RegularFile && status.st_nlink != 1)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(status)
}

fn stat_file(root: &OwnedFd, relative: &str) -> io::Result<Stat> {
    let base = fs::fstat(root)?;
    let (parent, name) = match relative.rsplit_once('/') {
        Some((parent, name)) => (Some(open_child(root, parent, DIRECTORY)?), name),
        None => (None, relative),
    };
    checked_entry(
        &base,
        parent.as_ref().unwrap_or(root),
        name,
        FileType::RegularFile,
    )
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
        let target = if self.digest.is_some() {
            self.revision.bytes
        } else {
            self.revision.bytes.min(BLOCK as u64)
        };
        let end = target.min(self.offset.saturating_add(limit));
        while self.offset < end {
            let count = (end - self.offset).min(buffer.len() as u64) as usize;
            file.read_exact(&mut buffer[..count])?;
            let bytes = &buffer[..count];
            if self.offset == 0 {
                if self.extract_hosts {
                    self.host = first_host(bytes, self.revision.bytes == count as u64);
                }
                if self.digest.is_some() {
                    self.disguised = executable_in_document(&self.path, bytes);
                }
            }
            if let Some(digest) = &mut self.digest {
                digest.update(bytes);
            }
            self.offset += count as u64;
        }
        if Revision::read(&file)? != self.revision
            || Revision::read(&open_file(root, &self.path)?)? != self.revision
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(self.offset == target)
    }

    fn sha256(&mut self) -> Option<String> {
        self.digest
            .take()
            .map(|digest| format!("{:x}", digest.finalize()))
    }

    fn event(
        &self,
        at_ms: u64,
        action: &str,
        sha256: Option<String>,
        source: SourceKind,
    ) -> Observation {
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
            source: Some(source),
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
