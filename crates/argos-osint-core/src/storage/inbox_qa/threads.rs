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
use super::jobs;
use super::now_ms;
use super::private_subject;
use super::private_subjects_visible_in;
use super::settings_in;
use super::visible_private_subjects_in;
use super::write;
use super::Actor;
use super::Exchange;
use super::Repository;
use super::Tx;
use super::TxError;

const MAX_TOTAL_THREADS: i64 = 512;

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

const READINESS_ANCHORS: [ReadinessCheckId; 12] = [
    ReadinessCheckId::Gateway,
    ReadinessCheckId::Datastore,
    ReadinessCheckId::Jobs,
    ReadinessCheckId::Brain,
    ReadinessCheckId::Control,
    ReadinessCheckId::Nlp,
    ReadinessCheckId::Classifier,
    ReadinessCheckId::Registration,
    ReadinessCheckId::ActorCatalog,
    ReadinessCheckId::ActorSearch,
    ReadinessCheckId::ClassifierInference,
    ReadinessCheckId::ClassifierTraining,
];

fn supported_anchor(source: &ChatSourceReference) -> bool {
    source.validate().is_ok()
        && match source.kind {
            ChatSourceKind::Job => true,
            ChatSourceKind::Readiness => READINESS_ANCHORS
                .iter()
                .any(|check| check.as_str() == source.id),
            _ => false,
        }
}

pub(super) fn validate_binding(request: &QaTurnRequest) -> Result<(), TxError> {
    match request.thread.as_ref() {
        None => Ok(()),
        Some(QaThreadScope::General)
            if request.source.is_none() || request.next_route.is_some() =>
        {
            Ok(())
        }
        Some(QaThreadScope::Source { source })
            if supported_anchor(source)
                && (request.source.as_ref() == Some(source) || request.next_route.is_some()) =>
        {
            Ok(())
        }
        _ => Err(abort("missing")),
    }
}

async fn authorize_anchor_in(tx: &Tx, actor: &Actor, scope: &QaThreadScope) -> Result<(), TxError> {
    match scope {
        QaThreadScope::General => Ok(()),
        QaThreadScope::Source { source } if supported_anchor(source) => {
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

pub(super) async fn reserve_in(
    tx: &Tx,
    owner: &str,
    generation: i64,
    scope: &QaThreadScope,
) -> Result<(RecordId, i64), TxError> {
    let id = record_id(owner, generation, scope)?;
    if let Some(row) = thread_in(tx, &id).await? {
        if row.scope()? != *scope {
            return Err(abort("invalid_store"));
        }
        return Ok((id, row.updated_at));
    }
    let mut rows = jobs::run(
        tx,
        tx.query(
            "RETURN array::len((SELECT VALUE id FROM inbox_qa_thread
                 WHERE owner=$owner AND generation=$generation LIMIT $owner_cap));
             RETURN array::len((SELECT VALUE id FROM inbox_qa_thread LIMIT $global_cap));",
        )
        .bind(("owner", owner.to_owned()))
        .bind(("generation", generation))
        .bind(("owner_cap", QA_MAX_THREADS as i64))
        .bind(("global_cap", MAX_TOTAL_THREADS)),
    )
    .await?;
    // Keep a slot for General when opening named threads before the first send.
    let owned = jobs::take::<Option<i64>>(&mut rows, 0)?.ok_or_else(|| abort("invalid_store"))?;
    let total = jobs::take::<Option<i64>>(&mut rows, 1)?.ok_or_else(|| abort("invalid_store"))?;
    let general_slot = matches!(scope, QaThreadScope::Source { .. })
        && thread_in(tx, &record_id(owner, generation, &QaThreadScope::General)?)
            .await?
            .is_none();
    if owned + general_slot as i64 >= QA_MAX_THREADS as i64 || total >= MAX_TOTAL_THREADS {
        return Err(abort("threads_full"));
    }
    let scope = serde_json::to_string(scope).map_err(|_| abort("invalid_store"))?;
    let now = now_ms();
    jobs::run(
        tx,
        tx.query(
            "CREATE $thread SET owner=$owner, generation=$generation, scope=$scope, updated_at=$at RETURN NONE;",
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
    let owner = actor.key()?;
    let scope = QaThreadScope::Source {
        source: source.clone(),
    };
    Ok(write(repo, |tx| {
        let owner = &owner;
        let scope = &scope;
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
            let (_, at) = reserve_in(&tx, owner, state.history_generation, scope).await?;
            Ok(QaThread::new(scope.clone(), title, at))
        }
    })
    .await?
    .value)
}

async fn visible_title_in(
    tx: &Tx,
    actor: &Actor,
    scope: &QaThreadScope,
) -> Result<String, TxError> {
    match scope {
        QaThreadScope::General => Ok("General".to_owned()),
        QaThreadScope::Source { source } if supported_anchor(source) => {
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
                    QaThreadScope::Source { source } if source.kind == ChatSourceKind::Job => {
                        jobs.get(&source.id).cloned()
                    }
                    QaThreadScope::Source { source } if supported_anchor(source) => {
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
                return Ok(Vec::new());
            }
            authorize_anchor_in(&tx, actor, scope).await?;
            let thread = record_id(owner, state.history_generation, scope)?;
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
    if thread_in(tx, &thread).await?.is_none() {
        return Ok(());
    }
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
             UPDATE $thread SET updated_at=math::max([updated_at,$at]) RETURN NONE;
             LET $old = (SELECT VALUE id FROM inbox_qa_thread_turn WHERE thread=$thread
                 ORDER BY completed_at DESC, id DESC LIMIT 1 START $retained);
             DELETE inbox_qa_thread_turn WHERE id IN $old RETURN NONE;",
        )
        .bind(("reply", reply))
        .bind(("thread", thread))
        .bind(("at", completed_at_ms))
        .bind(("payload", payload))
        .bind(("retained", QA_MAX_RETAINED_TURNS as i64)),
    )
    .await?;
    Ok(())
}
