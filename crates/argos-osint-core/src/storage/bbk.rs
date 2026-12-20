//! BBK session persistence on the shared repository.
//!
//! Every accepted atomic action commits its action row, events, closed-turn
//! snapshot (with entities and relations) and the new live head in one
//! transaction, guarded by the expected revision. A failed commit leaves the
//! last committed head authoritative. Sessions belong to one registered
//! workstation; every read and write checks that owner. BBK tables sit outside
//! the OSINT memory graph and its retention policies.

use fleetworks_contracts::bbk::AutopilotDecision;
use fleetworks_contracts::bbk::Controller;
use fleetworks_contracts::bbk::DecisionSource;
use fleetworks_contracts::bbk::EventRecord;
use fleetworks_contracts::bbk::Outcome;
use fleetworks_contracts::bbk::Ruleset;
use fleetworks_contracts::bbk::SessionStatus;
use fleetworks_contracts::bbk::SessionSummary;
use fleetworks_contracts::bbk::SessionsPage;
use fleetworks_contracts::bbk::AUTOPILOT_RECORD_VERSION;
use fleetworks_contracts::bbk::LEGACY_AUTOPILOT_RECORD_VERSION;
use surrealdb::types::SurrealValue;

use super::jobs;
use super::repo::Repository;
use super::tx::run_tx;
use super::tx::RetryPolicy;
use super::tx::TxError;
use crate::bbk::graph;
use crate::bbk::perspective::SessionMeta;
use crate::bbk::rules::ClosedTurn;
use crate::bbk::rules::GameState;

pub const SCHEMA: &str = include_str!("schema/bbk.surql");

/// Abort code for a commit whose expected revision no longer matches.
pub const STALE: &str = "bbk:stale";
/// Abort code for a session that does not exist for this owner.
pub const MISSING: &str = "bbk:missing";

fn abort(code: &'static str) -> TxError {
    TxError::Abort(code.to_owned())
}

fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn status_text(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Active => "active",
        SessionStatus::Paused => "paused",
        SessionStatus::Finished => "finished",
    }
}

fn status_from(text: &str) -> SessionStatus {
    match text {
        "paused" => SessionStatus::Paused,
        "finished" => SessionStatus::Finished,
        _ => SessionStatus::Active,
    }
}

fn controller_text(controller: Controller) -> &'static str {
    match controller {
        Controller::Manual => "manual",
        Controller::Autopilot => "autopilot",
    }
}

/// Stored form of a decision source.
#[must_use]
pub fn source_text(source: DecisionSource) -> &'static str {
    match source {
        DecisionSource::Manual => "manual",
        DecisionSource::Autopilot => "autopilot",
        DecisionSource::Fallback => "fallback",
        DecisionSource::Engine => "engine",
    }
}

fn source_from(text: &str) -> DecisionSource {
    match text {
        "autopilot" => DecisionSource::Autopilot,
        "fallback" => DecisionSource::Fallback,
        "engine" => DecisionSource::Engine,
        _ => DecisionSource::Manual,
    }
}

fn controller_from(text: &str) -> Controller {
    if text == "autopilot" {
        Controller::Autopilot
    } else {
        Controller::Manual
    }
}

fn state_json(state: &GameState) -> Result<String, TxError> {
    serde_json::to_string(state).map_err(|_| abort("bbk:encode"))
}

fn parse_state(text: &str) -> Result<GameState, TxError> {
    serde_json::from_str(text).map_err(|_| abort("bbk:decode"))
}

fn decision_id(session: &str, revision: u64) -> surrealdb::types::RecordId {
    jobs::rid("bbk_decision", &format!("{session}/{revision:012}"))
}

/// A loaded session: metadata and the private live head.
#[derive(Clone, Debug)]
pub struct SessionRecord {
    pub meta: SessionMeta,
    pub state: GameState,
}

#[derive(SurrealValue)]
struct SessionRow {
    owner: String,
    name: String,
    created_at: String,
    state_json: String,
}

#[derive(SurrealValue)]
struct SummaryRow {
    session: String,
    name: String,
    created_at: String,
    sort_key: String,
    status: String,
    turns: i64,
    outcome: Option<String>,
    autopilot_units: i64,
}

#[derive(SurrealValue)]
struct TurnRow {
    turn: i64,
    unit: String,
    controller: String,
    source: String,
    state_json: String,
}

#[derive(SurrealValue)]
struct EventRow {
    payload: String,
    seq: i64,
}

#[derive(SurrealValue)]
struct DecisionRow {
    turn: i64,
    version: i64,
    record_json: String,
    revision: i64,
}

impl DecisionRow {
    fn decode(&self) -> Option<AutopilotDecision> {
        if self.version != i64::from(AUTOPILOT_RECORD_VERSION)
            && self.version != i64::from(LEGACY_AUTOPILOT_RECORD_VERSION)
        {
            return None;
        }
        serde_json::from_str::<AutopilotDecision>(&self.record_json)
            .ok()
            .filter(|record| i64::from(record.v) == self.version)
    }
}

