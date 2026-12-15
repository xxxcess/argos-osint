use anyhow::{bail, Result};
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use rusqlite::Row;
use serde::de::DeserializeOwned;

use crate::{
    Attempt, AuthorityState, Command, Event, Job, JobCursor, JobPage, OutboxEntry, Response, Task,
};

const JOB_COLUMNS: &str = "id,parent_id,operation,metadata,state,cancel_requested,created_at,updated_at,finished_at,progress_done,progress_total,error,owner,generation,request_id";
const TASK_COLUMNS: &str = "id,job_id,operation,pool,input,output,state,priority,next_eligible_at,created_at,updated_at,owner,epoch,lease_until,attempts_used,attempt_cap,error";
const TASK_COLUMNS_ALIASED: &str = "t.id,t.job_id,t.operation,t.pool,t.input,t.output,t.state,t.priority,t.next_eligible_at,t.created_at,t.updated_at,t.owner,t.epoch,t.lease_until,t.attempts_used,t.attempt_cap,t.error";

fn json<T: DeserializeOwned>(row: &Row<'_>, column: usize) -> rusqlite::Result<T> {
    let value: String = row.get(column)?;
    serde_json::from_str(&value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn job(row: &Row<'_>) -> rusqlite::Result<Job> {
    Ok(Job {
        id: row.get(0)?,
        parent_id: row.get(1)?,
        operation: row.get(2)?,
        metadata: json(row, 3)?,
        state: row.get(4)?,
        cancel_requested: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
        finished_at: row.get(8)?,
        progress_done: row.get(9)?,
        progress_total: row.get(10)?,
        error: row.get(11)?,
        owner: row.get(12)?,
        generation: row.get(13)?,
        request_id: row.get(14)?,
    })
}

fn task(row: &Row<'_>) -> rusqlite::Result<Task> {
    let output: Option<String> = row.get(5)?;
    let output = output
        .map(|value| {
            serde_json::from_str(&value).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    5,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })
        })
        .transpose()?;
    Ok(Task {
        id: row.get(0)?,
        job_id: row.get(1)?,
        operation: row.get(2)?,
        pool: row.get(3)?,
        input: json(row, 4)?,
        output,
        state: row.get(6)?,
        priority: row.get(7)?,
        next_eligible_at: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
        owner: row.get(11)?,
        epoch: row.get(12)?,
        lease_until: row.get(13)?,
        attempts_used: row.get(14)?,
        attempt_cap: row.get(15)?,
        error: row.get(16)?,
    })
}

pub(crate) fn get_job(connection: &Connection, id: &str) -> Result<Option<Job>> {
    Ok(connection
        .query_row(
            &format!("SELECT {JOB_COLUMNS} FROM jobs WHERE id=?1"),
            [id],
            job,
        )
        .optional()?)
}

pub(crate) fn get_job_for_owner(
    connection: &Connection,
    owner: &str,
    id: &str,
) -> Result<Option<Job>> {
    Ok(connection
        .query_row(
            &format!("SELECT {JOB_COLUMNS} FROM jobs WHERE id=?1 AND owner=?2"),
            rusqlite::params![id, owner],
            job,
        )
        .optional()?)
}

pub(crate) fn get_job_by_request(
    connection: &Connection,
    owner: &str,
    request_id: &str,
) -> Result<Option<Job>> {
    Ok(connection
        .query_row(
            &format!("SELECT {JOB_COLUMNS} FROM jobs WHERE owner=?1 AND request_id=?2"),
            rusqlite::params![owner, request_id],
            job,
        )
        .optional()?)
}

pub(crate) fn get_authority(connection: &Connection) -> Result<AuthorityState> {
    Ok(connection.query_row(
        "SELECT generation, writer_id, submissions_enabled, updated_at FROM authority_state WHERE id=1",
        [],
        |row| {
            Ok(AuthorityState {
                generation: row.get(0)?,
                writer_id: row.get(1)?,
                submissions_enabled: row.get::<_, i64>(2)? != 0,
                updated_at: row.get(3)?,
            })
        },
    )?)
}

