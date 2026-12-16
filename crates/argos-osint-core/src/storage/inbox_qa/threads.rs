//! Durable transcript views, separate from retained inference work and replay.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use fleetworks_contracts::chat::ChatSourceKind;
use fleetworks_contracts::chat::ChatSourceReference;
use fleetworks_contracts::chat::QaRelatedActivity;
use fleetworks_contracts::chat::QaThread;
use fleetworks_contracts::chat::QaThreadScope;
use fleetworks_contracts::chat::QaTurn;
use fleetworks_contracts::chat::QaTurnRequest;
use fleetworks_contracts::chat::QA_MAX_RETAINED_TURNS;
use fleetworks_contracts::chat::QA_MAX_THREADS;
use fleetworks_contracts::job_display_name;
use fleetworks_contracts::readiness::ReadinessCheckId;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;
use surrealdb::types::RecordId;
use surrealdb::types::SurrealValue;

use super::abort;
use super::bump_event_revision;
use super::jobs;
use super::now_ms;
use super::private_subject;
use super::private_subjects_visible_in;
use super::retire_in;
use super::settings_in;
use super::visible_private_subjects_in;
use super::write;
use super::Actor;
use super::Exchange;
use super::Repository;
use super::Tx;
use super::TxError;
use super::EXCHANGE_TTL_MS;
use super::MAX_RETAINED;

const MAX_TOTAL_THREADS: i64 = 512;
const MAX_RECENT_ERASURES: i64 = 2 * MAX_TOTAL_THREADS;

#[derive(SurrealValue)]
struct ThreadRow {
    scope: String,
    updated_at: i64,
}

impl ThreadRow {
    fn scope(&self) -> Result<QaThreadScope, TxError> {
        serde_json::from_str(&self.scope).map_err(|_| abort("invalid_store"))
    }
}

fn supported_anchor(source: &ChatSourceReference) -> bool {
    source.validate().is_ok()
        && match source.kind {
            ChatSourceKind::Job => true,
            ChatSourceKind::Readiness => ReadinessCheckId::ALL
                .iter()
                .any(|check| check.as_str() == source.id),
            ChatSourceKind::VigilObservation => QaThreadScope::Source {
                source: source.clone(),
            }
            .vigil_observation_id()
            .is_some(),
            _ => false,
        }
}

pub(super) fn validate_binding(request: &QaTurnRequest) -> Result<(), TxError> {
    match request.thread.as_ref() {
        None if !request
            .source
            .as_ref()
            .is_some_and(|source| source.kind == ChatSourceKind::VigilObservation) =>
        {
            Ok(())
        }
        Some(QaThreadScope::General) if request.source.is_none() => Ok(()),
        Some(QaThreadScope::Source { source } | QaThreadScope::SourceInstance { source, .. })
            if supported_anchor(source) && request.source.as_ref() == Some(source) =>
        {
            Ok(())
        }
        _ => Err(abort("missing")),
    }
}

async fn vigil_visible_in(tx: &Tx, actor: &Actor, id: u64) -> Result<bool, TxError> {
    let id = i64::try_from(id).map_err(|_| abort("missing"))?;
    super::super::watch::observation_in(tx, &actor.context.workstation_id, id)
        .await
        .map(|observation| observation.is_some())
}

pub(super) async fn authorize_anchor_in(
    tx: &Tx,
    actor: &Actor,
    scope: &QaThreadScope,
) -> Result<(), TxError> {
    if let Some(id) = scope.vigil_observation_id() {
        return if vigil_visible_in(tx, actor, id).await? {
            Ok(())
        } else {
            Err(abort("missing"))
        };
    }
    match scope {
        QaThreadScope::General => Ok(()),
        QaThreadScope::Source { source } | QaThreadScope::SourceInstance { source, .. }
            if supported_anchor(source) =>
        {
            if !private_subject(source)
                || private_subjects_visible_in(tx, actor, std::iter::once(source.id.as_str()))
                    .await?
            {
                Ok(())
            } else {
                Err(abort("missing"))
            }
        }
        _ => Err(abort("missing")),
    }
}