#[derive(SurrealValue)]
struct BatchActionRow {
    revision_before: i64,
    source: String,
}

#[derive(SurrealValue)]
struct HeadRow {
    owner: String,
    revision: i64,
}

#[derive(SurrealValue)]
struct ResumeRow {
    session: String,
    sort_key: String,
    state_json: String,
}

async fn head(
    tx: &super::tx::Tx,
    row: surrealdb::types::RecordId,
) -> Result<Option<(String, i64)>, TxError> {
    let mut current = jobs::run(
        tx,
        tx.query("SELECT owner, revision FROM ONLY $row")
            .bind(("row", row)),
    )
    .await?;
    let current: Option<HeadRow> = jobs::take(&mut current, 0)?;
    Ok(current.map(|row| (row.owner, row.revision)))
}

/// One stored turn snapshot with its events.
#[derive(Clone, Debug)]
pub struct StoredTurn {
    pub turn: u32,
    pub unit: String,
    pub controller: Controller,
    pub source: DecisionSource,
    pub state: GameState,
    pub events: Vec<EventRecord>,
    /// Auto pilot selections recorded in this turn, oldest first (unprojected).
    pub decisions: Vec<AutopilotDecision>,
}

/// Everything one accepted action commits.
pub struct Commit<'a> {
    pub session: &'a str,
    pub request_id: &'a str,
    pub batch: &'a str,
    pub unit: &'a str,
    pub command: &'a str,
    pub source: DecisionSource,
    pub before_revision: u64,
    pub state: &'a GameState,
    pub events: &'a [EventRecord],
    pub closed: Option<&'a ClosedTurn>,
}

/// Append statements writing events `events` for `session` into `sql`, binding into `query`.
fn event_statements(sql: &mut String, prefix: &str, count: usize) {
    for i in 0..count {
        sql.push_str(&format!(
            "CREATE ${prefix}r{i} SET session=$sid, seq=${prefix}s{i}, turn=${prefix}t{i}, \
             revision=${prefix}v{i}, payload=${prefix}p{i} RETURN NONE;"
        ));
    }
}

fn bind_events<'q>(
    mut query: surrealdb::method::Query<'q, surrealdb::engine::any::Any>,
    session: &str,
    prefix: &str,
    events: &[EventRecord],
) -> Result<surrealdb::method::Query<'q, surrealdb::engine::any::Any>, TxError> {
    for (i, event) in events.iter().enumerate() {
        let payload = serde_json::to_string(event).map_err(|_| abort("bbk:encode"))?;
        query = query
            .bind((
                format!("{prefix}r{i}"),
                jobs::rid("bbk_event", &format!("{session}/{:012}", event.seq)),
            ))
            .bind((format!("{prefix}s{i}"), to_i64(event.seq)))
            .bind((format!("{prefix}t{i}"), i64::from(event.turn)))
            .bind((format!("{prefix}v{i}"), to_i64(event.revision)))
            .bind((format!("{prefix}p{i}"), payload));
    }
    Ok(query)
}

fn visibility_text(visibility: graph::Visibility) -> String {
    match visibility {
        graph::Visibility::Public => "public".to_owned(),
        graph::Visibility::Team(team) => format!("team:{}", team.label()),
    }
}

