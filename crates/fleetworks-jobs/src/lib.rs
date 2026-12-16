//! Disk-backed operational job state owned exclusively by the Jobs service.
//!
//! All SQLite work runs on Tokio blocking workers. A single permit bounds
//! in-flight database work per handle; transactions serialize writes across
//! independently opened handles too. Domain publication still requires a
//! domain-owned fencing/idempotency protocol; an outbox entry alone cannot
//! make a SQLite/SurrealDB write atomic.

pub mod logs;
mod operations;
pub mod queue;
mod queue_types;
mod read;
pub mod scoped_logs;
mod types;
pub mod workstation_context;

pub use types::{
    Attempt, AuthorityState, Command, Event, Job, JobCursor, JobPage, Lease, NewJob, NewTask,
    OutboxEntry, Request, Response, Task,
};

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, ensure, Context, Result};
use rusqlite::Connection;
use rusqlite::OptionalExtension;
use rusqlite::TransactionBehavior;
use tokio::sync::Semaphore;

struct Inner {
    connection: Mutex<(Connection, i64)>,
    permit: Arc<Semaphore>,
}

/// Cloneable asynchronous handle to one persisted SQLite job database.
#[derive(Clone)]
pub struct Store(Arc<Inner>);

impl Store {
    pub(crate) async fn with_connection<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Connection, i64) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let permit = self.0.permit.clone().acquire_owned().await?;
        let inner = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut connection = inner
                .connection
                .lock()
                .map_err(|_| anyhow!("Jobs database mutex poisoned"))?;
            let (db, epoch) = &mut *connection;
            operation(db, *epoch)
        })
        .await
        .context("execute Jobs database worker")?
    }

    /// Opens a local disk database, applies its schema, and verifies durability.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let connection = tokio::task::spawn_blocking(move || -> Result<(Connection, i64)> {
            ensure!(
                !path.as_os_str().is_empty() && path != Path::new(":memory:"),
                "Jobs requires a disk-backed path"
            );
            ensure!(
                rusqlite::version_number() >= 3_051_003,
                "SQLite 3.51.3 or newer is required"
            );
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent).context("create Jobs data directory")?;
            }
            let mut connection = Connection::open(&path).context("open Jobs SQLite database")?;
            connection.busy_timeout(Duration::from_secs(5))?;
            connection.pragma_update(None, "foreign_keys", true)?;
            let mode: String =
                connection.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
            ensure!(mode == "wal", "Jobs database did not enable WAL mode");
            connection.pragma_update(None, "synchronous", "FULL")?;
            #[cfg(target_os = "macos")]
            connection.execute_batch("PRAGMA fullfsync=ON; PRAGMA checkpoint_fullfsync=ON;")?;
            let transaction =
                connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let version: i64 =
                transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
            ensure!(
                version <= 4,
                "Jobs database schema {version} is newer than this executable"
            );
            if version == 0 {
                transaction.execute_batch(include_str!("schema.sql"))?;
            }
            if version < 2 {
                transaction.execute_batch(
                    "CREATE TABLE IF NOT EXISTS retired_log_jobs (job_id TEXT PRIMARY KEY) WITHOUT ROWID;",
                )?;
            }
            if version < 3 {
                migrate_to_v3(&transaction)?;
            }
            if version < 4 {
                transaction.execute_batch(
                    "ALTER TABLE authority_state ADD COLUMN writer_epoch INTEGER NOT NULL DEFAULT 1 CHECK(writer_epoch > 0);",
                )?;
                transaction.pragma_update(None, "user_version", 4)?;
            }
            let epoch = writer_epoch(&transaction)?;
            transaction.commit()?;
            Ok((connection, epoch))
        })
        .await
        .context("open Jobs database worker")??;
        Ok(Self(Arc::new(Inner {
            connection: Mutex::new(connection),
            permit: Arc::new(Semaphore::new(1)),
        })))
    }

    /// Execute with the supplied timestamp for deterministic simulations.
    /// Live callers must use [`Self::execute_live`].
    pub async fn execute(&self, request: Request) -> Result<Response> {
        let fixed_time = request.now_ms;
        self.execute_at(request, Some(fixed_time)).await
    }

    /// Sample service time after acquiring write access. Receipt retries
    /// return the original result without renewing the lease.
    pub async fn execute_live(&self, request: Request) -> Result<Response> {
        self.execute_at(request, None).await
    }

    async fn execute_at(&self, request: Request, fixed_time: Option<i64>) -> Result<Response> {
        let permit = self.0.permit.clone().acquire_owned().await?;
        let inner = self.0.clone();
        tokio::task::spawn_blocking(move || -> Result<Response> {
            let _permit = permit;
            let mut guard = inner.connection.lock().map_err(|_| anyhow!("Jobs database mutex poisoned"))?;
            let (connection, bound_epoch) = &mut *guard;
            if request.command.is_read() {
                // Pin the authority check and all rows of a dashboard read to
                // one SQLite snapshot, including after a generation rollback.
                let tx = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
                ensure!(writer_epoch(&tx)? == *bound_epoch, "stale Jobs writer epoch");
                let response = read::execute(&tx, &request.command)?;
                tx.commit()?;
                return Ok(response);
            }
            ensure!(!request.operation_key.trim().is_empty(), "mutation requires an operation key");
            ensure!(request.operation_key.len() <= 512, "operation key exceeds 512 bytes");
            let serialized = serde_json::to_string(&request.command)?;
            let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let previous: Option<(String, String)> = transaction.query_row(
                "SELECT request, response FROM receipts WHERE operation_key=?1", [&request.operation_key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?;
            if let Some((previous_request, response)) = previous {
                ensure!(previous_request == serialized, "operation key was already used for another request");
                return serde_json::from_str(&response).context("decode Jobs receipt");
            }
            // Replays above return an immutable receipt. A fresh mutation must
            // still own the epoch it opened or won, even after a rollback.
            ensure!(writer_epoch(&transaction)? == *bound_epoch, "stale Jobs writer epoch");
            let now = match fixed_time {
                Some(time) => time,
                None => crate::service_time_ms()?,
            };
            let (response, job_id) = operations::execute(&transaction, &request.command, now)?;
            transaction.execute("INSERT INTO receipts(operation_key, job_id, request, response) VALUES(?1,?2,?3,?4)",
                rusqlite::params![request.operation_key, job_id, serialized, serde_json::to_string(&response)?])?;
            let next_epoch = if matches!(response, Response::Authority(_)) {
                writer_epoch(&transaction)?
            } else {
                *bound_epoch
            };
            transaction.commit()?;
            *bound_epoch = next_epoch;
            Ok(response)
        }).await.context("execute Jobs database worker")?
    }
}

fn service_time_ms() -> Result<i64> {
    use std::time::{SystemTime, UNIX_EPOCH};
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?)
}

