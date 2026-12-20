//! Private owner-to-owner handoff. Only the registered Embedded owner constructs
//! snapshots. No database path, workstation id or private state crosses IPC.
//! The caller fences Embedded writers before publishing and retains that fence
//! until a verified rollback. All filesystem work belongs on a blocking worker.

use std::collections::BTreeMap;
use std::fs;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::path::PathBuf;

use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

mod bbk;
mod vigil;

#[cfg(test)]
mod tests;

pub const BBK_TABLES: &[&str] = &[
    "bbk_session",
    "bbk_turn",
    "bbk_action",
    "bbk_decision",
    "bbk_event",
    "bbk_entity",
    "bbk_relation",
];
pub const VIGIL_TABLES: &[&str] = &["watch_head", "watch_entry", "watch_hour"];

#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Product {
    Bbk,
    Vigil,
}

impl Product {
    pub fn tables(self) -> &'static [&'static str] {
        match self {
            Self::Bbk => BBK_TABLES,
            Self::Vigil => VIGIL_TABLES,
        }
    }

    fn file(self) -> &'static str {
        match self {
            Self::Bbk => "classic.sqlite3",
            Self::Vigil => "watch-history.sqlite3",
        }
    }
}

/// Source is the registered deployment. Workspace is its opaque, workstation-specific key.
#[derive(Serialize)]
pub struct Snapshot {
    pub source: String,
    pub workspace: String,
    pub owner: String,
    pub product: Product,
    pub tables: BTreeMap<String, Vec<Value>>,
}

impl Snapshot {
    pub fn revision(&self) -> Result<String> {
        let mut digest = Sha256::new();
        serde_json::to_writer(&mut digest, self)?;
        Ok(format!("{:x}", digest.finalize()))
    }

    fn counts(&self) -> BTreeMap<String, usize> {
        self.tables
            .iter()
            .map(|(name, rows)| (name.clone(), rows.len()))
            .collect()
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.owner.trim().is_empty()
                && !self.source.trim().is_empty()
                && !self.workspace.is_empty(),
            "Missing registration"
        );
        ensure!(
            self.tables.len() == self.product.tables().len(),
            "Unexpected inventory"
        );
        for &name in self.product.tables() {
            let rows = self.tables.get(name).context("Missing table")?;
            let mut previous = "";
            for row in rows {
                let id = field(row, "id")?;
                ensure!(id > previous, "Duplicate or unsorted source identity");
                previous = id;
                if matches!(name, "bbk_session" | "watch_hour" | "watch_entry") {
                    ensure!(field(row, "owner")? == self.owner, "Wrong workstation");
                }
            }
        }
        match self.product {
            Product::Bbk => bbk::validate(self),
            Product::Vigil => vigil::validate(self),
        }
    }
}

fn field<'a>(row: &'a Value, key: &str) -> Result<&'a str> {
    row[key].as_str().context("Invalid record field")
}

fn number(row: &Value, key: &str) -> Result<u64> {
    row[key].as_u64().context("Invalid record number")
}

/// A receipt is safe to report without exporting the underlying evidence.
#[derive(Serialize)]
pub struct Receipt {
    pub version: u8,
    pub revision: String,
    pub counts: BTreeMap<String, usize>,
}

/// Exclusive product lease, also taken by the standalone app for its lifetime.
pub struct Lease {
    dir: PathBuf,
    _lock: File,
}

fn private(path: &Path) -> Result<()> {
    let metadata = path.symlink_metadata()?;
    ensure!(!metadata.is_symlink(), "Refusing linked storage");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            metadata.mode() & 0o077 == 0
                && (metadata.is_dir() || (metadata.is_file() && metadata.nlink() == 1)),
            "Storage must be private"
        );
    }
    Ok(())
}

#[cfg(unix)]
#[derive(Default)]
struct ByteCount(u128);