/// Write the turn snapshot, its entities and relations.
async fn write_turn(
    tx: &super::tx::Tx,
    session: &str,
    closed: &ClosedTurn,
    source: DecisionSource,
) -> Result<(), TxError> {
    let snapshot = &closed.snapshot;
    let rules = Ruleset::for_version(snapshot.ruleset).unwrap_or(Ruleset::current());
    let controller = snapshot
        .unit(&closed.unit)
        .map_or(Controller::Manual, |unit| unit.controller);
    jobs::run(
        tx,
        tx.query(
            "CREATE $row SET session=$sid, turn=$turn, unit=$unit, controller=$controller, \
             source=$source, revision=$revision, previous_turn=$previous, last_event=$last, \
             ruleset=$ruleset, engine=$engine, state_schema=$schema, state_hash=$hash, \
             state_json=$state RETURN NONE",
        )
        .bind((
            "row",
            jobs::rid("bbk_turn", &format!("{session}/{:08}", closed.turn)),
        ))
        .bind(("sid", session.to_owned()))
        .bind(("turn", i64::from(closed.turn)))
        .bind(("unit", closed.unit.clone()))
        .bind(("controller", controller_text(controller)))
        .bind(("source", source_text(source)))
        .bind(("revision", to_i64(snapshot.revision)))
        .bind(("previous", closed.turn.checked_sub(1).map(i64::from)))
        .bind(("last", to_i64(snapshot.event_seq)))
        .bind(("ruleset", i64::from(snapshot.ruleset)))
        .bind(("engine", i64::from(snapshot.engine)))
        .bind(("schema", i64::from(snapshot.schema)))
        .bind(("hash", snapshot.canonical_hash()))
        .bind(("state", state_json(snapshot)?)),
    )
    .await?;
    // The recorded state remains private. Canonical unit locations and threats cannot
    // be indexed as public graph relations for a unit-observed match.
    if snapshot.has_unit_observations() {
        return Ok(());
    }
    let entities = graph::entities(snapshot);
    let relations = graph::relations(snapshot, rules);
    let mut sql = String::new();
    for i in 0..entities.len() {
        sql.push_str(&format!(
            "UPSERT $en{i} SET session=$sid, entity=$ei{i}, kind=$ek{i}, visibility=$ev{i} RETURN NONE;"
        ));
    }
    for i in 0..relations.len() {
        sql.push_str(&format!(
            "UPSERT $cf{i} SET session=$sid, entity=$cfi{i}, kind=$cfk{i}, visibility=visibility ?? 'public' RETURN NONE;\
             UPSERT $ct{i} SET session=$sid, entity=$cti{i}, kind=$ctk{i}, visibility=visibility ?? 'public' RETURN NONE;\
             RELATE $cf{i}->$rr{i}->$ct{i} SET session=$sid, kind=$rk{i}, turn=$turn, \
             source_revision=$revision, visibility=$rv{i}, version=$version, payload=$rp{i} RETURN NONE;"
        ));
    }
    if sql.is_empty() {
        return Ok(());
    }
    let entity_id = |id: &str| jobs::rid("bbk_entity", &format!("{session}/{id}"));
    let entity_kind = |id: &str| -> String {
        if id.starts_with("cell:") {
            "cell".to_owned()
        } else if id.contains("/ghost") {
            "ghost".to_owned()
        } else if id.ends_with("/field") {
            "field".to_owned()
        } else if id.starts_with("BM") {
            "bomb".to_owned()
        } else {
            "unit".to_owned()
        }
    };
    let mut query = tx
        .query(sql)
        .bind(("sid", session.to_owned()))
        .bind(("turn", i64::from(closed.turn)))
        .bind(("revision", to_i64(snapshot.revision)))
        .bind(("version", i64::from(graph::RELATION_VERSION)));
    for (i, entity) in entities.iter().enumerate() {
        query = query
            .bind((format!("en{i}"), entity_id(&entity.id)))
            .bind((format!("ei{i}"), entity.id.clone()))
            .bind((format!("ek{i}"), entity.kind.to_owned()))
            .bind((format!("ev{i}"), visibility_text(entity.visibility)));
    }
    for (i, relation) in relations.iter().enumerate() {
        let payload = serde_json::to_string(&relation.props).map_err(|_| abort("bbk:encode"))?;
        query = query
            .bind((format!("cf{i}"), entity_id(&relation.from)))
            .bind((format!("cfi{i}"), relation.from.clone()))
            .bind((format!("cfk{i}"), entity_kind(&relation.from)))
            .bind((format!("ct{i}"), entity_id(&relation.to)))
            .bind((format!("cti{i}"), relation.to.clone()))
            .bind((format!("ctk{i}"), entity_kind(&relation.to)))
            .bind((
                format!("rr{i}"),
                jobs::rid(
                    "bbk_relation",
                    &format!("{session}/{:08}/{i:04}", closed.turn),
                ),
            ))
            .bind((format!("rk{i}"), relation.kind.to_owned()))
            .bind((format!("rv{i}"), visibility_text(relation.visibility)))
            .bind((format!("rp{i}"), payload));
    }
    jobs::run(tx, query).await?;
    Ok(())
}

fn outcome_text(outcome: Option<Outcome>) -> Result<Option<String>, TxError> {
    outcome
        .map(|outcome| serde_json::to_string(&outcome).map_err(|_| abort("bbk:encode")))
        .transpose()
}

/// Serialize handoff and mutation even on snapshot-isolated backends.
async fn writer(tx: &super::tx::Tx, owner: &str) -> Result<(), TxError> {
    let mut result = jobs::run(
        tx,
        tx.query(
            "UPSERT $row SET rev=(rev ?? 0)+1 RETURN NONE; SELECT VALUE (frozen ?? '') FROM ONLY $row",
        )
        .bind(("row", jobs::rid("bbk_owner", owner))),
    )
    .await?;
    if jobs::take::<Option<String>>(&mut result, 1)?.as_deref() != Some("") {
        return Err(abort("bbk:migrated"));
    }
    Ok(())
}