pub(super) fn record_id(
    owner: &str,
    generation: i64,
    scope: &QaThreadScope,
) -> Result<RecordId, TxError> {
    let key =
        serde_json::to_vec(&(owner, generation, scope)).map_err(|_| abort("invalid_store"))?;
    Ok(jobs::rid(
        "inbox_qa_thread",
        &format!("{:x}", Sha256::digest(key)),
    ))
}

async fn thread_in(tx: &Tx, id: &RecordId) -> Result<Option<ThreadRow>, TxError> {
    let mut rows = jobs::run(
        tx,
        tx.query("SELECT scope, updated_at FROM ONLY $thread")
            .bind(("thread", id.clone())),
    )
    .await?;
    jobs::take(&mut rows, 0)
}

fn erasure_id(thread: &RecordId) -> RecordId {
    RecordId::new("inbox_qa_thread_erasure", thread.key.clone())
}

async fn erasure_version_in(tx: &Tx, thread: &RecordId) -> Result<Option<i64>, TxError> {
    let mut rows = jobs::run(
        tx,
        tx.query("SELECT VALUE version FROM ONLY $erasure")
            .bind(("erasure", erasure_id(thread))),
    )
    .await?;
    jobs::take(&mut rows, 0)
}

/// The exact scope and deletion version observed before resolving a source turn.
pub struct AdmissionFence {
    thread: RecordId,
    erased_version: Option<i64>,
}

/// Fence the time between checking replay and resolving current or prior evidence.
pub async fn prepare_admission(
    repo: &Repository,
    actor: &Actor,
    scope: Option<&QaThreadScope>,
) -> Result<Option<AdmissionFence>, TxError> {
    let Some(scope) = scope.filter(|scope| scope.source().is_some()) else {
        return Ok(None);
    };
    let owner = actor.key()?;
    Ok(write(repo, |tx| {
        let owner = &owner;
        async move {
            actor.validate_in(&tx).await?;
            let state = settings_in(&tx).await?;
            if !state.enabled {
                return Err(abort("off"));
            }
            authorize_anchor_in(&tx, actor, scope).await?;
            let thread = record_id(owner, state.history_generation, scope)?;
            let erased_version = erasure_version_in(&tx, &thread).await?;
            if (erased_version.is_some()
                || matches!(scope, QaThreadScope::SourceInstance { .. })
                || scope.vigil_observation_id().is_some())
                && thread_in(&tx, &thread).await?.is_none()
            {
                return Err(abort("missing"));
            }
            Ok(Some(AdmissionFence {
                thread,
                erased_version,
            }))
        }
    })
    .await?
    .value)
}

pub(super) async fn verify_admission_in(
    tx: &Tx,
    owner: &str,
    generation: i64,
    scope: Option<&QaThreadScope>,
    fence: Option<&AdmissionFence>,
) -> Result<(), TxError> {
    if let Some(fence) = fence {
        let scope = scope.ok_or_else(|| abort("revision"))?;
        let thread = record_id(owner, generation, scope)?;
        if thread != fence.thread || erasure_version_in(tx, &thread).await? != fence.erased_version
        {
            return Err(abort("revision"));
        }
    }
    Ok(())
}

