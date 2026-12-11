//! Dataset descriptors and source-bounded pages on the shared repository.

use std::fmt;
use std::ops::Bound;

use anyhow::Result;
use fleetworks_contracts::analysis::{
    AnalysisRow, AnalysisScope, DatasetKey, DatasetRef, MAX_ANALYSIS_FIELD_BYTES,
    MAX_ANALYSIS_VALUE_BYTES, MAX_CSV_DATASETS,
};
use fleetworks_contracts::bbk::Outcome;
use sha2::{Digest, Sha256};
use surrealdb::types::{RecordId, RecordIdKey, RecordIdKeyRange, SurrealValue};

use super::jobs::{rid, run, take};
use super::repo::Repository;
use super::tx::{run_tx, RetryPolicy, Tx, TxError};

mod csv;
mod graph;
mod profile;
mod runs;
#[cfg(all(test, feature = "embedded"))]
mod tests;

pub use csv::{import_csv, import_csv_with_resources, CsvImportError};
pub use profile::{
    execute_profile, execute_profile_with_resources, insert_profile_in, plan_exploration,
    plan_exploration_with_policy, plan_next_exploration, prepare_profile_in, profile_key,
    read_profile, recommend_product, recommend_product_with_policy, validate_product,
    ProfileAdmission, PROFILE_OPERATION,
};
pub use runs::{
    insert_confirmed_build_in, insert_exploration_in, insert_run_in, latest_exploration,
    latest_publications, latest_run, read_build_attempt, read_exploration, read_run, reusable_run,
    run_for_worker, save_run_for_worker,
};

pub const SCHEMA: &str = concat!(
    include_str!("schema/analysis.surql"),
    "\n",
    include_str!("schema/analysis-graph.surql")
);
/// Existing Jobs delivery receives this Embedded-only operation.
pub const POOL: &str = "dataset_analysis";

/// Hard cap on rows held by one source page. Each row has independent byte caps.
pub const MAX_ANALYSIS_PAGE_ROWS: usize = 64;
const ACTOR_FIELDS: &[&str] = &[
    "source_id",
    "name",
    "actor_type",
    "country_of_origin",
    "countries_operated_in",
    "source_datasets",
    "source_urls",
];
const BBK_SESSION_FIELDS: &[&str] = &[
    "session_id",
    "name",
    "created_at",
    "status",
    "closed_turns",
    "outcome",
    "initial_autopilot_units",
    "ruleset",
    "engine",
];
const BBK_TURN_FIELDS: &[&str] = &[
    "session_id",
    "turn",
    "unit",
    "controller",
    "decision_source",
    "ruleset",
    "engine",
];
const BBK_TURN_REVISION: &str = "bbk-turns-v1-";
const ACTOR_UNAVAILABLE: &str = "actors-v1-unavailable";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScopeError {
    SourceChanged,
    Missing,
    UnknownField,
}

impl fmt::Display for ScopeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::SourceChanged => {
                "The source revision changed. Refresh the dataset and try again."
            }
            Self::Missing => "This dataset is unavailable.",
            Self::UnknownField => "A selected field is missing from this revision.",
        })
    }
}

impl std::error::Error for ScopeError {}

pub const SOURCE_CHANGED: &str = "analysis_source_changed";
const UNKNOWN_FIELD: &str = "analysis_unknown_field";

fn scope_error(error: TxError) -> anyhow::Error {
    match &error {
        TxError::Abort(reason) if reason == SOURCE_CHANGED => ScopeError::SourceChanged.into(),
        TxError::Abort(reason) if reason == UNKNOWN_FIELD => ScopeError::UnknownField.into(),
        _ => error.into(),
    }
}