#[cfg(unix)]
impl Write for ByteCount {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 += buf.len() as u128;
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Lease {
    pub fn acquire(dir: &Path) -> Result<Self> {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        // SQLite NOFOLLOW rejects any symlink in its absolute path, including
        // macOS /var -> /private/var. Resolve only the trusted storage parent.
        // Keep the managed directory and all its children subject to link checks.
        let name = dir.file_name().context("Missing workspace directory")?;
        let parent = dir
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        builder.recursive(true).create(parent)?;
        let dir = parent.canonicalize()?.join(name);
        builder.create(&dir)?;
        private(&dir)?;
        let lock_path = dir.join("instance.lock");
        let mut options = File::options();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = options
            .read(true)
            .write(true)
            .create(true)
            .open(&lock_path)?;
        ensure!(
            lock_path.symlink_metadata()?.is_file(),
            "Invalid product lock"
        );
        lock.try_lock()
            .context("Close the product before migrating")?;
        Ok(Self { dir, _lock: lock })
    }

    fn store(&self, product: Product) -> Result<Connection> {
        let path = self.dir.join(product.file());
        if !path.try_exists()? {
            NamedTempFile::new_in(&self.dir)?.persist_noclobber(&path)?;
        }
        private(&path)?;
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        ensure!(matches!(version, 0 | 1), "Unsupported target schema");
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA trusted_schema=OFF;",
        )?;
        Ok(db)
    }

    fn backup_path(&self, revision: &str) -> PathBuf {
        self.dir.join(format!("backup-v1-{revision}.json"))
    }

    fn verify_backup(&self, revision: &str) -> Result<()> {
        let path = self.backup_path(revision);
        private(&path)?;
        let mut hash = Sha256::new();
        io::copy(&mut File::open(path)?, &mut hash)?;
        ensure!(
            format!("{:x}", hash.finalize()) == revision,
            "Backup verification failed"
        );
        Ok(())
    }

    /// Persist and independently read back the source before freezing its owner.
    /// Serialize to a file to avoid holding several complete backups in RAM.
    pub fn backup(&self, snapshot: &Snapshot) -> Result<Receipt> {
        snapshot.validate()?;
        let revision = snapshot.revision()?;
        let path = self.backup_path(&revision);
        if !path.try_exists()? {
            #[cfg(unix)]
            {
                let mut counter = ByteCount::default();
                serde_json::to_writer(&mut counter, snapshot)?;
                let space = rustix::fs::statvfs(&self.dir)?;
                let available = u128::from(space.f_bavail) * u128::from(space.f_frsize);
                ensure!(
                    available >= counter.0 * 5 + 1024 * 1024,
                    "Insufficient migration space"
                );
            }
            let mut file = NamedTempFile::new_in(&self.dir)?;
            {
                let mut writer = BufWriter::new(file.as_file_mut());
                serde_json::to_writer(&mut writer, snapshot)?;
                writer.flush()?;
            }
            file.as_file().sync_all()?;
            file.persist_noclobber(&path)?;
            File::open(&self.dir)?.sync_all()?;
        }
        self.verify_backup(&revision)?;
        Ok(Receipt {
            version: 1,
            revision,
            counts: snapshot.counts(),
        })
    }

    /// SQLite stages all rows, source links and the owner journal in one transaction.
    /// Existing standalone games are retained. A conflicting identity fails closed.
    pub fn publish(&self, snapshot: &Snapshot, receipt: &Receipt) -> Result<()> {
        ensure!(
            snapshot.revision()? == receipt.revision && receipt.version == 1,
            "Stale receipt"
        );
        self.verify_backup(&receipt.revision)?;
        ensure!(
            snapshot.counts() == receipt.counts,
            "Migration count mismatch"
        );
        snapshot.validate()?;
        let mut db = self.store(snapshot.product)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        tx.execute_batch(include_str!("journal.sql"))?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT revision FROM migration WHERE active=1 OR product='watch-history.sqlite3'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(revision) = existing {
            ensure!(revision == receipt.revision, "Another migration is active");
        } else {
            tx.execute("INSERT INTO migration(version,source,workspace,product,revision,active) VALUES(1,?1,?2,?3,?4,1)
                ON CONFLICT(source,workspace,product,revision) DO UPDATE SET active=1",
                params![snapshot.source,snapshot.workspace,snapshot.product.file(),receipt.revision])?;
            let mut insert = tx.prepare(
                "INSERT OR IGNORE INTO legacy_record(revision,kind,id,body) VALUES(?1,?2,?3,?4)",
            )?;
            for (name, rows) in &snapshot.tables {
                for row in rows {
                    insert.execute(params![
                        receipt.revision,
                        name,
                        field(row, "id")?,
                        serde_json::to_string(row)?
                    ])?;
                }
            }
            match snapshot.product {
                Product::Bbk => bbk::import(&tx, snapshot)?,
                Product::Vigil => vigil::import(&tx, snapshot)?,
            }
            // Vigil remains an archive for registered review. Only BBK transfers
            // authority to the standalone app in this protocol version.
            tx.execute(
                "UPDATE migration SET changed=0, active=?1 WHERE active=1",
                [snapshot.product == Product::Bbk],
            )?;
        }
        verify_records(&tx, snapshot, &receipt.revision)?;
        tx.commit()?;
        if snapshot.product == Product::Bbk {
            let marker = self.dir.join(".bbk-migrated");
            NamedTempFile::new_in(&self.dir)?
                .persist(marker)?
                .sync_all()?;
        }
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }

    /// True even after a torn publication that committed SQLite but missed the
    /// launcher hint. Never unfreeze legacy writers on an uncertain result.
    pub fn active(&self, product: Product) -> Result<Option<String>> {
        if !self.dir.join(product.file()).try_exists()? {
            return Ok(None);
        }
        let db = self.store(product)?;
        if !db.table_exists(None, "migration")? {
            return Ok(None);
        }
        Ok(db
            .query_row("SELECT revision FROM migration WHERE active=1", [], |row| {
                row.get(0)
            })
            .optional()?)
    }

    /// Validate the source backup and the *complete* retained inventory again
    /// under the delete transaction. Never derive deletion targets from mutable
    /// SQLite rows. A committed rollback can be retried after an interruption.
    pub fn rollback_bbk(&self, snapshot: &Snapshot) -> Result<()> {
        ensure!(snapshot.product == Product::Bbk, "Wrong product");
        snapshot.validate()?;
        let revision = snapshot.revision()?;
        self.verify_backup(&revision)?;
        ensure!(
            self.dir.join(Product::Bbk.file()).try_exists()?,
            "Missing player store"
        );
        let mut db = self.store(Product::Bbk)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        let (active, changed): (bool, bool) = tx.query_row(
            "SELECT active,changed FROM migration WHERE revision=?1 AND workspace=?2 AND source=?3
             AND product=?4 AND version=1",
            params![
                revision,
                snapshot.workspace,
                snapshot.source,
                snapshot.product.file()
            ],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        ensure!(!changed, "Reconcile newer progress before rollback");
        verify_records(&tx, snapshot, &revision)?;
        if active {
            bbk::verify_projection(&tx, snapshot)?;
            tx.execute(
                "UPDATE migration SET active=0 WHERE revision=?1",
                [&revision],
            )?;
            for row in &snapshot.tables["bbk_session"] {
                let id = field(row, "id")?;
                tx.execute("DELETE FROM frames WHERE game=?1", [id])?;
                ensure!(
                    tx.execute("DELETE FROM matches WHERE id=?1", [id])? == 1,
                    "Missing imported match"
                );
            }
            tx.execute("DELETE FROM migrated_link WHERE revision=?1", [&revision])?;
        } else {
            ensure!(
                tx.query_row("SELECT count(*) FROM migration WHERE active=1", [], |row| {
                    row.get::<_, i64>(0)
                })? == 0,
                "Another owner is active"
            );
        }
        tx.commit()?;
        Ok(())
    }

    /// The routing hint stays in place until Embedded has acknowledged rollback.
    pub fn finish_rollback(&self) -> Result<()> {
        ensure!(
            self.active(Product::Bbk)?.is_none(),
            "Player still owns this workspace"
        );
        let marker = self.dir.join(".bbk-migrated");
        if marker.try_exists()? {
            fs::remove_file(marker)?;
        }
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}

fn verify_records(tx: &Connection, snapshot: &Snapshot, revision: &str) -> Result<()> {
    let total = tx.query_row(
        "SELECT count(*) FROM legacy_record WHERE revision=?1",
        [revision],
        |row| row.get::<_, i64>(0),
    )?;
    ensure!(
        usize::try_from(total)? == snapshot.tables.values().map(Vec::len).sum::<usize>(),
        "Unexpected source inventory"
    );
    for (name, rows) in &snapshot.tables {
        let mut select = tx.prepare(
            "SELECT id,body FROM legacy_record WHERE revision=?1 AND kind=?2 ORDER BY id",
        )?;
        let mut result = select.query(params![revision, name])?;
        for row in rows {
            let saved = result.next()?.context("Missing migration row")?;
            ensure!(
                saved.get::<_, String>(0)? == field(row, "id")?
                    && saved.get::<_, String>(1)? == serde_json::to_string(row)?,
                "Migration verification failed"
            );
        }
        ensure!(result.next()?.is_none(), "Migration count mismatch");
    }
    ensure!(
        tx.query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0))? == "ok",
        "Integrity check failed"
    );
    Ok(())
}