pub(crate) fn get_task(connection: &Connection, id: &str) -> Result<Option<Task>> {
    Ok(connection
        .query_row(
            &format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id=?1"),
            [id],
            task,
        )
        .optional()?)
}

pub(crate) fn execute(connection: &Connection, command: &Command) -> Result<Response> {
    let response = match command {
        Command::Get { job_id } => Response::Job(get_job(connection, job_id)?),
        Command::List { state, limit } => {
            let mut statement = connection.prepare(&format!("SELECT {JOB_COLUMNS} FROM jobs WHERE (?1 IS NULL OR state=?1) ORDER BY created_at DESC,id LIMIT ?2"))?;
            let rows = statement
                .query_map(rusqlite::params![state, (*limit).min(1000) as i64], job)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Response::Jobs(rows)
        }
        Command::Tasks { job_id } => {
            let mut statement = connection.prepare(&format!(
                "SELECT {TASK_COLUMNS} FROM tasks WHERE job_id=?1 ORDER BY created_at,id"
            ))?;
            let rows = statement
                .query_map([job_id], task)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Response::Tasks(rows)
        }
        Command::Attempts { job_id } => {
            let mut statement = connection.prepare("SELECT a.task_id,a.epoch,a.owner,a.state,a.started_at,a.finished_at,a.error FROM attempts a JOIN tasks t ON t.id=a.task_id WHERE t.job_id=?1 ORDER BY a.started_at,a.task_id,a.epoch")?;
            let rows = statement
                .query_map([job_id], |row| {
                    Ok(Attempt {
                        task_id: row.get(0)?,
                        epoch: row.get(1)?,
                        owner: row.get(2)?,
                        state: row.get(3)?,
                        started_at: row.get(4)?,
                        finished_at: row.get(5)?,
                        error: row.get(6)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Response::Attempts(rows)
        }
        Command::Events {
            job_id,
            after,
            limit,
        } => {
            let mut statement = connection.prepare("SELECT seq,job_id,task_id,kind,body,created_at FROM events WHERE (?1 IS NULL OR job_id=?1) AND seq>?2 ORDER BY seq LIMIT ?3")?;
            let rows = statement
                .query_map(
                    rusqlite::params![job_id, after, (*limit).min(1000) as i64],
                    |row| {
                        Ok(Event {
                            seq: row.get(0)?,
                            job_id: row.get(1)?,
                            task_id: row.get(2)?,
                            kind: row.get(3)?,
                            body: json(row, 4)?,
                            created_at: row.get(5)?,
                        })
                    },
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Response::Events(rows)
        }
        Command::Outbox { kind, limit } => {
            let mut statement = connection.prepare("SELECT seq,job_id,task_id,kind,body,created_at FROM outbox WHERE acknowledged_at IS NULL AND (?1 IS NULL OR kind=?1) ORDER BY seq LIMIT ?2")?;
            let rows = statement
                .query_map(rusqlite::params![kind, (*limit).min(1000) as i64], |row| {
                    Ok(OutboxEntry {
                        seq: row.get(0)?,
                        job_id: row.get(1)?,
                        task_id: row.get(2)?,
                        kind: row.get(3)?,
                        body: json(row, 4)?,
                        created_at: row.get(5)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Response::Outbox(rows)
        }
        Command::GetForOwner { owner, job_id } => {
            Response::Job(get_job_for_owner(connection, owner, job_id)?)
        }
        Command::GetByRequest { owner, request_id } => {
            Response::Job(get_job_by_request(connection, owner, request_id)?)
        }
        Command::ListPage {
            owner,
            state,
            cursor,
            limit,
        } => {
            if *limit == 0 {
                return Ok(Response::JobPage(JobPage {
                    jobs: Vec::new(),
                    next_cursor: None,
                }));
            }
            let page_size = (*limit).min(1000);
            let fetch_limit = (page_size + 1) as i64;
            let cursor_created_at = cursor.as_ref().map(|value| value.created_at);
            let cursor_id = cursor.as_ref().map(|value| value.id.as_str());
            let mut statement = connection.prepare(&format!(
                "SELECT {JOB_COLUMNS} FROM jobs
                 WHERE (?1 IS NULL OR owner=?1)
                   AND (?2 IS NULL OR state=?2)
                   AND (?3 IS NULL OR created_at<?3 OR (created_at=?3 AND id>?4))
                 ORDER BY created_at DESC, id ASC
                 LIMIT ?5"
            ))?;
            let mut rows = statement
                .query_map(
                    rusqlite::params![owner, state, cursor_created_at, cursor_id, fetch_limit],
                    job,
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let next_cursor = if rows.len() > page_size {
                rows.truncate(page_size);
                rows.last().map(|last| JobCursor {
                    created_at: last.created_at,
                    id: last.id.clone(),
                })
            } else {
                None
            };
            Response::JobPage(JobPage {
                jobs: rows,
                next_cursor,
            })
        }
        Command::TasksForOwner { owner, job_id } => {
            let mut statement = connection.prepare(&format!(
                "SELECT {TASK_COLUMNS_ALIASED} FROM tasks t
                 JOIN jobs j ON j.id=t.job_id
                 WHERE j.owner=?1 AND t.job_id=?2
                 ORDER BY t.created_at, t.id"
            ))?;
            let rows = statement
                .query_map(rusqlite::params![owner, job_id], task)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Response::Tasks(rows)
        }
        Command::AttemptsForOwner { owner, job_id } => {
            let mut statement = connection.prepare(
                "SELECT a.task_id,a.epoch,a.owner,a.state,a.started_at,a.finished_at,a.error
                 FROM attempts a
                 JOIN tasks t ON t.id=a.task_id
                 JOIN jobs j ON j.id=t.job_id
                 WHERE j.owner=?1 AND t.job_id=?2
                 ORDER BY a.started_at,a.task_id,a.epoch",
            )?;
            let rows = statement
                .query_map(rusqlite::params![owner, job_id], |row| {
                    Ok(Attempt {
                        task_id: row.get(0)?,
                        epoch: row.get(1)?,
                        owner: row.get(2)?,
                        state: row.get(3)?,
                        started_at: row.get(4)?,
                        finished_at: row.get(5)?,
                        error: row.get(6)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Response::Attempts(rows)
        }
        Command::EventsForOwner {
            owner,
            job_id,
            after,
            limit,
        } => {
            let mut statement = connection.prepare(
                "SELECT e.seq,e.job_id,e.task_id,e.kind,e.body,e.created_at
                 FROM events e
                 JOIN jobs j ON j.id=e.job_id
                 WHERE j.owner=?1 AND (?2 IS NULL OR e.job_id=?2) AND e.seq>?3
                 ORDER BY e.seq
                 LIMIT ?4",
            )?;
            let rows = statement
                .query_map(
                    rusqlite::params![owner, job_id, after, (*limit).min(1000) as i64],
                    |row| {
                        Ok(Event {
                            seq: row.get(0)?,
                            job_id: row.get(1)?,
                            task_id: row.get(2)?,
                            kind: row.get(3)?,
                            body: json(row, 4)?,
                            created_at: row.get(5)?,
                        })
                    },
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Response::Events(rows)
        }
        Command::OutboxForOwner { owner, kind, limit } => {
            let mut statement = connection.prepare(
                "SELECT o.seq,o.job_id,o.task_id,o.kind,o.body,o.created_at
                 FROM outbox o
                 JOIN jobs j ON j.id=o.job_id
                 WHERE o.acknowledged_at IS NULL AND j.owner=?1 AND (?2 IS NULL OR o.kind=?2)
                 ORDER BY o.seq
                 LIMIT ?3",
            )?;
            let rows = statement
                .query_map(
                    rusqlite::params![owner, kind, (*limit).min(1000) as i64],
                    |row| {
                        Ok(OutboxEntry {
                            seq: row.get(0)?,
                            job_id: row.get(1)?,
                            task_id: row.get(2)?,
                            kind: row.get(3)?,
                            body: json(row, 4)?,
                            created_at: row.get(5)?,
                        })
                    },
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Response::Outbox(rows)
        }
        Command::Authority => Response::Authority(get_authority(connection)?),
        _ => bail!("not a Jobs read operation"),
    };
    Ok(response)
}
