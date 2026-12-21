//! The already-open Embedded owner exports one consistent registered workspace.
//! No consumer connects to its database. The per-owner write revision prevents
//! staging over concurrent changes, including late decision receipts.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use anyhow::{ensure, Context, Result};
use fleetworks_contracts::context::RegisteredContext;
use fleetworks_contracts::watch::Observation;
use fleetworks_migration::{Lease, Product, Snapshot};
use serde_json::Value;
use sha2::{Digest, Sha256};
use surrealdb::types::SurrealValue;

use super::connect_registry::{self, RegistryAuthority};
use super::jobs;
use super::repo::Repository;
use super::tx::{run_tx, RetryPolicy, Tx, TxError};

async fn confirm(
    tx: &Tx,
    authority: &RegistryAuthority,
    context: &RegisteredContext,
) -> Result<(), TxError> {
    let current = connect_registry::validate_registration_in(
        tx,
        authority,
        &context.registration_id,
        context.registration_revision,
    )
    .await?;
    if !context.same_request_context(&current) || context.workstation_id != current.workstation_id {
        return Err(TxError::Abort("Registration changed".into()));
    }
    super::configuration_reset::check_user_epoch_in(
        tx,
        authority.scope_id(),
        authority.access_epoch(),
        None,
    )
    .await?;
    super::native_pairing::check_installation_in(
        tx,
        authority.scope_id(),
        authority.credential_id(),
        authority.access_epoch(),
        None,
    )
    .await
}

#[derive(Default, SurrealValue)]
struct Guard {
    rev: i64,
    frozen: Option<String>,
}

async fn guard(tx: &Tx, owner: &str) -> Result<Guard, TxError> {
    let mut result = jobs::run(
        tx,
        tx.query("SELECT rev, frozen FROM ONLY $row")
            .bind(("row", jobs::rid("bbk_owner", owner))),
    )
    .await?;
    Ok(jobs::take::<Option<Guard>>(&mut result, 0)?.unwrap_or_default())
}

fn scope(context: &RegisteredContext, product: Product) -> Snapshot {
    let mut hash = Sha256::new();
    hash.update(context.deployment_id.as_bytes());
    hash.update([0]);
    hash.update(context.workstation_id.as_bytes());
    Snapshot {
        source: context.deployment_id.clone(),
        workspace: format!("{:x}", hash.finalize()),
        owner: context.workstation_id.clone(),
        product,
        tables: BTreeMap::new(),
    }
}

async fn export(tx: &Tx, snapshot: &mut Snapshot) -> Result<(), TxError> {
    // Table and projection names come only from the closed product inventory.
    for &table in snapshot.product.tables() {
        let filter = match table {
            "bbk_session" | "watch_hour" | "watch_entry" => "owner=$owner",
            "watch_head" => "id=type::record('watch_head',$owner)",
            _ => "session IN (SELECT VALUE record::id(id) FROM bbk_session WHERE owner=$owner)",
        };
        let edges = if table == "bbk_relation" {
            ", record::id(in) AS in, record::id(out) AS out"
        } else {
            ""
        };
        let mut result = jobs::run(
            tx,
            tx.query(format!(
                "SELECT *, record::id(id) AS id{edges} FROM {table} WHERE {filter}"
            ))
            .bind(("owner", snapshot.owner.clone())),
        )
        .await?;
        let mut rows: Vec<Value> = result.take(0)?;
        rows.sort_unstable_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        snapshot.tables.insert(table.into(), rows);
    }
    Ok(())
}

/// Export only while the caller holds the collector stopped and current
/// registered activity access. Job references require separate authorization.
pub async fn vigil_history(
    repo: &Repository,
    authority: &RegistryAuthority,
    context: &RegisteredContext,
    permitted_jobs: &BTreeSet<String>,
) -> Result<Snapshot> {
    let mut snapshot = run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        confirm(&tx, authority, context).await?;
        let mut snapshot = scope(context, Product::Vigil);
        export(&tx, &mut snapshot).await?;
        Ok(snapshot)
    })
    .await?
    .value;
    for row in snapshot
        .tables
        .get_mut("watch_entry")
        .context("Missing history")?
    {
        let mut event: Observation =
            serde_json::from_str(row["payload"].as_str().context("Invalid entry")?)?;
        if event
            .job_id
            .as_ref()
            .is_some_and(|job| !permitted_jobs.contains(job))
        {
            event.job_id = None;
            row["payload"] = Value::String(serde_json::to_string(&event)?);
        }
    }
    snapshot.validate()?;
    Ok(snapshot)
}