async fn prune_unavailable_threads_in(
    tx: &Tx,
    actor: &Actor,
    owner: &str,
    generation: i64,
) -> Result<i64, TxError> {
    #[derive(SurrealValue)]
    struct OwnedThreadRow {
        id: RecordId,
        scope: String,
    }

    let mut rows = jobs::run(
        tx,
        tx.query(
            "SELECT id, scope FROM inbox_qa_thread
             WHERE owner=$owner AND generation=$generation LIMIT $owner_cap;",
        )
        .bind(("owner", owner.to_owned()))
        .bind(("generation", generation))
        .bind(("owner_cap", QA_MAX_THREADS as i64)),
    )
    .await?;
    let rows: Vec<OwnedThreadRow> = jobs::take(&mut rows, 0)?;
    let mut job_threads = Vec::new();
    let mut stale = Vec::new();
    for row in rows {
        let scope: QaThreadScope =
            serde_json::from_str(&row.scope).map_err(|_| abort("invalid_store"))?;
        if let Some(id) = scope.vigil_observation_id() {
            if !vigil_visible_in(tx, actor, id).await? {
                stale.push(row.id);
            }
        } else if let Some(source) = scope
            .source()
            .filter(|source| source.kind == ChatSourceKind::Job)
        {
            job_threads.push((row.id, source.id.clone()));
        }
    }
    let job_ids = job_threads
        .iter()
        .map(|(_, job_id)| jobs::rid("job", job_id))
        .collect();
    let visible: BTreeSet<String> = visible_private_subjects_in(tx, actor, job_ids)
        .await?
        .into_iter()
        .map(|job| job.job_id)
        .collect();
    stale.extend(
        job_threads
            .into_iter()
            .filter(|(_, job_id)| !visible.contains(job_id))
            .map(|(thread_id, _)| thread_id),
    );
    if stale.is_empty() {
        return Ok(0);
    }
    let pruned = stale.len() as i64;
    jobs::run(
        tx,
        tx.query(
            "DELETE inbox_qa_thread_turn WHERE thread IN $stale RETURN NONE;
             DELETE inbox_qa_thread WHERE id IN $stale RETURN NONE;",
        )
        .bind(("stale", stale)),
    )
    .await?;
    Ok(pruned)
}

pub(super) async fn reserve_in(
    tx: &Tx,
    actor: &Actor,
    owner: &str,
    generation: i64,
    scope: &QaThreadScope,
) -> Result<(RecordId, i64), TxError> {
    reserve(tx, actor, owner, generation, scope, false).await
}

async fn reserve(
    tx: &Tx,
    actor: &Actor,
    owner: &str,
    generation: i64,
    scope: &QaThreadScope,
    explicit_open: bool,
) -> Result<(RecordId, i64), TxError> {
    let id = record_id(owner, generation, scope)?;
    if let Some(row) = thread_in(tx, &id).await? {
        if row.scope()? != *scope {
            return Err(abort("invalid_store"));
        }
        return Ok((id, row.updated_at));
    }
    let erased = erasure_version_in(tx, &id).await?.is_some();
    let instance = matches!(scope, QaThreadScope::SourceInstance { .. });
    let must_open = instance || scope.vigil_observation_id().is_some();
    if (!explicit_open && (must_open || erased)) || (instance && erased) {
        return Err(abort("missing"));
    }
    let mut rows = jobs::run(
        tx,
        tx.query(
            "RETURN array::len((SELECT VALUE id FROM inbox_qa_thread
                 WHERE owner=$owner AND generation=$generation LIMIT $owner_cap));
             RETURN array::len((SELECT VALUE id FROM inbox_qa_thread LIMIT $global_cap));
             SELECT VALUE (thread_floor ?? 0) FROM ONLY inbox_qa_settings:current;",
        )
        .bind(("owner", owner.to_owned()))
        .bind(("generation", generation))
        .bind(("owner_cap", QA_MAX_THREADS as i64))
        .bind(("global_cap", MAX_TOTAL_THREADS)),
    )
    .await?;
    // Keep a slot for General when opening named threads before the first send.
    let mut owned =
        jobs::take::<Option<i64>>(&mut rows, 0)?.ok_or_else(|| abort("invalid_store"))?;
    let mut total =
        jobs::take::<Option<i64>>(&mut rows, 1)?.ok_or_else(|| abort("invalid_store"))?;
    let floor = jobs::take::<Option<i64>>(&mut rows, 2)?.unwrap_or_default();
    let general_slot = scope.source().is_some()
        && thread_in(tx, &record_id(owner, generation, &QaThreadScope::General)?)
            .await?
            .is_none();
    if owned + general_slot as i64 >= QA_MAX_THREADS as i64 {
        let pruned = prune_unavailable_threads_in(tx, actor, owner, generation).await?;
        owned -= pruned;
        total -= pruned;
    }
    if owned + general_slot as i64 >= QA_MAX_THREADS as i64 || total >= MAX_TOTAL_THREADS {
        return Err(abort("threads_full"));
    }
    let scope = serde_json::to_string(scope).map_err(|_| abort("invalid_store"))?;
    // A reopened source must have a version newer than its deleted predecessor.
    let now = now_ms().max(floor.checked_add(1).ok_or_else(|| abort("invalid_store"))?);
    jobs::run(
        tx,
        tx.query(
            "CREATE $thread SET owner=$owner, generation=$generation, scope=$scope, updated_at=$at RETURN NONE;
             UPDATE inbox_qa_settings:current SET thread_floor=$at RETURN NONE;",
        )
        .bind(("thread", id.clone()))
        .bind(("owner", owner.to_owned()))
        .bind(("generation", generation))
        .bind(("scope", scope))
        .bind(("at", now)),
    )
    .await?;
    Ok((id, now))
}