fn hash(parts: &[&str]) -> String {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

fn field_names(fields: &[&str]) -> Vec<String> {
    fields.iter().map(|field| (*field).to_owned()).collect()
}

#[derive(SurrealValue)]
struct CsvDatasetRow {
    id: String,
    title: String,
    revision: String,
    fields: Vec<String>,
    row_count: i64,
}

impl CsvDatasetRow {
    fn into_ref(self) -> DatasetRef {
        let mut dataset = DatasetRef::new(
            DatasetKey::Csv { id: self.id },
            self.title,
            self.revision,
            self.fields,
        );
        dataset.row_count = u64::try_from(self.row_count).ok();
        dataset
    }
}

#[derive(SurrealValue)]
struct ActorSeedHead {
    status: String,
    fingerprint: String,
    updated_at: String,
}

async fn actor_dataset_in(tx: &Tx) -> Result<DatasetRef, TxError> {
    let mut output = run(
        tx,
        tx.query(
            "SELECT status, fingerprint, updated_at FROM ONLY brain_actor_seed:catalog;
             RETURN (SELECT VALUE next_sequence FROM ONLY actor_search_control:catalog) ?? 0;
             RETURN (SELECT VALUE reset_epoch FROM ONLY storage_meta:epoch) ?? '';",
        ),
    )
    .await?;
    let head: Option<ActorSeedHead> = take(&mut output, 0)?;
    let sequence: i64 = take::<Option<i64>>(&mut output, 1)?.unwrap_or_default();
    let reset: String = take::<Option<String>>(&mut output, 2)?.unwrap_or_default();
    let complete = head.as_ref().filter(|head| head.status == "complete");
    let revision = complete.map_or_else(
        || ACTOR_UNAVAILABLE.to_owned(),
        |head| {
            hash(&[
                "actors-v1",
                &head.fingerprint,
                &head.updated_at,
                &sequence.to_string(),
                &reset,
            ])
        },
    );
    let mut dataset = DatasetRef::new(
        DatasetKey::Actors,
        "Actors".into(),
        revision,
        field_names(ACTOR_FIELDS),
    );
    if complete.is_none() {
        dataset.row_count = Some(0);
    }
    Ok(dataset)
}

async fn bbk_dataset_in(
    tx: &Tx,
    owner: &str,
    session_id: Option<&str>,
    pinned: Option<&str>,
) -> Result<Option<DatasetRef>, TxError> {
    let Some(session) = session_id else {
        let mut output = run(
            tx,
            tx.query("SELECT VALUE generation FROM ONLY $head")
                .bind(("head", rid("analysis_bbk_head", owner))),
        )
        .await?;
        let generation: i64 = take::<Option<i64>>(&mut output, 0)?.unwrap_or_default();
        return Ok(Some(DatasetRef::new(
            DatasetKey::Bbk { session_id: None },
            "BBK sessions".into(),
            format!("bbk-sessions-v1-{generation}"),
            field_names(BBK_SESSION_FIELDS),
        )));
    };

    #[derive(SurrealValue)]
    struct SessionHead {
        name: String,
        turns: i64,
    }

    let mut output = run(
        tx,
        tx.query("SELECT name, turns FROM ONLY $row WHERE owner=$owner")
            .bind(("row", rid("bbk_session", session)))
            .bind(("owner", owner.to_owned())),
    )
    .await?;
    let Some(head): Option<SessionHead> = take(&mut output, 0)? else {
        return Ok(None);
    };
    let current = u64::try_from(head.turns).map_err(|_| TxError::Abort(SOURCE_CHANGED.into()))?;
    let turns = match pinned {
        Some(revision) => revision
            .strip_prefix(BBK_TURN_REVISION)
            .and_then(parse_number)
            .filter(|turn| *turn <= current)
            .ok_or_else(|| TxError::Abort(SOURCE_CHANGED.into()))?,
        None => current,
    };
    let mut dataset = DatasetRef::new(
        DatasetKey::Bbk {
            session_id: Some(session.to_owned()),
        },
        bounded_label(&head.name, "BBK session"),
        format!("{BBK_TURN_REVISION}{turns}"),
        field_names(BBK_TURN_FIELDS),
    );
    // The deployed board is snapshot zero.
    dataset.row_count = turns.checked_add(1);
    Ok(Some(dataset))
}

fn bounded_label(input: &str, fallback: &str) -> String {
    let mut label = String::new();
    for character in input.chars().filter(|character| !character.is_control()) {
        if label.len() + character.len_utf8() > MAX_ANALYSIS_FIELD_BYTES {
            break;
        }
        label.push(character);
    }
    if label.trim().is_empty() {
        return fallback.to_owned();
    }
    label
}

async fn csv_dataset_in(tx: &Tx, owner: &str, id: &str) -> Result<Option<DatasetRef>, TxError> {
    let mut output = run(
        tx,
        tx.query(
            "SELECT record::id(id) AS id, title, revision, fields, row_count FROM ONLY $row
             WHERE owner=$owner AND ready",
        )
        .bind(("row", rid("analysis_dataset", id)))
        .bind(("owner", owner.to_owned())),
    )
    .await?;
    Ok(take::<Option<CsvDatasetRow>>(&mut output, 0)?.map(CsvDatasetRow::into_ref))
}

async fn dataset_in(
    tx: &Tx,
    owner: &str,
    key: &DatasetKey,
    pinned: Option<&str>,
) -> Result<Option<DatasetRef>, TxError> {
    let dataset = match key {
        DatasetKey::Actors => Some(actor_dataset_in(tx).await?),
        DatasetKey::Bbk { session_id } => {
            bbk_dataset_in(tx, owner, session_id.as_deref(), pinned).await?
        }
        DatasetKey::Csv { id } => csv_dataset_in(tx, owner, id).await?,
        _ => None,
    };
    if pinned
        .zip(dataset.as_ref())
        .is_some_and(|(expected, dataset)| expected != dataset.revision)
    {
        return Err(TxError::Abort(SOURCE_CHANGED.into()));
    }
    Ok(dataset)
}

/// List built-in sources and the workstation's bounded catalog of ready imports.
pub async fn datasets(repo: &Repository, owner: &str) -> Result<Vec<DatasetRef>> {
    Ok(run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        let mut datasets = vec![actor_dataset_in(&tx).await?];
        datasets.extend(bbk_dataset_in(&tx, owner, None, None).await?);
        let mut output = run(
            &tx,
            tx.query(
                "SELECT record::id(id) AS id, title, revision, fields, row_count, imported_at
                 FROM analysis_dataset WHERE owner=$owner AND ready
                 ORDER BY imported_at DESC, id ASC LIMIT $limit",
            )
            .bind(("owner", owner.to_owned()))
            .bind(("limit", MAX_CSV_DATASETS as i64)),
        )
        .await?;
        // The timestamp is used for ordering, with the row ID as a stable tie-breaker.
        let imports: Vec<CsvDatasetRow> = take(&mut output, 0)?;
        datasets.extend(imports.into_iter().map(CsvDatasetRow::into_ref));
        Ok(datasets)
    })
    .await?
    .value)
}