async fn freeze(
    repo: &Repository,
    authority: &RegistryAuthority,
    context: &RegisteredContext,
    expected: i64,
    frozen: Option<&str>,
) -> Result<(), TxError> {
    run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        confirm(&tx, authority, context).await?;
        let owner = context.workstation_id.as_str();
        if guard(&tx, owner).await?.rev != expected {
            return Err(TxError::Abort("Stale BBK inventory".into()));
        }
        jobs::run(
            &tx,
            tx.query("UPSERT $row SET rev=(rev ?? 0)+1, frozen=$frozen RETURN NONE")
                .bind(("row", jobs::rid("bbk_owner", owner)))
                .bind(("frozen", frozen.map(str::to_owned))),
        )
        .await?;
        Ok(())
    })
    .await?;
    Ok(())
}

/// Caller must verify the native registration, activity and maintenance grants.
/// Only counts leave Embedded. Recovery repeats the same command after a crash.
pub async fn migrate_bbk(
    repo: &Repository,
    authority: &RegistryAuthority,
    context: &RegisteredContext,
    rollback: bool,
) -> Result<usize> {
    let directory = dirs::data_local_dir()
        .context("Missing storage")?
        .join("Fleetworks/bbk")
        .join(scope(context, Product::Bbk).workspace);
    transfer(repo, authority, context, rollback, directory).await
}