/// Create or reopen an exact private job or readiness thread, even before its first turn.
pub async fn open(
    repo: &Repository,
    actor: &Actor,
    source: &ChatSourceReference,
) -> Result<QaThread, TxError> {
    open_scope(
        repo,
        actor,
        &QaThreadScope::Source {
            source: source.clone(),
        },
    )
    .await
}

/// Open a typed source instance. Its launch identity makes retries idempotent.
pub async fn open_scope(
    repo: &Repository,
    actor: &Actor,
    scope: &QaThreadScope,
) -> Result<QaThread, TxError> {
    if scope.source().is_none() || scope.validate().is_err() {
        return Err(abort("missing"));
    }
    let owner = actor.key()?;
    Ok(write(repo, |tx| {
        let owner = &owner;
        async move {
            actor.validate_in(&tx).await?;
            let state = settings_in(&tx).await?;
            if !state.enabled {
                return Err(abort("off"));
            }
            let title = visible_title_in(&tx, actor, scope).await?;
            jobs::run(
                &tx,
                tx.query("UPDATE inbox_qa_settings:current SET admission += 1 RETURN NONE;"),
            )
            .await?;
            let (_, at) = reserve(&tx, actor, owner, state.history_generation, scope, true).await?;
            Ok(QaThread::new(scope.clone(), title, at))
        }
    })
    .await?
    .value)
}