/// The current descriptor for a source. Unknown/unauthorized sources are absent.
pub async fn dataset(
    repo: &Repository,
    owner: &str,
    key: &DatasetKey,
) -> Result<Option<DatasetRef>> {
    key.validate()?;
    Ok(run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        dataset_in(&tx, owner, key, None).await
    })
    .await?
    .value)
}

async fn scoped_dataset_in(
    tx: &Tx,
    owner: &str,
    scope: &AnalysisScope,
) -> Result<Option<DatasetRef>, TxError> {
    let dataset = dataset_in(tx, owner, &scope.dataset, Some(&scope.revision)).await?;
    if let Some(dataset) = &dataset {
        let mut requested = scope
            .fields
            .iter()
            .chain(&scope.group_field)
            .chain(&scope.order_field)
            .chain(&scope.target_field);
        if requested.any(|name| !dataset.fields.contains(name)) {
            return Err(TxError::Abort(UNKNOWN_FIELD.into()));
        }
    }
    Ok(dataset)
}

/// Resolve the exact revision and fields used by a job. An immutable BBK
/// session prefix stays readable if a later turn commits.
pub async fn dataset_for_scope(
    repo: &Repository,
    owner: &str,
    scope: &AnalysisScope,
) -> Result<Option<DatasetRef>> {
    scope.validate()?;
    run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        scoped_dataset_in(&tx, owner, scope).await
    })
    .await
    .map(|committed| committed.value)
    .map_err(scope_error)
}

/// An ordered page of projected records and its revision-specific coverage.
#[derive(Debug)]
pub struct AnalysisPage {
    pub rows: Vec<AnalysisRow>,
    pub next_cursor: Option<String>,
    pub total_rows: Option<u64>,
}

fn parse_number(input: &str) -> Option<u64> {
    input
        .parse::<u64>()
        .ok()
        .filter(|number| number.to_string() == input)
}

fn numeric_bound(input: Option<&str>) -> i64 {
    input
        .and_then(parse_number)
        .and_then(|value| i64::try_from(value).ok())
        .unwrap_or(-1)
}

fn record_range(table: &str, from: &str, until: Option<&str>) -> RecordId {
    let start = Bound::Excluded(from.into());
    let end = until.map_or(Bound::Unbounded, |until| Bound::Excluded(until.into()));
    RecordId::new(
        table,
        RecordIdKey::Range(Box::new(RecordIdKeyRange { start, end })),
    )
}