async fn transfer(
    repo: &Repository,
    authority: &RegistryAuthority,
    context: &RegisteredContext,
    rollback: bool,
    directory: PathBuf,
) -> Result<usize> {
    let owner = context.workstation_id.as_str();
    let (current, snapshot) = run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        confirm(&tx, authority, context).await?;
        let current = guard(&tx, owner).await?;
        let mut snapshot = scope(context, Product::Bbk);
        export(&tx, &mut snapshot).await?;
        Ok((current, snapshot))
    })
    .await?
    .value;
    let count = snapshot.tables["bbk_session"].len();
    let (lease, snapshot, active, revision) = tokio::task::spawn_blocking(move || {
        snapshot.validate()?;
        let lease = Lease::acquire(&directory)?;
        let active = lease.active(Product::Bbk)?;
        let revision = snapshot.revision()?;
        if let Some(existing) = &active {
            ensure!(existing == &revision, "Target belongs to another transfer");
        }
        anyhow::Ok((lease, snapshot, active, revision))
    })
    .await??;

    // A plain digest means publication completed. Only an explicitly pending
    // transfer may retry the first import with no target journal.
    let pending = format!("pending:{revision}");
    if let Some(value) = &current.frozen {
        ensure!(
            value == &revision || value == &pending,
            "Source changed since handoff"
        );
    }
    if rollback {
        // A crash between restoring Embedded writes and deleting the routing
        // hint needs only the last step. Never touch the player's rows again.
        if current.frozen.is_none() {
            ensure!(active.is_none(), "Another owner is active");
            tokio::task::spawn_blocking(move || lease.finish_rollback()).await??;
            return Ok(count);
        }
        // Recheck permission and generation while holding the product lease.
        freeze(
            repo,
            authority,
            context,
            current.rev,
            current.frozen.as_deref(),
        )
        .await?;
        let lease = tokio::task::spawn_blocking(move || {
            lease.rollback_bbk(&snapshot)?;
            anyhow::Ok(lease)
        })
        .await??;
        freeze(repo, authority, context, current.rev + 1, None).await?;
        tokio::task::spawn_blocking(move || lease.finish_rollback()).await??;
        return Ok(count);
    }

    let complete = current.frozen.as_ref() == Some(&revision);
    ensure!(
        !complete || active.is_some(),
        "Missing committed player store"
    );
    let (lease, snapshot, receipt) = tokio::task::spawn_blocking(move || {
        let receipt = lease.backup(&snapshot)?;
        anyhow::Ok((lease, snapshot, receipt))
    })
    .await??;
    freeze(
        repo,
        authority,
        context,
        current.rev,
        Some(if complete { &revision } else { &pending }),
    )
    .await?;
    let (result, active, _lease) = tokio::task::spawn_blocking(move || {
        let result = lease.publish(&snapshot, &receipt);
        let active = lease.active(Product::Bbk);
        (result, active, lease)
    })
    .await?;
    if result.is_err() && !complete && active?.is_none() {
        freeze(repo, authority, context, current.rev + 1, None).await?;
    }
    result?;
    if !complete {
        freeze(repo, authority, context, current.rev + 1, Some(&revision)).await?;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bbk::perspective::SessionMeta;
    use crate::bbk::GameState;
    use crate::storage::{bbk, open};
    use fleetworks_contracts::bbk::{RosterEntry, Ruleset, UnitKind};
    use fleetworks_contracts::connect::RegistrationEnsureRequest;

    #[tokio::test]
    async fn cutover_fences_only_the_selected_owner_and_rollback_restores_writes() -> Result<()> {
        let root = tempfile::tempdir()?;
        let repo = Repository::connect(
            &open::Target::Embedded {
                path: root.path().join("db"),
            },
            "argos",
            "bbk_transfer",
        )
        .await?;
        let dir = root.path().join("bbk");
        crate::storage::bootstrap::ensure_network_identity(repo.db()).await?;
        connect_registry::initialize_control(repo.db()).await?;
        let authority =
            RegistryAuthority::new("fixture-scope", "fixture-native", "fixture-access")?;
        let registration = connect_registry::ensure(
            &repo,
            &authority,
            &RegistrationEnsureRequest::new(
                "migration-fixture".to_owned(),
                None,
                "migration-fixture-installation".to_owned(),
            ),
        )
        .await?
        .receipt;
        let context = connect_registry::registration_context(
            &repo,
            &authority,
            &registration.registration_id,
            registration.revision,
        )
        .await?;
        let owner = context.workstation_id.as_str();
        let mut wrong = context.clone();
        wrong.workstation_id = "another".into();
        assert!(transfer(&repo, &authority, &wrong, false, dir.clone())
            .await
            .is_err());
        let (state, events) = GameState::new(
            Ruleset::current(),
            &[RosterEntry::new(UnitKind::Knight, false)],
            &[RosterEntry::new(UnitKind::Bomber, true)],
            3,
        );
        let meta = |session: &str| SessionMeta {
            session: session.into(),
            name: "test".into(),
            created_at: "2026-12-20".into(),
        };
        bbk::create(&repo, owner, &meta("S1"), &state, &events).await?;
        assert!(transfer(&repo, &authority, &context, false, dir.clone())
            .await
            .is_err());
        let (paused, events) = state.pause().unwrap();
        bbk::commit_control(&repo, owner, "S1", state.revision, &paused, &events).await?;
        bbk::create(&repo, "another", &meta("S2"), &state, &[]).await?;
        assert_eq!(
            transfer(&repo, &authority, &context, false, dir.clone()).await?,
            1
        );
        assert_eq!(
            transfer(&repo, &authority, &context, false, dir.clone()).await?,
            1
        );
        assert!(bbk::create(&repo, owner, &meta("S3"), &state, &[])
            .await
            .is_err());
        bbk::create(&repo, "another", &meta("S4"), &state, &[]).await?;
        assert_eq!(transfer(&repo, &authority, &context, true, dir).await?, 1);
        assert_eq!(bbk::load(&repo, owner, "S1").await?.unwrap().state, paused);
        bbk::create(&repo, owner, &meta("S3"), &state, &[]).await?;
        Ok(())
    }
}