/// Permanently erase one owned source conversation at the confirmed activity timestamp.
pub async fn delete_thread(
    repo: &Repository,
    actor: &Actor,
    scope: &QaThreadScope,
    expected_updated_at: i64,
) -> Result<(), TxError> {
    if scope.source().is_none() || expected_updated_at <= 0 {
        return Err(abort("missing"));
    }
    let owner = actor.key()?;
    write(repo, |tx| {
        let owner = &owner;
        async move {
            actor.validate_in(&tx).await?;
            let state = settings_in(&tx).await?;
            if !state.enabled {
                return Err(abort("off"));
            }
            authorize_anchor_in(&tx, actor, scope).await?;
            let generation = state.history_generation;
            let thread = record_id(owner, generation, scope)?;
            let Some(row) = thread_in(&tx, &thread).await? else {
                return Ok(());
            };
            if row.scope()? != *scope {
                return Err(abort("invalid_store"));
            }
            if row.updated_at != expected_updated_at {
                return Err(abort("revision"));
            }
            let erasure = erasure_id(&thread);
            let now = now_ms();
            cleanup_erasures_in(&tx).await?;
            let mut rows = jobs::run(
                &tx,
                tx.query(
                    "SELECT VALUE true FROM inbox_qa_exchange
                       WHERE owner=$owner AND generation=$gen AND thread=$thread AND active=true LIMIT 1;
                     SELECT VALUE record::id(id) FROM inbox_qa_exchange
                       WHERE owner=$owner AND generation=$gen AND thread=$thread AND active=false LIMIT $limit;
                     RETURN array::len((SELECT VALUE id FROM inbox_qa_thread_erasure
                       WHERE id!=$erasure AND expires_at > $now LIMIT $cap));",
                )
                .bind(("thread", thread.clone()))
                .bind(("owner", owner.clone()))
                .bind(("gen", generation))
                .bind(("limit", MAX_RETAINED + 1))
                .bind(("erasure", erasure.clone()))
                .bind(("now", now))
                .bind(("cap", MAX_RECENT_ERASURES)),
            )
            .await?;
            if !jobs::take::<Vec<bool>>(&mut rows, 0)?.is_empty() {
                return Err(abort("active"));
            }
            let ids = jobs::take::<Vec<String>>(&mut rows, 1)?;
            if ids.len() > MAX_RETAINED as usize {
                return Err(abort("invalid_store"));
            }
            let erasures = jobs::take::<Option<i64>>(&mut rows, 2)?
                .ok_or_else(|| abort("invalid_store"))?;
            if erasures >= MAX_RECENT_ERASURES {
                return Err(abort("busy"));
            }
            let version = now.max(row.updated_at.checked_add(1).ok_or_else(|| abort("invalid_store"))?);
            let turns: Vec<_> = ids.iter().map(|id| jobs::rid("inbox_qa_exchange", id)).collect();
            jobs::run(
                &tx,
                tx.query(
                    "UPDATE inbox_qa_settings:current SET admission += 1,
                       thread_floor=math::max([thread_floor ?? 0,$version]) RETURN NONE;
                     UPSERT $erasure SET version=$version, expires_at=$expiry RETURN NONE;
                     DELETE inbox_qa_thread_turn WHERE thread=$thread RETURN NONE;
                     DELETE $thread RETURN NONE;
                     DELETE $latest WHERE generation=$gen AND turn IN $turns RETURN NONE;
                     UPDATE inbox_qa_exchange SET payload='', thread=NONE,
                       completed_at=math::max([completed_at,$now]) WHERE id IN $turns RETURN NONE;",
                )
                .bind(("thread", thread))
                .bind(("erasure", erasure))
                .bind(("version", version))
                .bind(("expiry", now + EXCHANGE_TTL_MS))
                .bind(("now", now))
                .bind(("latest", jobs::rid("inbox_qa_latest", owner)))
                .bind(("gen", generation))
                .bind(("turns", turns)),
            )
            .await?;
            retire_in(&tx, ids).await?;
            bump_event_revision(&tx).await?;
            Ok(())
        }
    })
    .await?;
    Ok(())
}

pub(super) async fn cleanup_erasures_in(tx: &Tx) -> Result<(), TxError> {
    jobs::run(
        tx,
        tx.query(
            "LET $expired = (SELECT VALUE id FROM inbox_qa_thread_erasure
               WHERE expires_at <= $now ORDER BY expires_at LIMIT 16);
             DELETE inbox_qa_thread_erasure WHERE id IN $expired RETURN NONE;",
        )
        .bind(("now", now_ms())),
    )
    .await?;
    Ok(())
}

pub(super) async fn cleanup_orphaned_in(tx: &Tx, history_generation: i64) -> Result<(), TxError> {
    jobs::run(
        tx,
        tx.query(
            "LET $orphaned = (SELECT VALUE id FROM inbox_qa_thread
               WHERE generation != $generation LIMIT 16);
             DELETE inbox_qa_thread_turn WHERE thread IN $orphaned RETURN NONE;
             DELETE inbox_qa_thread WHERE id IN $orphaned RETURN NONE;",
        )
        .bind(("generation", history_generation)),
    )
    .await?;
    Ok(())
}