/// Create a session with its turn-0 snapshot and creation events.
///
/// The session ID is derived from the owner and request ID by the caller, so a retried
/// create finds the existing session instead of starting a second game.
pub async fn create(
    repo: &Repository,
    owner: &str,
    meta: &SessionMeta,
    state: &GameState,
    events: &[EventRecord],
) -> Result<(), TxError> {
    let autopilot_units = state
        .units
        .iter()
        .filter(|unit| unit.controller == Controller::Autopilot)
        .count();
    let initial = ClosedTurn {
        turn: 0,
        unit: String::new(),
        snapshot: state.clone(),
    };
    let created_ms = chrono::Utc::now().timestamp_millis();
    run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let initial = initial.clone();
        async move {
            writer(&tx,owner).await?;
            let mut existing = jobs::run(
                &tx,
                tx.query("SELECT VALUE owner FROM ONLY $row")
                    .bind(("row", jobs::rid("bbk_session", &meta.session))),
            )
            .await?;
            if jobs::take::<Option<String>>(&mut existing, 0)?.is_some() {
                return Ok(());
            }
            let mut sql = String::from(
                "CREATE $row SET owner=$owner, name=$name, created_at=$created, sort_key=$sort, \
                 status=$status, turns=0, outcome=NONE, autopilot_units=$autopilot, revision=$revision, \
                 ruleset=$ruleset, engine=$engine, state_schema=$schema, state_json=$state, \
                 updated_ms=$now RETURN NONE;",
            );
            event_statements(&mut sql, "e", events.len());
            let query = tx
                .query(sql)
                .bind(("row", jobs::rid("bbk_session", &meta.session)))
                .bind(("sid", meta.session.clone()))
                .bind(("owner", owner.to_owned()))
                .bind(("name", meta.name.clone()))
                .bind(("created", meta.created_at.clone()))
                .bind(("sort", format!("{created_ms:016}-{}", meta.session)))
                .bind(("status", status_text(state.status)))
                .bind(("autopilot", i64::try_from(autopilot_units).unwrap_or(0)))
                .bind(("revision", to_i64(state.revision)))
                .bind(("ruleset", i64::from(state.ruleset)))
                .bind(("engine", i64::from(state.engine)))
                .bind(("schema", i64::from(state.schema)))
                .bind(("state", state_json(state)?))
                .bind(("now", created_ms));
            let query = bind_events(query, &meta.session, "e", events)?;
            jobs::run(&tx, query).await?;
            write_turn(&tx, &meta.session, &initial, DecisionSource::Engine).await?;
            Ok(())
        }
    })
    .await?;
    Ok(())
}

/// Load a session owned by `owner`. Another owner's session reads as missing.
pub async fn load(
    repo: &Repository,
    owner: &str,
    session: &str,
) -> Result<Option<SessionRecord>, TxError> {
    let mut result = repo
        .db()
        .query("SELECT owner, name, created_at, state_json FROM ONLY $row")
        .bind(("row", jobs::rid("bbk_session", session)))
        .await?
        .check()?;
    let row: Option<SessionRow> = result.take(0)?;
    let Some(row) = row.filter(|row| row.owner == owner) else {
        return Ok(None);
    };
    Ok(Some(SessionRecord {
        meta: SessionMeta {
            session: session.to_owned(),
            name: row.name,
            created_at: row.created_at,
        },
        state: parse_state(&row.state_json)?,
    }))
}

/// Whether a batch with this request ID already committed; returns its step count.
pub async fn batch_steps(repo: &Repository, session: &str, batch: &str) -> Result<usize, TxError> {
    let mut result = repo
        .db()
        .query("SELECT VALUE id FROM bbk_action WHERE session=$sid AND batch=$batch")
        .bind(("sid", session.to_owned()))
        .bind(("batch", batch.to_owned()))
        .await?
        .check()?;
    let rows: Vec<surrealdb::types::RecordId> = result.take(0)?;
    Ok(rows.len())
}

/// Committed steps and saved selections for a retried Auto pilot batch.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct AutopilotReplay {
    pub accepted: usize,
    pub source: DecisionSource,
    pub decisions: Vec<AutopilotDecision>,
}

/// Recover saved decisions using the starting revisions of this batch's committed actions.
pub async fn autopilot_replay(
    repo: &Repository,
    session: &str,
    batch: &str,
) -> Result<Option<AutopilotReplay>, TxError> {
    let mut result = repo
        .db()
        .query("SELECT revision_before, source FROM bbk_action WHERE session=$sid AND batch=$batch")
        .bind(("sid", session.to_owned()))
        .bind(("batch", batch.to_owned()))
        .await?
        .check()?;
    let actions: Vec<BatchActionRow> = result.take(0)?;
    if actions.is_empty() {
        return Ok(None);
    }
    let ids: Vec<_> = actions
        .iter()
        .map(|action| decision_id(session, to_u64(action.revision_before)))
        .collect();
    let mut result = repo
        .db()
        .query("SELECT turn, version, record_json, revision FROM $ids ORDER BY revision ASC")
        .bind(("ids", ids))
        .await?
        .check()?;
    let rows: Vec<DecisionRow> = result.take(0)?;
    let source = if actions
        .iter()
        .all(|action| source_from(&action.source) == DecisionSource::Autopilot)
    {
        DecisionSource::Autopilot
    } else {
        DecisionSource::Fallback
    };
    Ok(Some(AutopilotReplay {
        accepted: actions.len(),
        source,
        decisions: rows.iter().filter_map(DecisionRow::decode).collect(),
    }))
}

