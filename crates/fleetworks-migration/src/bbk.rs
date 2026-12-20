use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use fleetworks_bbk_engine::GameState;
use fleetworks_contracts::bbk::{EventRecord, Ruleset, SessionStatus};
use rusqlite::{params, Connection};
use serde_json::Value;

use super::{field, number, Snapshot};

fn state(row: &Value) -> Result<GameState> {
    let state: GameState = serde_json::from_str(field(row, "state_json")?)?;
    ensure!(
        number(row, "revision")? == state.revision
            && number(row, "ruleset")? == u64::from(state.ruleset)
            && number(row, "engine")? == u64::from(state.engine)
            && number(row, "state_schema")? == u64::from(state.schema)
            && Ruleset::for_version(state.ruleset).is_some(),
        "Unsupported save"
    );
    Ok(state)
}

pub(super) fn validate(snapshot: &Snapshot) -> Result<()> {
    let mut sessions = BTreeMap::new();
    for row in &snapshot.tables["bbk_session"] {
        let head = state(row)?;
        ensure!(
            head.status != SessionStatus::Active || !head.is_classic(),
            "Pause active matches before switching"
        );
        field(row, "created_at")?;
        sessions.insert(field(row, "id")?, head.revision);
    }
    let mut entities = BTreeSet::new();
    for row in &snapshot.tables["bbk_entity"] {
        entities.insert((field(row, "session")?, field(row, "id")?));
    }
    for (table, rows) in &snapshot.tables {
        if table == "bbk_session" {
            continue;
        }
        for row in rows {
            let session = field(row, "session")?;
            let head = *sessions.get(session).context("Unknown game")?;
            match table.as_str() {
                "bbk_turn" => {
                    let game = state(row)?;
                    ensure!(
                        game.revision <= head && game.canonical_hash() == field(row, "state_hash")?,
                        "Replay hash mismatch"
                    );
                }
                "bbk_action" => ensure!(
                    number(row, "revision_before")? < number(row, "revision_after")?
                        && number(row, "revision_after")? <= head,
                    "Invalid action"
                ),
                "bbk_event" => {
                    let event: EventRecord = serde_json::from_str(field(row, "payload")?)?;
                    ensure!(
                        event.seq == number(row, "seq")?
                            && event.revision == number(row, "revision")?
                            && event.revision <= head
                            && u64::from(event.turn) == number(row, "turn")?,
                        "Invalid event"
                    );
                }
                "bbk_relation" => ensure!(
                    number(row, "source_revision")? <= head
                        && entities.contains(&(session, field(row, "in")?))
                        && entities.contains(&(session, field(row, "out")?)),
                    "Missing graph endpoint"
                ),
                "bbk_decision" => ensure!(
                    number(row, "revision")? <= head
                        && serde_json::from_str::<Value>(field(row, "record_json")?)?.is_object(),
                    "Invalid receipt"
                ),
                _ => {}
            }
        }
    }
    Ok(())
}