fn safe_value(value: String) -> Option<String> {
    (value.len() <= MAX_ANALYSIS_VALUE_BYTES).then_some(value)
}

#[derive(SurrealValue)]
struct ActorSourceRow {
    id: String,
    raw: String,
}

impl ActorSourceRow {
    fn into_row(self) -> Result<AnalysisRow, TxError> {
        let actor: crate::actor_catalog::Actor = serde_json::from_str(&self.raw)
            .map_err(|_| TxError::Abort("analysis_actor_projection_invalid".into()))?;
        let mut cells = vec![
            safe_value(actor.source_id),
            safe_value(actor.name),
            actor
                .metadata
                .get("actor_type")
                .cloned()
                .and_then(safe_value),
        ];
        cells.extend(
            ACTOR_FIELDS[3..]
                .iter()
                .map(|field| actor.metadata.get(*field).cloned().and_then(safe_value)),
        );
        Ok(AnalysisRow::new(self.id, cells))
    }
}

const ACTOR_FILTER: &str = "
    scope_key=$scope AND catalog_json != NONE
    AND type::record('memory',record::id(id)).lifecycle='active'
    AND type::record('memory',record::id(id)).memory_kind='actor'
    AND !record::exists(type::record('brain_actor_redirect',record::id(id)))";

async fn actor_page(
    tx: &Tx,
    after: Option<&str>,
    limit: i64,
) -> Result<Vec<(AnalysisRow, String)>, TxError> {
    // Keep the bound range dynamic to let the pinned SurrealDB engine stop
    // scanning after LIMIT, as the existing canonical catalog browser does.
    let mut output = run(
        tx,
        tx.query(format!(
            "SELECT record::id(id) AS id, catalog_json AS raw FROM array::first([$range])
             WHERE {ACTOR_FILTER} ORDER BY id ASC LIMIT $limit"
        ))
        .bind((
            "range",
            record_range("brain_actor", after.unwrap_or_default(), None),
        ))
        .bind(("scope", crate::actor_catalog::SCOPE))
        .bind(("limit", limit)),
    )
    .await?;
    take::<Vec<ActorSourceRow>>(&mut output, 0)?
        .into_iter()
        .map(|row| {
            let cursor = row.id.clone();
            Ok((row.into_row()?, cursor))
        })
        .collect()
}

#[derive(SurrealValue)]
struct BbkSessionRow {
    id: String,
    sort_key: String,
    name: String,
    created_at: String,
    status: String,
    turns: i64,
    outcome: Option<String>,
    autopilot_units: i64,
    ruleset: i64,
    engine: i64,
}

impl BbkSessionRow {
    fn into_row(self) -> AnalysisRow {
        let outcome = (self.status == "finished")
            .then_some(self.outcome)
            .flatten()
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Outcome>(raw).ok())
            .map(|outcome| match outcome {
                Outcome::Winner { team } => team.label().to_owned(),
                Outcome::Draw => "Draw".to_owned(),
            });
        AnalysisRow::new(
            self.id.clone(),
            vec![
                Some(self.id),
                safe_value(self.name),
                Some(self.created_at),
                Some(self.status),
                Some(self.turns.to_string()),
                outcome,
                Some(self.autopilot_units.to_string()),
                Some(self.ruleset.to_string()),
                Some(self.engine.to_string()),
            ],
        )
    }
}

const BBK_SESSION_SELECT: &str =
    "SELECT record::id(id) AS id, sort_key, name, created_at, status, turns, outcome,
     autopilot_units, ruleset, engine";

async fn bbk_sessions_page(
    tx: &Tx,
    owner: &str,
    after: Option<&str>,
    limit: i64,
) -> Result<Vec<(AnalysisRow, String)>, TxError> {
    let filter = if after.is_some() {
        "owner=$owner AND sort_key<$cursor"
    } else {
        "owner=$owner"
    };
    let mut output = run(
        tx,
        tx.query(format!(
            "{BBK_SESSION_SELECT} FROM bbk_session WHERE {filter}
             ORDER BY sort_key DESC LIMIT $limit"
        ))
        .bind(("owner", owner.to_owned()))
        .bind(("cursor", after.unwrap_or_default().to_owned()))
        .bind(("limit", limit)),
    )
    .await?;
    Ok(take::<Vec<BbkSessionRow>>(&mut output, 0)?
        .into_iter()
        .map(|row| {
            let cursor = row.sort_key.clone();
            (row.into_row(), cursor)
        })
        .collect())
}