/// Commit one accepted action atomically. Aborts with [`STALE`] when another writer moved
/// the head first; nothing is written then.
pub async fn commit(repo: &Repository, owner: &str, commit: &Commit<'_>) -> Result<(), TxError> {
    let state_text = state_json(commit.state)?;
    let outcome = outcome_text(commit.state.outcome)?;
    let closed_turns = u32::from(commit.closed.is_some());
    run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let state_text = state_text.clone();
        let outcome = outcome.clone();
        async move {
            let row = jobs::rid("bbk_session", commit.session);
            writer(&tx,owner).await?;
            let current = head(&tx, row.clone()).await?;
            let Some((stored_owner, revision)) = current else {
                return Err(abort(MISSING));
            };
            if stored_owner != owner {
                return Err(abort(MISSING));
            }
            if to_u64(revision) != commit.before_revision {
                return Err(abort(STALE));
            }
            let mut sql = String::from(
                "CREATE $action SET session=$sid, request_id=$request, batch=$batch, unit=$unit, \
                 source=$source, command=$command, revision_before=$rev_before, revision_after=$rev_after, \
                 created_ms=$now RETURN NONE;\
                 UPDATE $row SET revision=$rev_after, state_json=$state, status=$status, \
                 turns=turns + $closed, outcome=$outcome, updated_ms=$now RETURN NONE;",
            );
            event_statements(&mut sql, "e", commit.events.len());
            let now = chrono::Utc::now().timestamp_millis();
            let query = tx
                .query(sql)
                .bind((
                    "action",
                    jobs::rid("bbk_action", &format!("{}/{}", commit.session, commit.request_id)),
                ))
                .bind(("row", row))
                .bind(("sid", commit.session.to_owned()))
                .bind(("request", commit.request_id.to_owned()))
                .bind(("batch", commit.batch.to_owned()))
                .bind(("unit", commit.unit.to_owned()))
                .bind(("source", source_text(commit.source)))
                .bind(("command", commit.command.to_owned()))
                .bind(("rev_before", to_i64(commit.before_revision)))
                .bind(("rev_after", to_i64(commit.state.revision)))
                .bind(("state", state_text))
                .bind(("status", status_text(commit.state.status)))
                .bind(("closed", i64::from(closed_turns)))
                .bind(("outcome", outcome))
                .bind(("now", now));
            let query = bind_events(query, commit.session, "e", commit.events)?;
            jobs::run(&tx, query).await?;
            if let Some(closed) = commit.closed {
                write_turn(&tx, commit.session, closed, commit.source).await?;
            }
            Ok(())
        }
    })
    .await?;
    Ok(())
}

/// Record one Auto pilot selection after its actions committed. A retry overwrites the
/// same row (keyed by the revision the shortlist was issued at).
pub async fn record_decision(
    repo: &Repository,
    session: &str,
    record: &AutopilotDecision,
) -> Result<(), TxError> {
    let record_json = serde_json::to_string(record).map_err(|_| abort("bbk:encode"))?;
    run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let record_json = record_json.clone();
        async move {
            let (owner, _) = head(&tx, jobs::rid("bbk_session", session))
                .await?
                .ok_or_else(|| abort(MISSING))?;
            writer(&tx, &owner).await?;
            jobs::run(
                &tx,
                tx.query(
                    "UPSERT $row SET session=$sid, turn=$turn, revision=$revision, unit=$unit, \
             version=$version, record_json=$record, created_ms=$now RETURN NONE",
                )
                .bind(("row", decision_id(session, record.revision)))
                .bind(("sid", session.to_owned()))
                .bind(("turn", i64::from(record.turn)))
                .bind(("revision", to_i64(record.revision)))
                .bind(("unit", record.unit.clone()))
                .bind(("version", i64::from(record.v)))
                .bind(("record", record_json))
                .bind(("now", chrono::Utc::now().timestamp_millis())),
            )
            .await?;
            Ok(())
        }
    })
    .await?;
    Ok(())
}

/// Commit a pause or resume (no action row; events and head only).
pub async fn commit_control(
    repo: &Repository,
    owner: &str,
    session: &str,
    before_revision: u64,
    state: &GameState,
    events: &[EventRecord],
) -> Result<(), TxError> {
    let state_text = state_json(state)?;
    run_tx(repo.db(), RetryPolicy::default(), |tx| {
        let state_text = state_text.clone();
        async move {
            let row = jobs::rid("bbk_session", session);
            writer(&tx,owner).await?;
            let current = head(&tx, row.clone()).await?;
            match current {
                Some((stored_owner, _)) if stored_owner != owner => return Err(abort(MISSING)),
                None => return Err(abort(MISSING)),
                Some((_, revision)) if to_u64(revision) != before_revision => {
                    return Err(abort(STALE))
                }
                Some(_) => {}
            }
            let mut sql = String::from(
                "UPDATE $row SET revision=$rev_after, state_json=$state, status=$status, updated_ms=$now RETURN NONE;",
            );
            event_statements(&mut sql, "e", events.len());
            let query = tx
                .query(sql)
                .bind(("row", row))
                .bind(("sid", session.to_owned()))
                .bind(("rev_after", to_i64(state.revision)))
                .bind(("state", state_text))
                .bind(("status", status_text(state.status)))
                .bind(("now", chrono::Utc::now().timestamp_millis()));
            let query = bind_events(query, session, "e", events)?;
            jobs::run(&tx, query).await?;
            Ok(())
        }
    })
    .await?;
    Ok(())
}

