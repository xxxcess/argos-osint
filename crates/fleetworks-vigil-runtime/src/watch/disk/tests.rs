use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::PathBuf;

use fleetworks_contracts::watch::sources::{SourceAvailability, SourceKind};
use fleetworks_contracts::watch::Kind;
use sha2::{Digest, Sha256};

use super::{Collector, Pending, Revision};

fn workspace() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temporary workspace");
    let root = dir.path().canonicalize().expect("real path");
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).expect("private root");
    (dir, root)
}

#[test]
fn observes_staged_revision_once_redacts_url_and_reports_removal() {
    let (_dir, root) = workspace();
    fs::create_dir(root.join("staged-datasets")).unwrap();
    let name = "staged-datasets/example.csv";
    let path = root.join(name);
    let data = b"host\nhttps://person:password@RELAY.invalid:443/file?secret=1\n";
    fs::write(&path, data).unwrap();
    let mut scan = Collector::new(true, true);
    let events = scan.sample(&root, 1);
    assert_eq!(events.len(), 1);
    let first = &events[0];
    assert_eq!(first.subject, name);
    assert_eq!(first.host.as_deref(), Some("relay.invalid"));
    assert_eq!(first.count, data.len() as u64);
    assert_eq!(first.sha256, Some(format!("{:x}", Sha256::digest(data))));
    let saved = serde_json::to_string(first).unwrap();
    for fragment in ["password", "secret=", "/file", "https://"] {
        assert!(!saved.contains(fragment));
    }
    assert!(scan.sample(&root, 2).is_empty());
    fs::write(&path, b"\x7fELFexample").unwrap();
    let updated = scan.sample(&root, 3);
    assert_eq!(updated.len(), 1);
    assert!(updated[0].warning.is_some());
    assert_ne!(first.sha256, updated[0].sha256);
    assert_eq!(updated[0].host, None);
    fs::remove_file(path).unwrap();
    let removed = scan.sample(&root, 4);
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].kind, Kind::Removed);
    assert_eq!(removed[0].subject, name);
    assert!(scan.sample(&root, 5).is_empty());
}

#[test]
fn ignores_links_private_configuration_and_engine_storage() {
    let (_dir, root) = workspace();
    let (_outside, outside) = workspace();
    let original = outside.join("private.txt");
    fs::write(&original, "outside").unwrap();
    symlink(&original, root.join("other.txt")).unwrap();
    symlink(&outside, root.join("escape")).unwrap();
    fs::hard_link(&original, root.join("alias.txt")).unwrap();
    for name in [
        "resource-preferences.json",
        ".env",
        "auth.json",
        "creds.pem",
    ] {
        fs::write(root.join(name), "private").unwrap();
    }
    for name in ["jobs", "models", "surreal", "context", "search", ".git"] {
        let path = root.join(name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("data"), "private").unwrap();
    }
    let mut scan = Collector::new(true, true);
    assert!(scan.sample(&root, 1).is_empty());
    // Neither a symlinked root nor a different real directory changes scope.
    assert_eq!(scan.sample(&root.join("escape"), 2)[0].kind, Kind::Gap);
    assert!(scan.sample(&root, 3).is_empty());
    let mut scan = Collector::new(true, true);
    assert!(scan.sample(&root, 1).is_empty());
    assert_eq!(scan.sample(&outside, 3)[0].kind, Kind::Gap);
}

#[test]
fn partial_hash_never_mixes_revisions_or_follows_a_substituted_directory() {
    let (_dir, root) = workspace();
    let start = root.join("first");
    fs::create_dir(&start).unwrap();
    fs::write(start.join("file"), b"abcdef").unwrap();
    let dir = super::open_root(&root).unwrap();
    let file = super::open_file(&dir, "first/file").unwrap();
    let mut job = Pending {
        path: "first/file".to_owned(),
        revision: Revision::read(&file).unwrap(),
        digest: Some(Sha256::new()),
        extract_hosts: true,
        offset: 0,
        host: None,
        disguised: false,
    };
    let mut buffer = [0; 8];
    assert!(!job.advance(&dir, &mut buffer, 2).unwrap());
    fs::rename(&start, root.join("previous")).unwrap();
    symlink(root.join("previous"), &start).unwrap();
    assert!(job.advance(&dir, &mut buffer, 2).is_err());
    fs::remove_file(&start).unwrap();
    fs::create_dir(&start).unwrap();
    fs::write(start.join("file"), b"abcdef").unwrap();
    assert!(job.advance(&dir, &mut buffer, 2).is_err());
    assert_eq!(job.offset, 2);
}

#[test]
fn pages_without_starving_later_files_or_fabricating_deletions() {
    let (_dir, root) = workspace();
    for id in 0..super::MAX_EVENTS + 3 {
        fs::write(root.join(format!("{id}.csv")), b"sample").unwrap();
    }
    let mut scan = Collector::new(true, true);
    let first = scan.sample(&root, 1);
    assert_eq!(first.len(), super::MAX_EVENTS);
    assert_eq!(scan.coverage.metadata, SourceAvailability::Partial);
    let second = scan.sample(&root, 2);
    assert_eq!(second.len(), 3);
    assert_eq!(scan.coverage.metadata, SourceAvailability::Partial);
    assert!(first
        .iter()
        .chain(&second)
        .all(|event| event.kind == Kind::File));
    assert!(scan.sample(&root, 3).is_empty());
    assert_eq!(scan.coverage.metadata, SourceAvailability::Present);
}

