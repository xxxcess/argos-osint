//! UTC hour totals for each observed network context. An interface counter
//! delta describes a half-open time interval, not a sample at one instant.

use std::collections::BTreeMap;

use anyhow::Result;
use fleetworks_contracts::watch::{Hour, Kind, Observation};
use surrealdb::types::{RecordId, SurrealValue};

use super::jobs;
use super::Repository;
use super::TxError;
use crate::storage::tx::Tx;

const HOUR: u64 = 3_600_000;
const RETAINED: usize = 28 * 24;
const MAX_CONTEXTS: usize = 32;
type Bucket = BTreeMap<String, Hour>;

#[derive(SurrealValue)]
struct Saved {
    start_ms: i64,
    payload: String,
}

#[derive(SurrealValue)]
struct Write {
    id: RecordId,
    owner: String,
    start_ms: i64,
    payload: String,
}

fn start(at_ms: u64) -> u64 {
    at_ms / HOUR * HOUR
}

fn add(bucket: &mut Bucket, sample: &Hour) {
    if let Some(current) = bucket.get_mut(&sample.subject) {
        current.sent = current.sent.saturating_add(sample.sent);
        current.received = current.received.saturating_add(sample.received);
        current.duration_ms = current.duration_ms.saturating_add(sample.duration_ms);
        current.samples = current.samples.saturating_add(sample.samples);
    } else if bucket.len() < MAX_CONTEXTS {
        bucket.insert(sample.subject.clone(), sample.clone());
    }
}

// Never turn resets or gaps into zero traffic. Split a crossing sample in
// proportion to observed milliseconds. The later hour receives any remainder.
fn deltas(rows: &[Observation], cutoff: u64) -> BTreeMap<u64, Bucket> {
    let mut buckets = BTreeMap::new();
    for row in rows {
        if row.kind != Kind::Interface
            || row.subject.is_empty()
            || row.subject.len() > 256
            || !(1..=HOUR).contains(&row.duration_ms)
        {
            continue;
        }
        let Some(begin) = row.at_ms.checked_sub(row.duration_ms) else {
            continue;
        };
        let boundary = start(row.at_ms);
        let first_ms = boundary.saturating_sub(begin);
        let fraction = |value: u64| {
            (u128::from(value) * u128::from(first_ms) / u128::from(row.duration_ms)) as u64
        };
        let sent = fraction(row.sent);
        let received = fraction(row.received);
        for (start_ms, duration_ms, sent, received) in [
            (start(begin), first_ms, sent, received),
            (
                boundary,
                row.duration_ms - first_ms,
                row.sent - sent,
                row.received - received,
            ),
        ] {
            if duration_ms > 0 && start_ms >= cutoff {
                add(
                    buckets.entry(start_ms).or_default(),
                    &Hour {
                        start_ms,
                        subject: row.subject.clone(),
                        sent,
                        received,
                        duration_ms,
                        samples: 1,
                    },
                );
            }
        }
    }
    buckets
}

/// Roll up incoming deltas inside the same transaction as their raw events.
/// The guard prevents two writers updating the same bucket from losing counts.
pub(super) async fn update(
    tx: &Tx,
    owner: &str,
    latest_hour: i64,
    rows: &[Observation],
) -> Result<i64, TxError> {
    let newest = rows.iter().map(|row| start(row.at_ms)).max().unwrap_or(0);
    let newest = i64::try_from(newest)
        .map_err(|_| TxError::Abort("invalid Watch time".into()))?
        .max(latest_hour);
    let cutoff = (newest - (RETAINED as i64 - 1) * HOUR as i64).max(0);
    if newest > latest_hour {
        jobs::run(
            tx,
            tx.query("DELETE watch_hour WHERE owner=$owner AND start_ms<$cutoff RETURN NONE")
                .bind(("owner", owner.to_owned()))
                .bind(("cutoff", cutoff)),
        )
        .await?;
    }
    let changes = deltas(rows, cutoff as u64);
    if changes.is_empty() {
        return Ok(newest);
    }
    let key = |at| jobs::rid("watch_hour", &format!("{owner}/{at}"));
    let ids: Vec<_> = changes.keys().copied().map(key).collect();
    let mut result = jobs::run(
        tx,
        tx.query("SELECT start_ms, payload FROM $ids WHERE owner=$owner")
            .bind(("ids", ids))
            .bind(("owner", owner.to_owned())),
    )
    .await?;
    let saved: Vec<Saved> = jobs::take(&mut result, 0)?;
    let mut previous: BTreeMap<_, _> = saved
        .into_iter()
        .map(|item| (item.start_ms, item.payload))
        .collect();
    let mut writes = Vec::with_capacity(changes.len());
    for (at, bucket) in changes {
        let start_ms = at as i64;
        let mut totals: Bucket = match previous.remove(&start_ms) {
            Some(payload) => serde_json::from_str(&payload)
                .map_err(|_| TxError::Abort("invalid Watch hour".into()))?,
            None => Bucket::new(),
        };
        for sample in bucket.values() {
            add(&mut totals, sample);
        }
        writes.push(Write {
            id: key(at),
            owner: owner.to_owned(),
            start_ms,
            payload: serde_json::to_string(&totals)
                .map_err(|_| TxError::Abort("invalid Watch hour".into()))?,
        });
    }
    jobs::run(
        tx,
        tx.query("INSERT INTO watch_hour $rows ON DUPLICATE KEY UPDATE payload=$input.payload RETURN NONE")
            .bind(("rows", writes)),
    )
    .await?;
    Ok(newest)
}

/// Return the most recent interface-hour records, oldest first, breaking ties
/// by context name. Hours with no observed interval are absent.
pub async fn hours(repo: &Repository, owner: &str, limit: usize) -> Result<Vec<Hour>> {
    super::validate_owner(owner)?;
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut result = repo
        .db()
        .query(
            "SELECT start_ms, payload FROM watch_hour WHERE owner=$owner
             ORDER BY start_ms DESC LIMIT $limit",
        )
        .bind(("owner", owner.to_owned()))
        .bind(("limit", limit.min(RETAINED) as i64))
        .await?
        .check()?;
    let rows: Vec<Saved> = result.take(0)?;
    let mut output = Vec::new();
    for row in rows {
        let bucket: Bucket = serde_json::from_str(&row.payload)?;
        output.extend(bucket.into_values().rev().take(limit - output.len()));
        if output.len() == limit {
            break;
        }
    }
    output.reverse();
    Ok(output)
}