/// Page `owner`'s sessions, newest first. The cursor is the last row's sort key.
pub async fn list(
    repo: &Repository,
    owner: &str,
    cursor: Option<&str>,
    limit: u16,
) -> Result<SessionsPage, TxError> {
    let fetch = i64::from(limit) + 1;
    let filter = if cursor.is_some() {
        "owner=$owner AND sort_key < $cursor"
    } else {
        "owner=$owner"
    };
    let mut result = repo
        .db()
        .query(format!(
            "SELECT record::id(id) AS session, name, created_at, sort_key, status, turns, outcome, \
             autopilot_units FROM bbk_session WHERE {filter} ORDER BY sort_key DESC LIMIT $fetch"
        ))
        .bind(("owner", owner.to_owned()))
        .bind(("cursor", cursor.unwrap_or_default().to_owned()))
        .bind(("fetch", fetch))
        .await?
        .check()?;
    let mut rows: Vec<SummaryRow> = result.take(0)?;
    let more = rows.len() > usize::from(limit);
    rows.truncate(usize::from(limit));
    let next_cursor = more
        .then(|| rows.last().map(|row| row.sort_key.clone()))
        .flatten();
    let sessions = rows
        .into_iter()
        .map(|row| SessionSummary {
            session: row.session,
            name: row.name,
            created_at: row.created_at,
            status: status_from(&row.status),
            turns: u32::try_from(row.turns).unwrap_or(0),
            outcome: row
                .outcome
                .as_deref()
                .and_then(|text| serde_json::from_str(text).ok()),
            autopilot_units: u8::try_from(row.autopilot_units).unwrap_or(0),
        })
        .collect();
    Ok(SessionsPage {
        sessions,
        next_cursor,
    })
}

/// The owner's newest unfinished Classic session, for "Resume game".
pub async fn resumable(repo: &Repository, owner: &str) -> Result<Option<String>, TxError> {
    let mut cursor = None;
    loop {
        let filter = if cursor.is_some() {
            "AND sort_key < $cursor"
        } else {
            ""
        };
        let mut result = repo
            .db()
            .query(format!(
                "SELECT record::id(id) AS session, sort_key, state_json FROM bbk_session \
                 WHERE owner=$owner AND status != 'finished' {filter} \
                 ORDER BY sort_key DESC LIMIT 1"
            ))
            .bind(("owner", owner.to_owned()))
            .bind(("cursor", cursor.unwrap_or_default()))
            .await?
            .check()?;
        let rows: Vec<ResumeRow> = result.take(0)?;
        let Some(row) = rows.into_iter().next() else {
            return Ok(None);
        };
        if parse_state(&row.state_json)?.is_classic() {
            return Ok(Some(row.session));
        }
        cursor = Some(row.sort_key);
    }
}

/// Recorded turns after `after_turn`, oldest first, with their events.
pub async fn history(
    repo: &Repository,
    session: &str,
    after_turn: Option<u32>,
    limit: u16,
) -> Result<(Vec<StoredTurn>, bool), TxError> {
    let from = after_turn.map_or(-1, i64::from);
    let fetch = i64::from(limit) + 1;
    let mut result = repo
        .db()
        .query(
            "SELECT turn, unit, controller, source, state_json FROM bbk_turn \
             WHERE session=$sid AND turn > $from ORDER BY turn ASC LIMIT $fetch",
        )
        .bind(("sid", session.to_owned()))
        .bind(("from", from))
        .bind(("fetch", fetch))
        .await?
        .check()?;
    let mut rows: Vec<TurnRow> = result.take(0)?;
    let more = rows.len() > usize::from(limit);
    rows.truncate(usize::from(limit));
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
        return Ok((Vec::new(), false));
    };
    let (first_turn, last_turn) = (first.turn, last.turn);
    let mut result = repo
        .db()
        .query(
            "SELECT payload, seq FROM bbk_event WHERE session=$sid AND turn >= $first AND turn <= $last \
             ORDER BY seq ASC",
        )
        .bind(("sid", session.to_owned()))
        .bind(("first", first_turn))
        .bind(("last", last_turn))
        .await?
        .check()?;
    let events: Vec<EventRow> = result.take(0)?;
    let mut events: Vec<EventRecord> = events
        .into_iter()
        .filter_map(|row| serde_json::from_str(&row.payload).ok())
        .collect();
    let mut result = repo
        .db()
        .query(
            "SELECT turn, version, record_json, revision FROM bbk_decision WHERE session=$sid \
             AND turn >= $first AND turn <= $last ORDER BY revision ASC",
        )
        .bind(("sid", session.to_owned()))
        .bind(("first", first_turn))
        .bind(("last", last_turn))
        .await?
        .check()?;
    let decisions: Vec<DecisionRow> = result.take(0)?;
    // Keep supported decision records and skip unknown or malformed records.
    let mut decisions: Vec<(i64, AutopilotDecision)> = decisions
        .into_iter()
        .filter_map(|row| row.decode().map(|record| (row.turn, record)))
        .collect();
    let mut turns = Vec::with_capacity(rows.len());
    for row in rows {
        let turn = u32::try_from(row.turn).unwrap_or(0);
        let (mine, rest): (Vec<EventRecord>, Vec<EventRecord>) =
            events.into_iter().partition(|event| event.turn == turn);
        events = rest;
        let (chosen, rest): (Vec<_>, Vec<_>) = decisions
            .into_iter()
            .partition(|(decision_turn, _)| *decision_turn == row.turn);
        decisions = rest;
        turns.push(StoredTurn {
            turn,
            unit: row.unit,
            controller: controller_from(&row.controller),
            source: source_from(&row.source),
            state: parse_state(&row.state_json)?,
            events: mine,
            decisions: chosen.into_iter().map(|(_, record)| record).collect(),
        });
    }
    Ok((turns, more))
}