async fn visible_title_in(
    tx: &Tx,
    actor: &Actor,
    scope: &QaThreadScope,
) -> Result<String, TxError> {
    if let Some(id) = scope.vigil_observation_id() {
        return if vigil_visible_in(tx, actor, id).await? {
            Ok(format!("Vigil observation #{id}"))
        } else {
            Err(abort("missing"))
        };
    }
    match scope {
        QaThreadScope::General => Ok("General".to_owned()),
        QaThreadScope::Source { source } | QaThreadScope::SourceInstance { source, .. }
            if supported_anchor(source) =>
        {
            if source.kind == ChatSourceKind::Readiness {
                return Ok(source.id.clone());
            }
            let row = visible_private_subjects_in(tx, actor, vec![jobs::rid("job", &source.id)])
                .await?
                .pop()
                .ok_or_else(|| abort("missing"))?;
            Ok(job_display_name(&row.operation, &row.title))
        }
        _ => Err(abort("missing")),
    }
}

/// Enumerate current visible scopes under the exact registration and access generation.
pub async fn list(repo: &Repository, actor: &Actor) -> Result<Vec<QaThread>, TxError> {
    let owner = actor.key()?;
    Ok(write(repo, |tx| {
        let owner = &owner;
        async move {
            actor.validate_in(&tx).await?;
            let state = settings_in(&tx).await?;
            if !state.enabled {
                return Ok(Vec::new());
            }
            let mut rows = jobs::run(
                &tx,
                tx.query(
                    "SELECT scope, updated_at FROM inbox_qa_thread
                     WHERE owner=$owner AND generation=$generation
                     ORDER BY updated_at DESC, id DESC LIMIT $limit;",
                )
                .bind(("owner", owner.clone()))
                .bind(("generation", state.history_generation))
                .bind(("limit", QA_MAX_THREADS as i64)),
            )
            .await?;
            let rows: Vec<ThreadRow> = jobs::take(&mut rows, 0)?;
            let scopes: Vec<_> = rows
                .iter()
                .map(ThreadRow::scope)
                .collect::<Result<_, _>>()?;
            let job_ids = scopes
                .iter()
                .filter_map(QaThreadScope::source)
                .filter(|source| source.kind == ChatSourceKind::Job)
                .map(|source| jobs::rid("job", &source.id))
                .collect();
            let jobs: BTreeMap<_, _> = visible_private_subjects_in(&tx, actor, job_ids)
                .await?
                .into_iter()
                .map(|job| (job.job_id, job_display_name(&job.operation, &job.title)))
                .collect();
            let mut threads = Vec::with_capacity(scopes.len());
            for (row, scope) in rows.into_iter().zip(scopes) {
                let title = match &scope {
                    QaThreadScope::General => Some("General".to_owned()),
                    scope if scope.vigil_observation_id().is_some() => {
                        let id = scope
                            .vigil_observation_id()
                            .expect("checked observation ID");
                        vigil_visible_in(&tx, actor, id)
                            .await?
                            .then(|| format!("Vigil observation #{id}"))
                    }
                    QaThreadScope::Source { source }
                    | QaThreadScope::SourceInstance { source, .. }
                        if source.kind == ChatSourceKind::Job =>
                    {
                        jobs.get(&source.id).cloned()
                    }
                    QaThreadScope::Source { source }
                    | QaThreadScope::SourceInstance { source, .. }
                        if supported_anchor(source) =>
                    {
                        Some(source.id.clone())
                    }
                    _ => None,
                };
                if let Some(title) = title {
                    threads.push(QaThread::new(scope, title, row.updated_at));
                }
            }
            Ok(threads)
        }
    })
    .await?
    .value)
}

/// A finalized public view and the private subject needed to authorize its display.
#[derive(Deserialize, Serialize)]
#[non_exhaustive]
pub struct ArchivedTurn {
    pub turn: QaTurn,
    pub subject: Option<ChatSourceReference>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    thinking_sources: Vec<ChatSourceReference>,
}

