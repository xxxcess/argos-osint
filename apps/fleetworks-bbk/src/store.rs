//! One private SQLite database per workspace. Only committed frames reach the view.
use std::path::Path;

use anyhow::{ensure, Context, Result};
use fleetworks_bbk_contracts::telemetry::Decision;
use fleetworks_bbk_contracts::{
    AutopilotAvailability, EventRecord, Ruleset, SessionStatus, SessionView,
};
use fleetworks_bbk_engine::perspective::{self, SessionMeta};
use fleetworks_bbk_engine::GameState;
use rusqlite::{params, Connection, TransactionBehavior};

use crate::game::{self, Frame, Input, Setup};

pub struct Store(Connection);

#[derive(Clone)]
pub struct Summary {
    pub id: String,
    pub created: String,
    pub head: u64,
    pub resumable: bool,
    pub perspectives: u8,
}

pub const PAGE: usize = 8;

// V1–V3 saves have no environment. Filter the head before paginating.
pub(super) const CLASSIC_HEAD: &str = "CASE WHEN json_valid(f.state)
    THEN COALESCE(json_extract(f.state, '$.environment.config.mode'), 'classic') = 'classic'
    ELSE 0 END";

pub struct Position {
    pub summary: Summary,
    pub neural_units: Vec<String>,
    pub frame: Frame,
    pub turns: Vec<(u32, u64)>,
    pub previous: Option<u64>,
    pub next: Option<u64>,
}

impl Position {
    pub fn project(
        &self,
        observer: Option<&str>,
    ) -> Result<(SessionView, Vec<EventRecord>, Option<String>)> {
        let game = &self.frame.state;
        let meta = SessionMeta {
            session: self.summary.id.clone(),
            name: "BBK".into(),
            created_at: self.summary.created.clone(),
        };
        let availability = AutopilotAvailability::ready();
        if let Some(id) = observer {
            let unit = game
                .unit(id)
                .context("Observer unavailable in this snapshot")?;
            ensure!(
                self.summary.perspectives & (1 << unit.team.index()) != 0,
                "Perspective not available"
            );
            let view = perspective::project_for_unit(game, id, &meta, availability)
                .context("Observation gap")?;
            let events = perspective::project_events(game, Some(id), &self.frame.events);
            let receipt = if self.frame.actor.as_deref() == Some(id) {
                self.frame.receipt.as_ref().map(|receipt| {
                    let action = self
                        .frame
                        .command
                        .as_ref()
                        .map(|c| c.canonical())
                        .unwrap_or_default();
                    let receipt = match receipt.split_once(" · ") {
                        Some((source, detail))
                            if source == "Local planner"
                                || source.starts_with("Local planner v") =>
                        {
                            let reason = match detail.rsplit_once(" · score ") {
                                Some((reason, score)) if score.parse::<i64>().is_ok() => reason,
                                _ => detail,
                            };
                            format!("Local planner · {reason}")
                        }
                        _ => receipt.clone(),
                    };
                    format!("{action} · {receipt}")
                })
            } else {
                None
            };
            Ok((view, events, receipt))
        } else {
            let public = perspective::project_public(game, game.active_team, &meta, availability);
            Ok((
                public,
                perspective::project_public_events(&self.frame.events),
                None,
            ))
        }
    }
}

fn revision_value(value: i64, index: usize) -> rusqlite::Result<u64> {
    u64::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(index, value))
}