#[cfg(all(test, feature = "embedded"))]
mod tests {
    use fleetworks_contracts::bbk::Command;
    use fleetworks_contracts::bbk::RosterEntry;
    use fleetworks_contracts::bbk::UnitKind;

    use super::*;
    use crate::bbk::rules::Actor;

    async fn repo(name: &str) -> (tempfile::TempDir, Repository) {
        let root = tempfile::tempdir().unwrap();
        let repo = Repository::connect(
            &crate::storage::open::Target::Embedded {
                path: root.path().join("db"),
            },
            "argos",
            name,
        )
        .await
        .unwrap();
        (root, repo)
    }

    fn meta(session: &str) -> SessionMeta {
        SessionMeta {
            session: session.to_owned(),
            name: "Game".to_owned(),
            created_at: "2026-12-05T10:00:00Z".to_owned(),
        }
    }

    fn new_game() -> (GameState, Vec<EventRecord>) {
        GameState::new(
            Ruleset::current(),
            &[RosterEntry::new(UnitKind::Knight, false)],
            &[RosterEntry::new(UnitKind::Bomber, true)],
            3,
        )
    }

    async fn end_turn(repo: &Repository, owner: &str, session: &str, request: &str) -> GameState {
        let record = load(repo, owner, session).await.unwrap().unwrap();
        let unit = record.state.active_unit.clone().unwrap();
        let step = record
            .state
            .apply(
                Ruleset::current(),
                &Actor {
                    unit: &unit,
                    expected_revision: record.state.revision,
                    controller_epoch: record.state.controller_epoch,
                    source: DecisionSource::Manual,
                },
                &Command::EndTurn,
            )
            .unwrap();
        commit(
            repo,
            owner,
            &Commit {
                session,
                request_id: request,
                batch: request,
                unit: &unit,
                command: "END_TURN",
                source: DecisionSource::Manual,
                before_revision: record.state.revision,
                state: &step.state,
                events: &step.events,
                closed: step.closed.as_ref(),
            },
        )
        .await
        .unwrap();
        step.state
    }

    #[tokio::test]
    async fn commits_snapshots_replay_and_reject_stale_writers_and_other_owners() {
        let (_root, repo) = repo("bbk_storage").await;
        let (state, events) = new_game();
        create(&repo, "ws-a", &meta("S1"), &state, &events)
            .await
            .unwrap();
        // A retried create is a no-op.
        create(&repo, "ws-a", &meta("S1"), &state, &events)
            .await
            .unwrap();
        assert!(
            load(&repo, "ws-b", "S1").await.unwrap().is_none(),
            "sessions are owner scoped"
        );
        let after = end_turn(&repo, "ws-a", "S1", "R1").await;
        assert_eq!(batch_steps(&repo, "S1", "R1").await.unwrap(), 1);
        let loaded = load(&repo, "ws-a", "S1").await.unwrap().unwrap();
        assert_eq!(loaded.state, after);
        // A writer holding the old revision is refused and nothing changes.
        let stale = commit(
            &repo,
            "ws-a",
            &Commit {
                session: "S1",
                request_id: "R2",
                batch: "R2",
                unit: "x",
                command: "END_TURN",
                source: DecisionSource::Manual,
                before_revision: state.revision,
                state: &state,
                events: &[],
                closed: None,
            },
        )
        .await;
        assert!(matches!(stale, Err(TxError::Abort(code)) if code == STALE));
        let other = commit_control(&repo, "ws-b", "S1", after.revision, &after, &[]).await;
        assert!(matches!(other, Err(TxError::Abort(code)) if code == MISSING));
        let (turns, more) = history(&repo, "S1", None, 10).await.unwrap();
        assert!(!more);
        assert_eq!(turns.len(), 2, "turn 0 plus one closed turn");
        assert_eq!(turns[0].turn, 0);
        assert_eq!(turns[1].turn, 1);
        assert!(turns[1].events.iter().any(|event| event.turn == 1));
        // Replaying the recorded turn-1 command on the turn-0 snapshot gives the stored end.
        let replay = turns[0]
            .state
            .apply(
                Ruleset::current(),
                &Actor {
                    unit: turns[0].state.active_unit.as_deref().unwrap(),
                    expected_revision: turns[0].state.revision,
                    controller_epoch: turns[0].state.controller_epoch,
                    source: DecisionSource::Manual,
                },
                &Command::EndTurn,
            )
            .unwrap();
        let recorded = replay.closed.unwrap().snapshot;
        assert_eq!(recorded.canonical_hash(), turns[1].state.canonical_hash());
    }