fn writer_epoch(connection: &Connection) -> Result<i64> {
    Ok(connection.query_row(
        "SELECT writer_epoch FROM authority_state WHERE id=1",
        [],
        |row| row.get(0),
    )?)
}

fn has_column(connection: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn migrate_to_v3(connection: &Connection) -> Result<()> {
    if !has_column(connection, "jobs", "owner")? {
        connection.execute(
            "ALTER TABLE jobs ADD COLUMN owner TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    if !has_column(connection, "jobs", "generation")? {
        connection.execute(
            "ALTER TABLE jobs ADD COLUMN generation INTEGER NOT NULL DEFAULT 1",
            [],
        )?;
    }
    if !has_column(connection, "jobs", "request_id")? {
        connection.execute("ALTER TABLE jobs ADD COLUMN request_id TEXT", [])?;
    }
    connection.execute_batch(
        "CREATE INDEX IF NOT EXISTS jobs_owner_created ON jobs(owner, created_at DESC, id);
         CREATE UNIQUE INDEX IF NOT EXISTS jobs_owner_request ON jobs(owner, request_id) WHERE request_id IS NOT NULL;
         CREATE TABLE IF NOT EXISTS authority_state (
             id INTEGER PRIMARY KEY CHECK(id = 1),
             generation INTEGER NOT NULL CHECK(generation > 0),
             writer_id TEXT NOT NULL DEFAULT '',
             submissions_enabled INTEGER NOT NULL DEFAULT 1 CHECK(submissions_enabled IN (0, 1)),
             updated_at INTEGER NOT NULL DEFAULT 0
         );
         INSERT OR IGNORE INTO authority_state(id, generation, writer_id, submissions_enabled, updated_at)
         VALUES (1, 1, '', 1, 0);",
    )?;
    Ok(())
}