fn summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<Summary> {
    Ok(Summary {
        id: row.get(0)?,
        created: row.get(1)?,
        head: revision_value(row.get(2)?, 2)?,
        resumable: row.get(3)?,
        perspectives: row.get(4)?,
    })
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if path != Path::new(":memory:") {
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
            if !path.try_exists()? {
                std::fs::File::options()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(path)?;
            }
            let meta = path.symlink_metadata()?;
            ensure!(
                meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o077 == 0,
                "Save must be a private file with no links"
            );
        }
        let mut conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL; PRAGMA trusted_schema = OFF;",
        )?;
        let check: String = conn.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
        ensure!(
            check == "ok",
            "Damaged database. Keep the original for recovery."
        );
        let version: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        ensure!(version <= 1, "This save requires a newer BBK version");
        if version == 0 {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(include_str!(
                "../../../crates/fleetworks-bbk-contracts/schema.sql"
            ))?;
            tx.commit()?;
        }
        // Existing saves have no neural assignments and keep their original controllers.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS neural_units (
            game TEXT NOT NULL REFERENCES matches(id) ON DELETE CASCADE,
            unit TEXT NOT NULL, PRIMARY KEY(game, unit))",
        )?;
        Ok(Self(conn))
    }

    pub fn history(&self, offset: usize, resume_only: bool) -> Result<Vec<Summary>> {
        let mut query = self.0.prepare(&format!(
            "SELECT m.id, m.created, m.head, m.resumable, m.perspectives
             FROM matches m JOIN frames f ON f.game=m.id AND f.revision=m.head
             WHERE (NOT ?1 OR m.resumable = 1) AND {CLASSIC_HEAD}
             ORDER BY m.created DESC, m.rowid DESC LIMIT ?2 OFFSET ?3",
        ))?;
        let page = query
            .query_map(
                params![
                    resume_only,
                    i64::try_from(PAGE + 1)?,
                    i64::try_from(offset)?
                ],
                summary,
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(page)
    }

    pub fn load(&self, id: &str, revision: Option<u64>) -> Result<Position> {
        let summary = self
            .0
            .query_row(
                &format!(
                    "SELECT m.id, m.created, m.head, m.resumable, m.perspectives
                     FROM matches m JOIN frames f ON f.game=m.id AND f.revision=m.head
                     WHERE m.id=?1 AND {CLASSIC_HEAD}",
                ),
                [id],
                summary,
            )
            .context("Match not found in this workspace")?;
        let revision = revision.unwrap_or(summary.head);
        ensure!(revision <= summary.head, "Uncommitted snapshot");
        let frame = read(&self.0, id, revision)?;
        let mut turns = self.0.prepare(
            "SELECT turn, revision FROM frames WHERE game=?1 AND closed IS NOT NULL
            AND revision <= ?2 ORDER BY turn DESC LIMIT 8",
        )?;
        let turns = turns
            .query_map(params![id, i64::try_from(revision)?], |row| {
                Ok((row.get(0)?, revision_value(row.get(1)?, 1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let (previous, next) = self.0.query_row(
            "SELECT (SELECT max(revision) FROM frames WHERE game=?1 AND revision < ?2),
                    (SELECT min(revision) FROM frames WHERE game=?1 AND revision > ?2)",
            params![id, i64::try_from(revision)?],
            |row| {
                Ok((
                    row.get::<_, Option<i64>>(0)?
                        .map(|v| revision_value(v, 0))
                        .transpose()?,
                    row.get::<_, Option<i64>>(1)?
                        .map(|v| revision_value(v, 1))
                        .transpose()?,
                ))
            },
        )?;
        let neural_units = self
            .0
            .prepare("SELECT unit FROM neural_units WHERE game=?1")?
            .query_map([id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Position {
            neural_units,
            previous,
            next,
            summary,
            frame,
            turns,
        })
    }

    pub fn start(&mut self, setup: &Setup) -> Result<String> {
        let (id, seed): (String, i64) =
            self.0
                .query_row("SELECT lower(hex(randomblob(16))), random()", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?;
        let frame = setup.start(seed as u64)?;
        let units = setup
            .neural_slots
            .iter()
            .filter(|&&(team, slot)| setup.pilot(team, slot) == game::Pilot::Neural)
            .map(|&(team, slot)| frame.state.order[team][slot].as_str());
        self.insert_with_pilots(&id, &frame, units)?;
        Ok(id)
    }

    pub(crate) fn insert(&mut self, id: &str, frame: &Frame) -> Result<()> {
        self.insert_with_pilots(id, frame, std::iter::empty())
    }

    fn insert_with_pilots<'a>(
        &mut self,
        id: &str,
        frame: &Frame,
        units: impl Iterator<Item = &'a str>,
    ) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO matches(id, head, resumable, perspectives) VALUES (?1, ?2, 1, 3)",
            params![id, i64::try_from(frame.state.revision)?],
        )?;
        for unit in units {
            tx.execute(
                "INSERT INTO neural_units(game, unit) VALUES (?1, ?2)",
                params![id, unit],
            )?;
        }
        write(&tx, id, frame)?;
        tx.commit()?;
        Ok(())
    }

    pub fn submit(&mut self, id: &str, expected: u64, input: Input) -> Result<()> {
        self.submit_recorded(id, expected, input).map(|_| ())
    }

    /// Return an optional planner comparison only after a successful commit.
    pub fn submit_recorded(
        &mut self,
        id: &str,
        expected: u64,
        input: Input,
    ) -> Result<Option<Decision>> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = tx.query_row(
            "SELECT id, created, head, resumable, perspectives FROM matches WHERE id=?1",
            [id],
            summary,
        )?;
        ensure!(
            current.resumable && current.perspectives == 3,
            "This match is read-only"
        );
        ensure!(
            current.head == expected,
            "Stale move. Resume the latest saved position."
        );
        let before = read(&tx, id, expected)?;
        let neural = if let (Input::Plan, Some(unit)) = (&input, before.state.active()) {
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM neural_units WHERE game=?1 AND unit=?2)",
                params![id, unit.id],
                |row| row.get::<_, bool>(0),
            )?
        } else {
            false
        };
        let (next, decision) = game::scored_transition(&before.state, expected, input, neural)?;
        write(&tx, id, &next)?;
        let changed = tx.execute(
            "UPDATE matches SET head=?1, resumable=?2 WHERE id=?3 AND head=?4",
            params![
                i64::try_from(next.state.revision)?,
                next.state.status != SessionStatus::Finished,
                id,
                i64::try_from(expected)?
            ],
        )?;
        ensure!(changed == 1, "Position changed while saving");
        tx.commit()?;
        Ok(decision)
    }
}

fn write(conn: &Connection, id: &str, frame: &Frame) -> Result<()> {
    conn.execute("INSERT INTO frames(game, revision, turn, state, hash, events, actor, command, receipt, closed)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![id, i64::try_from(frame.state.revision)?, frame.closed.as_ref().unwrap_or(&frame.state).turn,
            serde_json::to_string(&frame.state)?, frame.state.canonical_hash(),
            serde_json::to_string(&frame.events)?, frame.actor,
            frame.command.as_ref().map(serde_json::to_string).transpose()?, frame.receipt,
            frame.closed.as_ref().map(serde_json::to_string).transpose()?])?;
    Ok(())
}

fn read(conn: &Connection, id: &str, revision: u64) -> Result<Frame> {
    let mut query = conn.prepare("SELECT state, hash, events, actor, command, receipt, closed FROM frames WHERE game=?1 AND revision=?2")?;
    let mut rows = query.query(params![id, i64::try_from(revision)?])?;
    let row = rows
        .next()?
        .context("Recording gap. This snapshot is unavailable.")?;
    let state: GameState = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
    let hash: String = row.get(1)?;
    ensure!(
        state.revision == revision && state.canonical_hash() == hash,
        "Snapshot damaged. Original retained for recovery."
    );
    ensure!(
        Ruleset::for_version(state.ruleset).is_some(),
        "Unknown recorded rules"
    );
    ensure!(state.is_classic(), "This match is unavailable in Classic");
    Ok(Frame {
        state,
        events: serde_json::from_str(row.get_ref(2)?.as_str()?)?,
        actor: row.get(3)?,
        command: row
            .get::<_, Option<String>>(4)?
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?,
        receipt: row.get(5)?,
        closed: row
            .get::<_, Option<String>>(6)?
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?,
    })
}

#[cfg(test)]
mod tests;