    fn decision(turn: u32, revision: u64, unit: &str) -> AutopilotDecision {
        use fleetworks_contracts::bbk::DecisionStage;
        use fleetworks_contracts::bbk::FallbackReason;
        use fleetworks_contracts::bbk::PlanView;
        use fleetworks_contracts::bbk::Posture;
        use fleetworks_contracts::bbk::StageKind;
        use fleetworks_contracts::bbk::Team;
        AutopilotDecision {
            v: AUTOPILOT_RECORD_VERSION,
            decision: format!("D{revision}_0"),
            turn,
            revision,
            unit: unit.to_owned(),
            team: Team::P1,
            posture: Some(Posture::Advance),
            stages: vec![DecisionStage {
                stage: StageKind::Posture,
                prompt: Some("BBK tactics on a 14x14 grid.\nPosture:".to_owned()),
                options: Vec::new(),
                choice: "ADVANCE".to_owned(),
                source: DecisionSource::Fallback,
                reason: Some(FallbackReason::Busy),
                raw_label: None,
                wrote: None,
                latency_ms: Some(3),
                prompt_tokens: None,
                token_limit: None,
                note: None,
            }],
            plans: vec![PlanView {
                choice: "A1".to_owned(),
                commands: vec![Command::EndTurn],
                score: 7,
                summary: "End turn".to_owned(),
            }],
            choice: Some("A1".to_owned()),
            source: DecisionSource::Fallback,
            ran: 1,
            cut_short: false,
            hidden: false,
            reason_text: None,
            reason_missing: Some(FallbackReason::Busy),
            reason_ms: None,
            reason_max_tokens: None,
            policy: None,
        }
    }

    #[tokio::test]
    async fn current_and_legacy_decisions_round_trip_and_unknown_versions_are_skipped() {
        let (_root, repo) = repo("bbk_decisions").await;
        let (state, events) = new_game();
        create(&repo, "ws-a", &meta("S1"), &state, &events)
            .await
            .unwrap();
        let before = load(&repo, "ws-a", "S1").await.unwrap().unwrap().state;
        let unit = before.active_unit.clone().unwrap();
        let record = decision(before.turn, before.revision, &unit);
        record_decision(&repo, "S1", &record).await.unwrap();
        // A retry overwrites the same row instead of adding a second one.
        record_decision(&repo, "S1", &record).await.unwrap();
        let mut legacy = decision(before.turn, before.revision + 1, &unit);
        legacy.v = LEGACY_AUTOPILOT_RECORD_VERSION;
        record_decision(&repo, "S1", &legacy).await.unwrap();
        // A record from a future version is skipped, so the timeline says "not recorded".
        let mut future = decision(before.turn, before.revision + 50, &unit);
        future.v = AUTOPILOT_RECORD_VERSION + 1;
        record_decision(&repo, "S1", &future).await.unwrap();
        end_turn(&repo, "ws-a", "S1", "R1").await;
        let (turns, _) = history(&repo, "S1", None, 10).await.unwrap();
        assert!(turns[0].decisions.is_empty(), "turn 0 has no decisions");
        let closed = turns
            .iter()
            .find(|turn| turn.turn == before.turn)
            .expect("the acting unit's closed turn");
        assert_eq!(closed.decisions, vec![record, legacy]);
    }

    #[tokio::test]
    async fn sessions_page_newest_first_without_duplicates_per_owner() {
        let (_root, repo) = repo("bbk_paging").await;
        let (state, events) = new_game();
        for index in 0..5 {
            create(&repo, "ws-a", &meta(&format!("S{index}")), &state, &events)
                .await
                .unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
        create(&repo, "ws-b", &meta("other"), &state, &events)
            .await
            .unwrap();
        let first = list(&repo, "ws-a", None, 2).await.unwrap();
        let second = list(&repo, "ws-a", first.next_cursor.as_deref(), 2)
            .await
            .unwrap();
        let third = list(&repo, "ws-a", second.next_cursor.as_deref(), 2)
            .await
            .unwrap();
        let ids: Vec<String> = [first, second, third]
            .into_iter()
            .flat_map(|page| page.sessions.into_iter().map(|row| row.session))
            .collect();
        assert_eq!(ids, vec!["S4", "S3", "S2", "S1", "S0"]);
        assert_eq!(
            resumable(&repo, "ws-a").await.unwrap().as_deref(),
            Some("S4")
        );
        assert_eq!(resumable(&repo, "ws-c").await.unwrap(), None);
    }
}
