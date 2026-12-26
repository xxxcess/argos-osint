//! Data-only Studio export. The player never sends the match state or player commands.
use anyhow::{ensure, Result};
use fleetworks_launch::{data_dir, Product};
use rusqlite::{Connection, OpenFlags};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;

use crate::store::CLASSIC_HEAD;

const LIMIT: usize = 20;

pub(super) fn export(workspace: &str, offset: usize) -> Result<()> {
    let rows = summaries(&data_dir(Product::Bbk, workspace)?, offset)?;
    serde_json::to_writer(
        std::io::stdout().lock(),
        &serde_json::json!({"version":1,"matches":rows}),
    )?;
    Ok(())
}

#[derive(serde::Serialize)]
struct Summary {
    created: Option<String>,
    turn: u32,
    revision: i64,
    resumable: bool,
}

fn summaries(dir: &Path, offset: usize) -> Result<Vec<Summary>> {
    // SQLite NOFOLLOW also rejects system aliases such as /var on macOS.
    // Resolve the parent path only, keeping the save itself protected.
    let folder = dir.symlink_metadata()?;
    ensure!(folder.is_dir(), "Expected a BBK directory");
    let path = dir.canonicalize()?.join("classic.sqlite3");
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && meta.mode() & 0o077 == 0
            && meta.uid() == folder.uid(),
        "Expected a private BBK save"
    );
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_millis(300))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; BEGIN;")?;
    let schema: u32 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    ensure!(schema == 1, "Unsupported BBK save format");
    // A single head per match. SQLite formats timestamps so no arbitrary
    // player-authored text can enter the workstation from the save.
    let mut query = db.prepare(&format!(
        "SELECT strftime('%Y-%m-%d %H:%M',m.created), f.turn, m.head, m.resumable
         FROM matches m JOIN frames f ON f.game=m.id AND f.revision=m.head
         WHERE {CLASSIC_HEAD}
         ORDER BY m.rowid DESC LIMIT ?1 OFFSET ?2",
    ))?;
    let rows = query.query_map([i64::try_from(LIMIT + 1)?, i64::try_from(offset)?], |row| {
        Ok(Summary {
            created: row.get(0)?,
            turn: row.get(1)?,
            revision: row.get(2)?,
            resumable: row.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::OpenOptionsExt;

    #[test]
    fn history_reads_only_head_summaries_and_never_creates_or_writes_saves() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("classic.sqlite3");
        assert!(summaries(dir.path(), 0)?.is_empty());
        assert!(!path.exists());
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)?;
        let db = Connection::open(&path)?;
        db.execute_batch(include_str!(
            "../../../crates/fleetworks-bbk-contracts/schema.sql"
        ))?;
        let classic = serde_json::to_string(&crate::game::Setup::new(false).start(42)?.state)?;
        db.execute_batch(
            "INSERT INTO matches VALUES ('one','2026-11-01 03:20:32',2,1,0);
            INSERT INTO matches VALUES ('two','hidden text',1,0,0);
            INSERT INTO matches VALUES ('experiment','2026-11-02 03:20:32',1,0,0);",
        )?;
        db.execute(
            "INSERT INTO frames(game,revision,turn,state,hash,events) VALUES
            ('one',1,3,?1,'hash','hidden'), ('one',2,4,?1,'hash','hidden'),
            ('two',1,2,?1,'hash','hidden'),
            ('experiment',1,2,json_set(?1,'$.environment.config.mode','discovery'),'hash','hidden')",
            [&classic],
        )?;
        let before = std::fs::read(&path)?;
        let rows = summaries(dir.path(), 0)?;
        assert_eq!(rows.len(), 2);
        // macOS exposes its temporary folders through /var -> /private/var.
        let parent = dir.path().parent().unwrap();
        let alias = dir.path().join("parent-alias");
        std::os::unix::fs::symlink(parent, &alias)?;
        let through_alias = alias.join(dir.path().file_name().unwrap());
        assert_eq!(summaries(&through_alias, 0)?.len(), 2);
        assert!(rows[0].created.is_none() && !rows[0].resumable);
        assert_eq!(rows[1].created.as_deref(), Some("2026-11-01 03:20"));
        assert_eq!((rows[1].turn, rows[1].revision), (4, 2));
        assert_eq!(summaries(dir.path(), 1)?.len(), 1);
        assert_eq!(before, std::fs::read(&path)?);
        db.execute_batch("PRAGMA user_version=2;")?;
        assert!(summaries(dir.path(), 0).is_err());
        Ok(())
    }

    #[test]
    fn studio_does_not_follow_save_links() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::os::unix::fs::symlink("other", dir.path().join("classic.sqlite3"))?;
        assert!(summaries(dir.path(), 0).is_err());
        Ok(())
    }
}