#[derive(SurrealValue)]
struct BbkTurnRow {
    turn: i64,
    unit: String,
    controller: String,
    source: String,
    ruleset: i64,
    engine: i64,
}

impl BbkTurnRow {
    fn into_row(self, session: &str) -> AnalysisRow {
        let turn = self.turn.to_string();
        AnalysisRow::new(
            turn.clone(),
            vec![
                Some(session.to_owned()),
                Some(turn),
                (!self.unit.is_empty()).then_some(self.unit),
                Some(self.controller),
                Some(self.source),
                Some(self.ruleset.to_string()),
                Some(self.engine.to_string()),
            ],
        )
    }
}

// Turn source and controller are common to both playback perspectives. Never
// select live heads, decision payloads, raw events, relations or snapshot hashes.
const BBK_TURN_SELECT: &str = "SELECT turn, unit, controller, source, ruleset, engine";

async fn bbk_turns_page(
    tx: &Tx,
    session: &str,
    max_turn: i64,
    after: Option<&str>,
    limit: i64,
) -> Result<Vec<(AnalysisRow, String)>, TxError> {
    let mut output = run(
        tx,
        tx.query(format!(
            "{BBK_TURN_SELECT} FROM bbk_turn WHERE session=$session_key AND turn>$after
             AND turn<=$last ORDER BY turn ASC LIMIT $limit"
        ))
        .bind(("session_key", session.to_owned()))
        .bind(("after", numeric_bound(after)))
        .bind(("last", max_turn))
        .bind(("limit", limit)),
    )
    .await?;
    Ok(take::<Vec<BbkTurnRow>>(&mut output, 0)?
        .into_iter()
        .map(|row| {
            let cursor = row.turn.to_string();
            (row.into_row(session), cursor)
        })
        .collect())
}

pub(super) fn csv_row_key(dataset: &str, row: u64) -> String {
    format!("{dataset}/{row:012}")
}

#[derive(SurrealValue)]
struct CsvRow {
    id: RecordId,
    cells: Vec<String>,
}

impl CsvRow {
    fn into_row(self) -> Result<AnalysisRow, TxError> {
        let RecordIdKey::String(key) = &self.id.key else {
            return Err(TxError::Abort("analysis_csv_row_invalid".into()));
        };
        let row = key
            .rsplit_once('/')
            .and_then(|(_, number)| number.parse::<u64>().ok())
            .ok_or_else(|| TxError::Abort("analysis_csv_row_invalid".into()))?;
        Ok(AnalysisRow::new(
            row.to_string(),
            self.cells.into_iter().map(Some).collect(),
        ))
    }
}

async fn csv_page(
    tx: &Tx,
    id: &str,
    after: Option<&str>,
    count: u64,
    limit: i64,
) -> Result<Vec<(AnalysisRow, String)>, TxError> {
    let after = after.and_then(parse_number).unwrap_or(0);
    let mut output = run(
        tx,
        tx.query(
            "SELECT id, cells FROM array::first([$page])
             ORDER BY id ASC LIMIT $limit",
        )
        .bind((
            "page",
            record_range(
                "analysis_csv_row",
                &csv_row_key(id, after.min(count)),
                Some(&csv_row_key(id, count.saturating_add(1))),
            ),
        ))
        .bind(("limit", limit)),
    )
    .await?;
    take::<Vec<CsvRow>>(&mut output, 0)?
        .into_iter()
        .map(|row| {
            let row = row.into_row()?;
            let cursor = row.id.clone();
            Ok((row, cursor))
        })
        .collect()
}

fn max_turn(dataset: &DatasetRef) -> i64 {
    dataset
        .row_count
        .and_then(|count| count.checked_sub(1))
        .and_then(|turn| i64::try_from(turn).ok())
        .unwrap_or(-1)
}

