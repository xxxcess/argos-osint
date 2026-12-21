//! Preserve both rings including their distinct slot identities. The review
//! flag lives outside the immutable payload. Never fill gaps in related ids.
use std::collections::BTreeMap;

use anyhow::{ensure, Context, Result};
use fleetworks_contracts::watch::{Hour, Observation};
use rusqlite::{params, Connection};

use super::{field, number, Snapshot};

pub(super) fn validate(snapshot: &Snapshot) -> Result<()> {
    let tables = &snapshot.tables;
    let heads = &tables["watch_head"];
    if heads.is_empty() {
        ensure!(
            tables["watch_entry"].is_empty() && tables["watch_hour"].is_empty(),
            "Missing retention checkpoint"
        );
        return Ok(());
    }
    ensure!(
        heads.len() == 1
            && field(&heads[0], "id")? == snapshot.owner
            && number(&heads[0], "next_slot")? < 8192
            && number(&heads[0], "next_warning")? < 256,
        "Invalid checkpoint"
    );
    let mut arrivals = BTreeMap::new();
    let mut counts = [0usize; 2];
    for row in &tables["watch_entry"] {
        let mut event: Observation = serde_json::from_str(field(row, "payload")?)?;
        event.reviewed = row["reviewed"].as_bool().context("Missing review status")?;
        let warning = row["warning_ring"].as_bool().context("Missing ring")?;
        counts[usize::from(warning)] += 1;
        ensure!(
            event.id == number(row, "observation_id")?
                && event.id <= number(&heads[0], "last_id")?
                && (!warning || event.warning.is_some())
                && row["is_warning"] == event.warning.is_some(),
            "Invalid observation"
        );
        if let Some(previous) = arrivals.insert(event.id, event.clone()) {
            ensure!(previous == event, "Conflicting evidence");
        }
    }
    ensure!(
        counts[0] <= 8192 && counts[1] <= 256,
        "History exceeds retention"
    );
    for row in &tables["watch_hour"] {
        let bucket: BTreeMap<String, Hour> = serde_json::from_str(field(row, "payload")?)?;
        for (subject, hour) in bucket {
            ensure!(
                subject == hour.subject && hour.start_ms == number(row, "start_ms")?,
                "Invalid hourly history"
            );
        }
    }
    Ok(())
}

pub(super) fn import(db: &Connection, snapshot: &Snapshot) -> Result<()> {
    db.execute_batch("CREATE TABLE retained(id INTEGER PRIMARY KEY,reviewed INTEGER NOT NULL,payload TEXT NOT NULL);
        CREATE TABLE hourly(start_ms INTEGER PRIMARY KEY,payload TEXT NOT NULL); PRAGMA user_version=1;")?;
    for row in &snapshot.tables["watch_entry"] {
        let id = number(row, "observation_id")?;
        db.execute(
            "INSERT OR IGNORE INTO retained VALUES(?1,?2,?3)",
            params![
                i64::try_from(id)?,
                row["reviewed"].as_bool(),
                field(row, "payload")?
            ],
        )?;
        db.execute("INSERT OR IGNORE INTO migrated_link SELECT revision,?1,'review' FROM migration WHERE active=1",[id.to_string()])?;
    }
    for row in &snapshot.tables["watch_hour"] {
        db.execute(
            "INSERT INTO hourly VALUES(?1,?2)",
            params![
                i64::try_from(number(row, "start_ms")?)?,
                field(row, "payload")?
            ],
        )?;
    }
    Ok(())
}