pub(super) fn import(db: &Connection, snapshot: &Snapshot) -> Result<()> {
    db.execute_batch(include_str!("../../fleetworks-bbk-contracts/schema.sql"))?;
    for table in ["matches", "frames"] {
        for operation in ["INSERT", "UPDATE", "DELETE"] {
            db.execute_batch(&format!("CREATE TRIGGER IF NOT EXISTS migration_{table}_{operation}
                AFTER {operation} ON {table} BEGIN UPDATE migration SET changed=1 WHERE active=1; END;"))?;
        }
    }
    let mut turns = BTreeMap::<&str, BTreeMap<u64, &Value>>::new();
    for row in &snapshot.tables["bbk_turn"] {
        let old = turns
            .entry(field(row, "session")?)
            .or_default()
            .insert(number(row, "revision")?, row);
        ensure!(old.is_none(), "Duplicate recorded revision");
    }
    let mut events = BTreeMap::<&str, BTreeMap<u64, EventRecord>>::new();
    for row in &snapshot.tables["bbk_event"] {
        let event: EventRecord = serde_json::from_str(field(row, "payload")?)?;
        let old = events
            .entry(field(row, "session")?)
            .or_default()
            .insert(event.seq, event);
        ensure!(old.is_none(), "Duplicate event");
    }
    for row in &snapshot.tables["bbk_session"] {
        let id = field(row, "id")?;
        let head = state(row)?;
        // Registered owner could already request either player. Public replay
        // remains projected at read time. Legacy simulations stay read-only.
        db.execute(
            "INSERT INTO matches(id,created,head,resumable,perspectives) VALUES(?1,?2,?3,?4,3)",
            params![
                id,
                field(row, "created_at")?,
                i64::try_from(head.revision)?,
                head.is_classic() && head.status != SessionStatus::Finished
            ],
        )?;
        db.execute(
            "INSERT INTO migrated_link SELECT revision,?1,'review' FROM migration WHERE active=1",
            [id],
        )?;
        let records = turns.remove(id).unwrap_or_default();
        let mut history = events
            .remove(id)
            .unwrap_or_default()
            .into_values()
            .peekable();
        let mut revisions = records.keys().copied().collect::<BTreeSet<_>>();
        revisions.insert(head.revision);
        for revision in revisions {
            let closed = records.get(&revision).copied();
            let saved = if revision == head.revision {
                row
            } else {
                closed.context("Missing snapshot")?
            };
            let frame = state(saved)?;
            let mut frame_events = Vec::new();
            while history.peek().is_some_and(|e| e.revision <= revision) {
                frame_events.push(history.next().context("Event gap")?);
            }
            db.execute(
                "INSERT INTO frames(game,revision,turn,state,hash,events,actor,receipt,closed)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    id,
                    i64::try_from(revision)?,
                    i64::try_from(
                        closed.map_or(Ok(u64::from(frame.turn)), |r| number(r, "turn"))?
                    )?,
                    field(saved, "state_json")?,
                    frame.canonical_hash(),
                    serde_json::to_string(&frame_events)?,
                    closed.and_then(|r| r["unit"].as_str()),
                    closed.and_then(|r| r["source"].as_str()),
                    closed.map(|r| field(r, "state_json")).transpose()?
                ],
            )?;
        }
    }
    verify_projection(db, snapshot)
}

/// Re-read the actual player projection, independently of the retained source
/// rows. A missing snapshot, altered grant or newer head blocks deletion.
pub(super) fn verify_projection(db: &Connection, snapshot: &Snapshot) -> Result<()> {
    let mut turns = BTreeMap::<&str, BTreeMap<u64, &Value>>::new();
    for row in &snapshot.tables["bbk_turn"] {
        turns
            .entry(field(row, "session")?)
            .or_default()
            .insert(number(row, "revision")?, row);
    }
    let mut frame_rows = db
        .prepare("SELECT revision,state,hash,closed FROM frames WHERE game=?1 ORDER BY revision")?;
    for session in &snapshot.tables["bbk_session"] {
        let id = field(session, "id")?;
        let head = state(session)?;
        let (current, created, resumable, views): (i64, String, bool, i64) = db.query_row(
            "SELECT head,created,resumable,perspectives FROM matches WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        ensure!(
            u64::try_from(current)? == head.revision
                && created == field(session, "created_at")?
                && resumable == (head.is_classic() && head.status != SessionStatus::Finished)
                && views == 3,
            "Match progress or permissions changed"
        );
        let mut recorded = turns.remove(id).unwrap_or_default();
        let mut frames = frame_rows.query([id])?;
        let mut found_head = false;
        while let Some(row) = frames.next()? {
            let revision = u64::try_from(row.get::<_, i64>(0)?)?;
            let closed = recorded.remove(&revision);
            let source = if revision == head.revision {
                found_head = true;
                session
            } else {
                closed.context("Unrecognized player revision")?
            };
            ensure!(
                row.get::<_, String>(1)? == field(source, "state_json")?
                    && row.get::<_, String>(2)? == state(source)?.canonical_hash()
                    && row.get::<_, Option<String>>(3)?.as_deref()
                        == closed.map(|r| field(r, "state_json")).transpose()?,
                "Changed player snapshot"
            );
        }
        ensure!(
            found_head && recorded.is_empty(),
            "Incomplete player history"
        );
    }
    Ok(())
}