/// Read one keyset page from the pinned source. Membership, projection and
/// the mutable-source revision check share a single database snapshot.
pub async fn rows(
    repo: &Repository,
    owner: &str,
    scope: &AnalysisScope,
    after: Option<&str>,
    limit: usize,
) -> Result<AnalysisPage> {
    scope.validate()?;
    let limit = limit.clamp(1, MAX_ANALYSIS_PAGE_ROWS);
    run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        let Some(dataset) = scoped_dataset_in(&tx, owner, scope).await? else {
            return Ok(None);
        };
        let fetch = limit as i64 + 1;
        let mut records = if dataset.row_count == Some(0) {
            Vec::new()
        } else {
            match &dataset.key {
                DatasetKey::Actors => actor_page(&tx, after, fetch).await?,
                DatasetKey::Bbk { session_id: None } => {
                    bbk_sessions_page(&tx, owner, after, fetch).await?
                }
                DatasetKey::Bbk {
                    session_id: Some(session),
                } => bbk_turns_page(&tx, session, max_turn(&dataset), after, fetch).await?,
                DatasetKey::Csv { id } => {
                    csv_page(&tx, id, after, dataset.row_count.unwrap_or(0), fetch).await?
                }
                _ => Vec::new(),
            }
        };
        let more = records.len() > limit;
        records.truncate(limit);
        let next_cursor = if more {
            records.last().map(|(_, cursor)| cursor.clone())
        } else {
            None
        };
        Ok(Some(AnalysisPage {
            rows: records.into_iter().map(|(row, _)| row).collect(),
            next_cursor,
            total_rows: dataset.row_count,
        }))
    })
    .await
    .map_err(scope_error)?
    .value
    .ok_or_else(|| ScopeError::Missing.into())
}

/// Open a source row using the same owner, revision and projection as a page.
pub async fn evidence(
    repo: &Repository,
    owner: &str,
    scope: &AnalysisScope,
    row_id: &str,
) -> Result<Option<AnalysisRow>> {
    scope.validate()?;
    run_tx(repo.db(), RetryPolicy::default(), |tx| async move {
        let Some(dataset) = scoped_dataset_in(&tx, owner, scope).await? else {
            return Ok(None);
        };
        if dataset.row_count == Some(0) {
            return Ok(None);
        }
        let row = match &dataset.key {
            DatasetKey::Actors => {
                let mut output = run(
                    &tx,
                    tx.query(format!(
                        "SELECT record::id(id) AS id, catalog_json AS raw FROM ONLY $row
                         WHERE {ACTOR_FILTER}"
                    ))
                    .bind(("row", rid("brain_actor", row_id)))
                    .bind(("scope", crate::actor_catalog::SCOPE)),
                )
                .await?;
                take::<Option<ActorSourceRow>>(&mut output, 0)?
                    .map(ActorSourceRow::into_row)
                    .transpose()?
            }
            DatasetKey::Bbk { session_id: None } => {
                let mut output = run(
                    &tx,
                    tx.query(format!(
                        "{BBK_SESSION_SELECT} FROM ONLY $row WHERE owner=$owner"
                    ))
                    .bind(("row", rid("bbk_session", row_id)))
                    .bind(("owner", owner.to_owned())),
                )
                .await?;
                take::<Option<BbkSessionRow>>(&mut output, 0)?.map(BbkSessionRow::into_row)
            }
            DatasetKey::Bbk {
                session_id: Some(session),
            } => {
                let turn = numeric_bound(Some(row_id));
                if !(0..=max_turn(&dataset)).contains(&turn) {
                    return Ok(None);
                }
                let mut output = run(
                    &tx,
                    tx.query(format!("{BBK_TURN_SELECT} FROM ONLY $row"))
                        .bind(("row", rid("bbk_turn", &format!("{session}/{turn:08}")))),
                )
                .await?;
                take::<Option<BbkTurnRow>>(&mut output, 0)?.map(|row| row.into_row(session))
            }
            DatasetKey::Csv { id } => {
                let Some(number) = parse_number(row_id)
                    .filter(|number| (1..=dataset.row_count.unwrap_or(0)).contains(number))
                else {
                    return Ok(None);
                };
                let mut output = run(
                    &tx,
                    tx.query("SELECT id, cells FROM ONLY $row")
                        .bind(("row", rid("analysis_csv_row", &csv_row_key(id, number)))),
                )
                .await?;
                take::<Option<CsvRow>>(&mut output, 0)?
                    .map(CsvRow::into_row)
                    .transpose()?
            }
            _ => None,
        };
        Ok(row)
    })
    .await
    .map(|committed| committed.value)
    .map_err(scope_error)
}