impl ArchivedTurn {
    fn private_ids(&self) -> impl Iterator<Item = &str> {
        let related = match &self.turn.related_activity {
            Some(QaRelatedActivity::Found { target, .. }) => Some(target),
            _ => None,
        };
        self.subject
            .iter()
            .chain(self.turn.findings.iter().map(|finding| &finding.source))
            .chain(&self.thinking_sources)
            .chain(related)
            .filter(|source| private_subject(source))
            .map(|source| source.id.as_str())
    }
}

/// Read only archival terminal transcript views. These never seed model memory.
/// A successful source read also confirms that its thread is available now.
pub async fn history(
    repo: &Repository,
    actor: &Actor,
    scope: &QaThreadScope,
) -> Result<Vec<ArchivedTurn>, TxError> {
    let owner = actor.key()?;
    Ok(write(repo, |tx| {
        let owner = &owner;
        async move {
            actor.validate_in(&tx).await?;
            let state = settings_in(&tx).await?;
            if !state.enabled {
                return if scope.source().is_some() {
                    Err(abort("off"))
                } else {
                    Ok(Vec::new())
                };
            }
            authorize_anchor_in(&tx, actor, scope).await?;
            let thread = record_id(owner, state.history_generation, scope)?;
            if scope.source().is_some() && thread_in(&tx, &thread).await?.is_none() {
                return Err(abort("missing"));
            }
            let mut rows = jobs::run(
                &tx,
                tx.query(
                    "SELECT VALUE payload FROM inbox_qa_thread_turn WHERE thread=$thread
                     ORDER BY completed_at DESC, id DESC LIMIT $limit;",
                )
                .bind(("thread", thread))
                .bind(("limit", QA_MAX_RETAINED_TURNS as i64)),
            )
            .await?;
            let rows: Vec<String> = jobs::take(&mut rows, 0)?;
            let turns: Vec<ArchivedTurn> = rows
                .iter()
                .map(|payload| serde_json::from_str(payload).map_err(|_| abort("invalid_store")))
                .collect::<Result<_, _>>()?;
            let ids: BTreeSet<_> = turns.iter().flat_map(ArchivedTurn::private_ids).collect();
            let visible: BTreeSet<_> = visible_private_subjects_in(
                &tx,
                actor,
                ids.into_iter().map(|id| jobs::rid("job", id)).collect(),
            )
            .await?
            .into_iter()
            .map(|job| job.job_id)
            .collect();
            Ok(turns
                .into_iter()
                .filter(|archived| {
                    archived.turn.state.is_terminal()
                        && archived.turn.thread.as_ref() == Some(scope)
                        && archived.private_ids().all(|id| visible.contains(id))
                })
                .map(|mut archived| {
                    archived
                        .turn
                        .thinking_sources
                        .clone_from(&archived.thinking_sources);
                    archived
                })
                .collect())
        }
    })
    .await?
    .value)
}

pub(super) async fn archive_in(
    tx: &Tx,
    owner: &str,
    generation: i64,
    exchange: &Exchange,
    completed_at_ms: i64,
) -> Result<(), TxError> {
    let turn = &exchange.turn;
    let Some(scope) = turn.thread.as_ref() else {
        return Ok(());
    };
    let thread = record_id(owner, generation, scope)?;
    let Some(row) = thread_in(tx, &thread).await? else {
        return Ok(());
    };
    let thread_at = completed_at_ms.max(
        row.updated_at
            .checked_add(1)
            .ok_or_else(|| abort("invalid_store"))?,
    );
    let mut archived = ArchivedTurn {
        turn: turn.clone(),
        subject: exchange.subject().cloned(),
        thinking_sources: exchange.thinking_sources.clone(),
    };
    archived.turn.provisional_reply = None;
    archived.turn.next_routes = None;
    let payload = serde_json::to_string(&archived).map_err(|_| abort("invalid_store"))?;
    let reply = jobs::rid(
        "inbox_qa_thread_turn",
        &format!("{}:{}", turn.turn_id, exchange.accepted_at_ms),
    );
    jobs::run(
        tx,
        tx.query(
            "UPSERT $reply SET thread=$thread, completed_at=$at, payload=$payload RETURN NONE;
             UPDATE $thread SET updated_at=$thread_at RETURN NONE;
             UPDATE inbox_qa_settings:current SET thread_floor=math::max([thread_floor ?? 0,$thread_at]) RETURN NONE;
             LET $old = (SELECT VALUE id FROM inbox_qa_thread_turn WHERE thread=$thread
                 ORDER BY completed_at DESC, id DESC LIMIT 1 START $retained);
             DELETE inbox_qa_thread_turn WHERE id IN $old RETURN NONE;",
        )
        .bind(("reply", reply))
        .bind(("thread", thread))
        .bind(("at", completed_at_ms))
        .bind(("thread_at", thread_at))
        .bind(("payload", payload))
        .bind(("retained", QA_MAX_RETAINED_TURNS as i64)),
    )
    .await?;
    Ok(())
}