#[test]
fn finishes_large_digest_without_persisting_prefix_or_partial_digest() {
    let (_dir, root) = workspace();
    let path = root.join("large.txt");
    let file = fs::File::create(&path).unwrap();
    file.set_len(super::SLICE + 1).unwrap();
    let mut scan = Collector::new(true, true);
    let first = scan.sample(&root, 1);
    assert_eq!(first.len(), 1);
    assert!(first[0].sha256.is_none());
    assert_eq!(first[0].source, Some(SourceKind::FileMetadata));
    let complete = scan.sample(&root, 2);
    assert_eq!(complete.len(), 1);
    assert_eq!(complete[0].source, Some(SourceKind::FileHashes));
    assert_eq!(
        complete[0].sha256,
        Some(format!("{:x}", Sha256::digest(fs::read(&path).unwrap())))
    );
    assert!(scan.sample(&root, 3).is_empty());
}

#[test]
fn rejects_truncated_or_oversized_url_candidates() {
    assert_eq!(super::first_host(b"https://truncated.inva", false), None);
    let oversized = format!("https://relay.invalid/{}", "x".repeat(3000));
    assert_eq!(super::first_host(oversized.as_bytes(), true), None);
    assert_eq!(super::first_host(b"file:///etc/config", true), None);
}

#[test]
fn denied_scope_permissions_and_revocation_yield_zero_file_observations() {
    let (_dir, root) = workspace();
    fs::write(root.join("visible.csv"), b"a,b\n1,2\n").unwrap();

    // Relative path, root `/`, and non-existent path are refused with an explicit gap.
    let mut scan = Collector::new(true, true);
    for denied in [
        PathBuf::from("relative/path"),
        PathBuf::from("/"),
        root.join("missing-scope"),
    ] {
        let events = scan.sample(&denied, 1);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, Kind::Gap);
        assert_eq!(events[0].subject, "Scoped files");
    }

    // Group/world-accessible root violates private scope permissions.
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    let loose = scan.sample(&root, 2);
    assert_eq!(loose.len(), 1);
    assert_eq!(loose[0].kind, Kind::Gap);

    // Restore private permissions, confirm scan works, then revoke with 0o000.
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let ok = scan.sample(&root, 3);
    assert_eq!(ok.len(), 1);
    assert_eq!(ok[0].kind, Kind::File);

    fs::set_permissions(&root, fs::Permissions::from_mode(0o000)).unwrap();
    let revoked = scan.sample(&root, 4);
    // Restore permissions immediately so TempDir cleanup always succeeds.
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(revoked.len(), 1);
    assert_eq!(revoked[0].kind, Kind::Gap);
    assert_eq!(scan.coverage.metadata, SourceAvailability::Denied);
    assert!(revoked.iter().all(|row| row.kind != Kind::File));
    fs::write(root.join("new.csv"), "new observation").unwrap();
    assert!(scan.sample(&root, 5).is_empty());
    assert_eq!(scan.coverage.sampled_at_ms, Some(4));
}

#[test]
fn metadata_covers_unreadable_file_without_inspecting_content() {
    let (_dir, root) = workspace();
    let path = root.join("sample.csv");
    let bytes = b"\x7fELF https://example.invalid/secret\n";
    fs::write(&path, bytes).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();

    let mut scan = Collector::new(false, false);
    let events = scan.sample(&root, 1);
    assert_eq!(scan.coverage.metadata, SourceAvailability::Present);
    assert_eq!(events.len(), 1);
    let file = &events[0];
    assert_eq!(file.kind, Kind::File);
    assert_eq!(file.source, Some(SourceKind::FileMetadata));
    assert_eq!(file.count, bytes.len() as u64);
    assert!(file.sha256.is_none() && file.host.is_none() && file.warning.is_none());

    fs::remove_file(&path).unwrap();
    let removed = scan.sample(&root, 2);
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].kind, Kind::Removed);
    assert_eq!(scan.coverage.metadata, SourceAvailability::Present);
}

#[test]
fn file_hash_and_host_choices_are_independent() {
    let (_dir, root) = workspace();
    let path = root.join("observed.csv");
    let bytes = b"\x7fELF https://example.invalid/private\n";
    fs::write(&path, bytes).unwrap();

    let mut hashes = Collector::new(true, false);
    let rows = hashes.sample(&root, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].sha256, Some(format!("{:x}", Sha256::digest(bytes))));
    assert!(rows[0].warning.is_some());
    assert!(rows[0].host.is_none());

    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(super::SLICE + 1)
        .unwrap();
    let mut hosts = Collector::new(false, true);
    let rows = hosts.sample(&root, 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].host.as_deref(), Some("example.invalid"));
    assert!(rows[0].sha256.is_none() && rows[0].warning.is_none());
    assert!(hosts.pending.is_empty());
}