#[cfg(all(test, feature = "embedded"))]
mod tests {
    use fleetworks_contracts::connect::RegistrationEnsureRequest;

    use crate::storage::bootstrap::ensure_network_identity;
    use crate::storage::connect_registry;
    use crate::storage::connect_registry::RegistryAuthority;
    use crate::storage::inbox_qa::set;
    use crate::storage::inbox_qa::setting;
    use crate::storage::open::Target;

    use super::history;
    use super::open_scope;
    use super::Actor;
    use super::ChatSourceKind;
    use super::ChatSourceReference;
    use super::QaThreadScope;
    use super::ReadinessCheckId;
    use super::Repository;
    use super::TxError;

    #[tokio::test]
    async fn source_history_requires_current_enablement_and_thread() {
        let directory = tempfile::tempdir().unwrap();
        let repo = Repository::connect(
            &Target::Embedded {
                path: directory.path().join("db"),
            },
            "fixture",
            "inbox_qa_disabled_history",
        )
        .await
        .unwrap();
        ensure_network_identity(repo.db()).await.unwrap();
        connect_registry::initialize_control(repo.db())
            .await
            .unwrap();
        let authority =
            RegistryAuthority::new("fixture-scope", "fixture-native", "fixture-access").unwrap();
        let receipt = connect_registry::ensure(
            &repo,
            &authority,
            &RegistrationEnsureRequest::new(
                "history-registration".to_owned(),
                None,
                "history-installation".to_owned(),
            ),
        )
        .await
        .unwrap()
        .receipt;
        let context = connect_registry::registration_context(
            &repo,
            &authority,
            &receipt.registration_id,
            receipt.revision,
        )
        .await
        .unwrap();
        let actor = Actor::new(
            "fixture-scope".to_owned(),
            "fixture-native".to_owned(),
            "fixture-access".to_owned(),
            context,
        );
        let scope = QaThreadScope::Source {
            source: ChatSourceReference::new(
                ChatSourceKind::Readiness,
                ReadinessCheckId::Gateway.as_str().to_owned(),
            )
            .unwrap(),
        };

        let initial = setting(&repo).await.unwrap();
        let enabled = set(&repo, &actor, initial.revision, true).await.unwrap();
        open_scope(&repo, &actor, &scope).await.unwrap();
        assert!(history(&repo, &actor, &scope).await.unwrap().is_empty());

        let disabled = set(&repo, &actor, enabled.revision, false).await.unwrap();
        assert!(matches!(
            history(&repo, &actor, &scope).await,
            Err(TxError::Abort(reason)) if reason == "inbox_qa:off"
        ));
        assert!(history(&repo, &actor, &QaThreadScope::General)
            .await
            .unwrap()
            .is_empty());

        set(&repo, &actor, disabled.revision, true).await.unwrap();
        assert!(matches!(
            history(&repo, &actor, &scope).await,
            Err(TxError::Abort(reason)) if reason == "inbox_qa:missing"
        ));
        open_scope(&repo, &actor, &scope).await.unwrap();
        assert!(history(&repo, &actor, &scope).await.unwrap().is_empty());
    }
}
