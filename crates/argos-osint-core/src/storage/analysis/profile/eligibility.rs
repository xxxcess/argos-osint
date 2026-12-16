//! Bounded profiling and deterministic product eligibility on stored records.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use fleetworks_contracts::analysis::tentative_products;
use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetProduct;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ProductStatus;
use fleetworks_contracts::analysis::ProfileColumn;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;

use crate::analysis;

const MAX_TRACKED_VALUES: usize = 128;
const DAY_MICROS: i64 = 86_400_000_000;

/// Exact high-cardinality group recount bound to a pinned dataset revision.
/// Stores only aggregate cardinality counts; never retains raw cell values.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct HighCardinalityRecount {
    pub(super) revision: String,
    pub(super) rows_scanned: u64,
    pub(super) distinct_values: u64,
    pub(super) recurring_groups: usize,
    pub(super) largest_group: u64,
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct ColumnFacts {
    pub(super) column: ProfileColumn,
    counts: BTreeMap<u64, u64>,
    pub(super) distinct_overflow: bool,
    pub(super) weeks: BTreeSet<i64>,
    // None indicates a legacy checkpoint with incomplete week counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) recent_weeks: Option<BTreeMap<i64, u64>>,
    pub(super) integer_values: u64,
    #[serde(default)]
    pub(super) value_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) high_cardinality_recount: Option<HighCardinalityRecount>,
}

pub(super) struct ObservedCell {
    pub(super) numeric: bool,
    pub(super) integer: bool,
    pub(super) temporal: bool,
    pub(super) fingerprint: u32,
}

impl ColumnFacts {
    pub(super) fn new(name: String) -> Self {
        Self {
            column: ProfileColumn::new(name),
            counts: BTreeMap::new(),
            distinct_overflow: false,
            weeks: BTreeSet::new(),
            recent_weeks: Some(BTreeMap::new()),
            integer_values: 0,
            value_bytes: 0,
            high_cardinality_recount: None,
        }
    }

    pub(super) fn observe(&mut self, value: Option<&str>) -> Option<ObservedCell> {
        let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
            self.column.missing += 1;
            return None;
        };
        self.value_bytes = self.value_bytes.saturating_add(value.len() as u64);
        let numeric = analysis::numeric(value).is_some();
        let integer = value.parse::<i64>().is_ok();
        let time = analysis::date_time(value);
        self.column.numeric += u64::from(numeric);
        self.integer_values += u64::from(integer);
        if let Some(time) = time {
            self.column.temporal += 1;
            let week = (time + 3 * DAY_MICROS).div_euclid(7 * DAY_MICROS);
            if let Some(recent_weeks) = &mut self.recent_weeks {
                *recent_weeks.entry(week).or_default() += 1;
                if recent_weeks.len() > 2 {
                    recent_weeks.pop_first();
                }
            }
            if self.weeks.len() < MAX_TRACKED_VALUES {
                self.weeks.insert(week);
            }
        }

        // The sketch saves frequencies, never raw cell values. Overflow is
        // explicit so an exact low-cardinality grouping cannot be inferred.
        let digest = Sha256::digest(value.as_bytes());
        let mut first = [0; 8];
        first.copy_from_slice(&digest[..8]);
        let fingerprint = u64::from_be_bytes(first);
        if let Some(count) = self.counts.get_mut(&fingerprint) {
            *count += 1;
        } else if self.counts.len() < MAX_TRACKED_VALUES {
            self.counts.insert(fingerprint, 1);
        } else {
            self.distinct_overflow = true;
        }
        self.column.distinct_at_least =
            self.counts.len() as u64 + u64::from(self.distinct_overflow);
        Some(ObservedCell {
            numeric,
            integer,
            temporal: time.is_some(),
            fingerprint: (fingerprint >> 32) as u32,
        })
    }

    pub(super) fn view(&self) -> ProfileColumn {
        self.column.clone()
    }

    pub(super) fn groups(&self) -> usize {
        self.counts.values().filter(|&&count| count >= 2).count()
    }

    pub(super) fn eligible_group(&self, rows: u64) -> bool {
        !self.distinct_overflow
            && self.column.temporal == 0
            && self.groups() >= 2
            && covers(rows - self.column.missing, rows)
            && self.column.numeric < rows.saturating_sub(self.column.missing)
    }

    /// Perform an exact high-cardinality group recount against a pinned revision.
    #[allow(dead_code)]
    pub(super) fn recount_high_cardinality_groups<'a>(
        &mut self,
        pinned_revision: &str,
        column_index: usize,
        rows: impl IntoIterator<Item = &'a AnalysisRow>,
    ) -> HighCardinalityRecount {
        let mut exact = BTreeMap::<u64, u64>::new();
        let mut rows_scanned = 0_u64;
        for row in rows {
            rows_scanned += 1;
            let Some(value) = row
                .values
                .get(column_index)
                .and_then(|cell| cell.as_deref())
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                continue;
            };
            let digest = Sha256::digest(value.as_bytes());
            let mut first = [0; 8];
            first.copy_from_slice(&digest[..8]);
            let fingerprint = u64::from_be_bytes(first);
            *exact.entry(fingerprint).or_default() += 1;
        }
        let distinct_values = exact.len() as u64;
        let recurring_groups = exact.values().filter(|&&count| count >= 2).count();
        let largest_group = exact.values().copied().max().unwrap_or(0);
        self.column.distinct_at_least = self.column.distinct_at_least.max(distinct_values);
        let recount = HighCardinalityRecount {
            revision: pinned_revision.to_owned(),
            rows_scanned,
            distinct_values,
            recurring_groups,
            largest_group,
        };
        self.high_cardinality_recount = Some(recount.clone());
        recount
    }

    /// Return the recount only if it matches the exact pinned revision and row count.
    #[must_use]
    pub(super) fn verified_recount(
        &self,
        pinned_revision: &str,
        expected_rows: u64,
    ) -> Option<&HighCardinalityRecount> {
        self.high_cardinality_recount.as_ref().filter(|recount| {
            recount.revision == pinned_revision && recount.rows_scanned == expected_rows
        })
    }

    /// Recurring group count using the pinned-revision recount when the bounded sketch overflowed.
    #[must_use]
    pub(super) fn recurring_groups_for_revision(&self, pinned_revision: &str, rows: u64) -> usize {
        if self.distinct_overflow {
            self.verified_recount(pinned_revision, rows)
                .map_or(0, |recount| recount.recurring_groups)
        } else {
            self.groups()
        }
    }

    /// Group eligibility supporting high-cardinality recounts pinned to the active revision.
    #[must_use]
    pub(super) fn eligible_group_on_revision(&self, pinned_revision: &str, rows: u64) -> bool {
        if !self.distinct_overflow {
            return self.eligible_group(rows);
        }
        self.column.temporal == 0
            && self.recurring_groups_for_revision(pinned_revision, rows) >= 2
            && covers(rows - self.column.missing, rows)
            && self.column.numeric < rows.saturating_sub(self.column.missing)
    }

    pub(super) fn comparable_block(&self) -> bool {
        self.counts.values().any(|&count| (2..=24).contains(&count))
    }

    pub(super) fn policy_signals(&self, rows: u64) -> [f32; 7] {
        let repeated = self
            .counts
            .values()
            .filter(|&&count| (2..=24).contains(&count))
            .sum();
        let largest = self.counts.values().copied().max().unwrap_or(0);
        let mut signals = [
            rows.saturating_sub(self.column.missing),
            self.column.numeric,
            self.column.temporal,
            self.column.distinct_at_least,
            repeated,
            largest,
            0,
        ]
        .map(|count| count as f32 / rows.max(1) as f32);
        signals[6] = f32::from(u8::from(self.dated_comparison(rows)));
        signals
    }

    pub(super) fn dated_comparison(&self, rows: u64) -> bool {
        if !covers(self.column.temporal, rows) {
            return false;
        }
        if let Some(recent_weeks) = &self.recent_weeks {
            let mut latest = recent_weeks.keys().rev();
            return latest
                .next()
                .zip(latest.next())
                .is_some_and(|(later, earlier)| later.checked_sub(*earlier) == Some(1));
        }
        // Older profiles saved only the distinct-week sketch.
        let mut recent = self.weeks.iter().rev().copied();
        if self.weeks.len() < MAX_TRACKED_VALUES {
            return recent
                .next()
                .zip(recent.next())
                .is_some_and(|(later, earlier)| later - earlier == 1);
        }
        // A capped checkpoint can establish adjacency among the observed weeks.
        // The build checks the latest two weeks and their eligible cohorts.
        self.weeks
            .iter()
            .zip(self.weeks.iter().skip(1))
            .any(|(earlier, later)| later - earlier == 1)
    }

    pub(super) fn named(&self, keys: &[&str]) -> bool {
        self.column
            .name
            .split(|character: char| !character.is_ascii_alphanumeric())
            .any(|word| keys.iter().any(|key| word.eq_ignore_ascii_case(key)))
    }

    pub(super) fn named_order(&self) -> bool {
        self.named(&["turn", "sequence", "step"])
    }

    pub(super) fn identifier_or_label(&self) -> bool {
        self.named(&[
            "id", "key", "uuid", "code", "outcome", "target", "label", "status",
        ])
    }

    fn entity_identifier(&self) -> bool {
        self.named(&["id", "identifier", "key", "uuid", "code", "email"])
    }

    pub(super) fn binary_target(&self) -> bool {
        !self.distinct_overflow
            && self.counts.len() == 2
            && self.counts.values().all(|&count| count >= 6)
    }
}

#[cfg(test)]
pub(super) fn observe(columns: &mut [ColumnFacts], row: &AnalysisRow) {
    for (column, value) in columns.iter_mut().zip(&row.values) {
        let _ = column.observe(value.as_deref());
    }
}

/// Enough populated values to recommend a role across the input.
pub(super) fn covers(valid: u64, rows: u64) -> bool {
    rows != 0 && valid >= rows - rows / 5
}

fn select<'a>(
    columns: &'a [ColumnFacts],
    named: Option<&str>,
    qualifies: impl Fn(&ColumnFacts) -> bool,
) -> Option<&'a ColumnFacts> {
    let mut eligible = columns.iter().filter(|column| qualifies(column));
    if let Some(name) = named {
        if let Some(column) = eligible.clone().find(|column| column.column.name == name) {
            return Some(column);
        }
    }
    eligible.next()
}

pub(super) fn products(
    source: &DatasetKey,
    columns: &[ColumnFacts],
    rows: u64,
    stored_value_bytes: u64,
    complete: bool,
) -> Vec<DatasetProduct> {
    let names: Vec<_> = columns
        .iter()
        .map(|facts| facts.column.name.clone())
        .collect();
    let tentative = tentative_products(&names);
    let hint = |lens| tentative.iter().find(|product| product.lens == lens);
    let measure_hint = hint(Lens::Pulse)
        .or_else(|| hint(Lens::Ensemble))
        .and_then(|product| product.measure_field.as_deref());
    let measure = select(columns, measure_hint, |column| {
        covers(column.column.numeric, rows)
            && column.column.distinct_at_least >= 2
            && !column.named_order()
            && !column.identifier_or_label()
    });
    let order = select(
        columns,
        hint(Lens::Pulse).and_then(|product| product.order_field.as_deref()),
        |column| {
            column.column.distinct_at_least >= 2
                && (covers(column.column.temporal, rows)
                    || (column.named_order() && covers(column.integer_values, rows)))
        },
    );
    let group = select(
        columns,
        hint(Lens::Ensemble).and_then(|product| product.group_field.as_deref()),
        |column| column.eligible_group(rows),
    );
    let comparable = select(
        columns,
        hint(Lens::Resolve).and_then(|product| product.fields.first().map(String::as_str)),
        |column| {
            column.comparable_block()
                && column.column.distinct_at_least >= 2
                && column.column.numeric < rows.saturating_sub(column.column.missing)
                && column.column.temporal == 0
        },
    );
    let linked = select(
        columns,
        hint(Lens::Nexus).and_then(|product| product.fields.first().map(String::as_str)),
        |column| {
            column.groups() >= 1
                && column.column.distinct_at_least >= 2
                && column.column.numeric < rows.saturating_sub(column.column.missing)
                && column.column.temporal == 0
        },
    );

    let missing = columns
        .iter()
        .map(|column| column.column.missing)
        .sum::<u64>();
    let exceeds_bounded_analysis = rows > analysis::MAX_ANALYSIS_ROWS as u64
        || stored_value_bytes > analysis::MAX_ANALYSIS_BYTES as u64;
    let has_outcome = rows >= 40
        && !matches!(
            source,
            DatasetKey::Bbk {
                session_id: Some(_)
            }
        )
        && columns.iter().any(|column| {
            let populated = rows - column.column.missing;
            populated >= 40
                && column.column.distinct_at_least >= 2
                && (column.column.numeric == populated
                    || (!column.distinct_overflow
                        && column.counts.len() == 2
                        && column.counts.values().all(|&count| count >= 6)))
        });
    let recommendation = if order.is_some() && rows >= 5 {
        Lens::Pulse
    } else if group.is_some() && measure.is_some() {
        Lens::Ensemble
    } else if missing > 0 {
        Lens::Sentinel
    } else {
        Lens::Spectrum
    };

    let make = |lens: Lens, supported: bool, reason: String, unavailable: &str| {
        let status = if !complete {
            ProductStatus::Checking
        } else if !supported {
            ProductStatus::Unsupported
        } else if matches!(lens, Lens::Oracle | Lens::ModelReadiness) {
            ProductStatus::NeedsInput
        } else if lens == recommendation {
            ProductStatus::Recommended
        } else {
            ProductStatus::Available
        };
        let reason = if complete && !supported {
            unavailable.to_owned()
        } else {
            reason
        };
        DatasetProduct::new(lens, status, reason)
    };

    let mut result = Vec::with_capacity(Lens::ALL.len() + Lens::COMBINED.len());
    result.push(make(
        Lens::Spectrum,
        rows > 0,
        format!("{} columns across {rows} profiled records", columns.len()),
        "A dataset profile needs stored records.",
    ));
    result.push(make(
        Lens::Sentinel,
        rows > 0,
        if complete && missing == 0 {
            "Column checks complete".to_owned()
        } else {
            format!("{missing} blank cells in the profiled records")
        },
        "Data quality checks need stored records.",
    ));
    let mut trend = make(
        Lens::Pulse,
        order.is_some(),
        order.map_or_else(
            || "Checking for dates and ordered values".to_owned(),
            |column| {
                if column.weeks.is_empty() {
                    format!("{} ordered values observed", column.integer_values)
                } else if column.weeks.len() == MAX_TRACKED_VALUES {
                    format!("At least {MAX_TRACKED_VALUES} weeks with dated records")
                } else {
                    format!("{} weeks with dated records", column.weeks.len())
                }
            },
        ),
        "A trend brief needs a usable date or ordered field.",
    );
    trend.order_field = order.map(|column| column.column.name.clone());
    trend.measure_field = measure
        .filter(|measure| trend.order_field.as_ref() != Some(&measure.column.name))
        .map(|column| column.column.name.clone());
    result.push(trend);

    let mut comparison = make(
        Lens::Ensemble,
        group.is_some() && measure.is_some(),
        group.map_or_else(
            || "Checking group sizes and numeric coverage".to_owned(),
            |column| format!("{} groups with two or more records", column.groups()),
        ),
        "A comparison needs a group field and a usable numeric measure.",
    );
    comparison.group_field = group.map(|column| column.column.name.clone());
    comparison.measure_field = measure.map(|column| column.column.name.clone());
    if comparison
        .group_field
        .as_deref()
        .is_some_and(|field| field.eq_ignore_ascii_case("carrier"))
    {
        comparison.title = "Carrier comparison".to_owned();
    }
    result.push(comparison);

    for (lens, attribute, unqualified) in [
        (
            Lens::Resolve,
            comparable,
            "Match review needs shared comparable values.",
        ),
        (
            Lens::Nexus,
            linked,
            "A relationship map needs shared comparable values.",
        ),
    ] {
        let mut product = make(
            lens,
            attribute.is_some(),
            attribute.map_or_else(
                || "Checking for shared values".to_owned(),
                |column| {
                    let scope = if complete && exceeds_bounded_analysis {
                        " · Bounded preview"
                    } else {
                        ""
                    };
                    format!("Shared values observed in {}{scope}", column.column.name)
                },
            ),
            unqualified,
        );
        if let Some(column) = attribute {
            product.fields.push(column.column.name.clone());
        }
        result.push(product);
    }
    result.push(make(
        Lens::Oracle,
        has_outcome && !exceeds_bounded_analysis,
        if complete {
            "Confirm an outcome field before evaluation.".to_owned()
        } else {
            "Checking for usable outcome values".to_owned()
        },
        if exceeds_bounded_analysis {
            "Outcome assessment requires a source within 4,096 rows and 16 MiB."
        } else {
            "Outcome assessment needs enough labeled records to evaluate a holdout."
        },
    ));

    let change_order = select(
        columns,
        hint(Lens::ChangeInvestigation).and_then(|product| product.order_field.as_deref()),
        |column| column.dated_comparison(rows),
    );
    let change_group = select(
        columns,
        hint(Lens::Ensemble).and_then(|product| product.group_field.as_deref()),
        |column| {
            column.eligible_group(rows)
                && measure.is_none_or(|measure| measure.column.name != column.column.name)
                && change_order.is_none_or(|order| order.column.name != column.column.name)
        },
    );
    let change_roles = change_order.zip(change_group).zip(measure);
    let mut change = make(
        Lens::ChangeInvestigation,
        change_roles.is_some(),
        change_roles.map_or_else(
            || "Checking dated weeks, groups and a numeric measure".to_owned(),
            |((order, group), measure)| {
                format!(
                    "Adjacent UTC weeks in {}. Compare {} by {} and check shared coverage on build.",
                    order.column.name, measure.column.name, group.column.name
                )
            },
        ),
        "A change investigation needs adjacent dated weeks, a group field and a separate numeric measure.",
    );
    if let Some(((order, group), measure)) = change_roles {
        change.order_field = Some(order.column.name.clone());
        change.group_field = Some(group.column.name.clone());
        change.measure_field = Some(measure.column.name.clone());
    }
    result.push(change);

    let shared_attribute = |column: &ColumnFacts| {
        column.comparable_block()
            && column.column.distinct_at_least >= 2
            && column.column.temporal == 0
            && !column.named(&["outcome", "target", "label", "status"])
            && (column.entity_identifier()
                || column.column.numeric < rows.saturating_sub(column.column.missing))
    };
    let entity = select(
        columns,
        hint(Lens::EntityLinkReview).and_then(|product| product.fields.first().map(String::as_str)),
        |column| column.entity_identifier() && shared_attribute(column),
    )
    .or_else(|| select(columns, None, shared_attribute));
    let mut link_review = make(
        Lens::EntityLinkReview,
        entity.is_some(),
        entity.map_or_else(
            || "Checking for shared comparable attributes".to_owned(),
            |column| {
                let scope = if complete && exceeds_bounded_analysis {
                    " · Bounded source preview"
                } else {
                    ""
                };
                format!("Shared values in {}{scope}", column.column.name)
            },
        ),
        "Entity link review needs an attribute shared by 2 to 24 rows.",
    );
    if let Some(primary) = entity {
        link_review.fields.push(primary.column.name.clone());
        link_review.fields.extend(
            columns
                .iter()
                .filter(|column| column.column.name != primary.column.name)
                .filter(|column| shared_attribute(column))
                .take(3)
                .map(|column| column.column.name.clone()),
        );
        if matches!(
            source,
            DatasetKey::Bbk {
                session_id: Some(_)
            }
        ) {
            for field in ["unit", "turn"] {
                if names.iter().any(|name| name == field)
                    && !link_review.fields.iter().any(|name| name == field)
                {
                    link_review.fields.push(field.to_owned());
                }
            }
        }
    }
    result.push(link_review);

    let split_order = select(
        columns,
        hint(Lens::Pulse).and_then(|product| product.order_field.as_deref()),
        |column| {
            column.column.distinct_at_least >= 3
                && (covers(column.column.temporal, rows)
                    || (column.named_order() && covers(column.integer_values, rows)))
        },
    );
    let split_group = if split_order.is_none() {
        select(columns, None, |column| {
            column.entity_identifier()
                && column.column.temporal == 0
                && column.column.distinct_at_least >= 6
                && column.groups() >= 2
                && covers(rows - column.column.missing, rows)
        })
    } else {
        None
    };
    let mut readiness = make(
        Lens::ModelReadiness,
        rows > 0 && !exceeds_bounded_analysis,
        if !complete {
            "Checking coverage and possible holdout fields".to_owned()
        } else if let Some(order) = split_order {
            format!(
                "Choose a target. An ordered holdout can use {}.",
                order.column.name
            )
        } else if let Some(group) = split_group {
            format!(
                "Choose a target. An entity split can use {}.",
                group.column.name
            )
        } else {
            "Choose a target to review its coverage and holdout requirements.".to_owned()
        },
        if exceeds_bounded_analysis {
            "Model readiness requires a source within 4,096 rows and 16 MiB."
        } else {
            "Model readiness needs stored records."
        },
    );
    readiness.order_field = split_order.map(|column| column.column.name.clone());
    readiness.group_field = split_group.map(|column| column.column.name.clone());
    result.push(readiness);

    if !complete {
        result.retain(|product| match product.lens {
            Lens::Spectrum | Lens::Sentinel => true,
            Lens::Pulse => order.is_some() || hint(Lens::Pulse).is_some(),
            Lens::Ensemble => {
                (group.is_some() && measure.is_some()) || hint(Lens::Ensemble).is_some()
            }
            Lens::Resolve => comparable.is_some() || hint(product.lens).is_some(),
            Lens::Nexus => linked.is_some() || hint(product.lens).is_some(),
            Lens::Oracle => has_outcome,
            Lens::ChangeInvestigation => change_roles.is_some() || hint(product.lens).is_some(),
            Lens::EntityLinkReview => entity.is_some() || hint(product.lens).is_some(),
            Lens::ModelReadiness => rows > 0 || hint(product.lens).is_some(),
            _ => false,
        });
    }
    result.sort_by_key(|product| match product.status {
        ProductStatus::Recommended => 0,
        ProductStatus::Checking | ProductStatus::Available => 1,
        ProductStatus::NeedsInput => 2,
        _ => 3,
    });
    result
}

#[cfg(test)]
mod tests {
    use chrono::Days;
    use chrono::NaiveDate;
    use fleetworks_contracts::analysis::AnalysisScope;
    use fleetworks_contracts::analysis::DatasetRef;

    use super::super::recommendation;
    use super::super::Checkpoint;
    use super::*;

    #[test]
    fn dated_stored_data_promotes_trends_and_requires_an_outcome_choice() {
        let names = ["carrier", "event_time", "delivery_minutes", "final_status"];
        let mut columns: Vec<_> = names.map(|name| ColumnFacts::new(name.to_owned())).into();
        for index in 0..48 {
            let row = AnalysisRow::new(
                index.to_string(),
                vec![
                    Some(format!("carrier-{}", index % 4)),
                    Some(format!("2026-11-{:02}", index % 24 + 1)),
                    Some(format!("{}", index % 20 + 20)),
                    Some(format!("status-{}", index % 2)),
                ],
            );
            observe(&mut columns, &row);
        }
        let key = DatasetKey::Csv {
            id: "test".to_owned(),
        };
        let partial = products(&key, &columns, 48, 3_000, false);
        assert!(partial
            .iter()
            .all(|product| product.status == ProductStatus::Checking));
        assert!(partial
            .iter()
            .any(|product| product.lens == Lens::ChangeInvestigation));
        let complete = products(&key, &columns, 48, 3_000, true);
        assert_eq!(complete.len(), Lens::ALL.len() + Lens::COMBINED.len());
        assert_eq!(complete[0].lens, Lens::Pulse);
        assert_eq!(complete[0].status, ProductStatus::Recommended);
        assert_eq!(complete[0].order_field.as_deref(), Some("event_time"));
        assert_eq!(
            complete[0].measure_field.as_deref(),
            Some("delivery_minutes")
        );
        let compare = complete
            .iter()
            .find(|product| product.lens == Lens::Ensemble)
            .unwrap();
        assert_eq!(compare.group_field.as_deref(), Some("carrier"));
        assert_eq!(compare.status, ProductStatus::Available);
        let oracle = complete
            .iter()
            .find(|product| product.lens == Lens::Oracle)
            .unwrap();
        assert_eq!(oracle.status, ProductStatus::NeedsInput);
        assert!(oracle.measure_field.is_none());

        let change = complete
            .iter()
            .find(|product| product.lens == Lens::ChangeInvestigation)
            .unwrap();
        assert_eq!(change.status, ProductStatus::Available);
        assert_eq!(change.order_field.as_deref(), Some("event_time"));
        assert_eq!(change.group_field.as_deref(), Some("carrier"));
        assert_eq!(change.measure_field.as_deref(), Some("delivery_minutes"));

        let readiness = complete
            .iter()
            .find(|product| product.lens == Lens::ModelReadiness)
            .unwrap();
        assert_eq!(readiness.status, ProductStatus::NeedsInput);
        assert_eq!(readiness.order_field.as_deref(), Some("event_time"));
        assert!(readiness.group_field.is_none());
        assert!(readiness.measure_field.is_none());
    }

    #[test]
    fn latest_gap_blocks_change_and_large_source_reports_bounded_products() {
        let names = ["carrier", "event_time", "delivery_minutes", "asset_id"];
        let mut columns: Vec<_> = names.map(|name| ColumnFacts::new(name.to_owned())).into();
        for (week, date) in ["2026-11-02", "2026-11-09", "2026-11-23"]
            .into_iter()
            .enumerate()
        {
            for index in 0..12 {
                let row = AnalysisRow::new(
                    format!("row-{week}-{index}"),
                    vec![
                        Some(format!("carrier-{}", index % 2)),
                        Some(date.to_owned()),
                        Some(format!("{}", index + 20)),
                        Some(format!("{}", index % 6)),
                    ],
                );
                observe(&mut columns, &row);
            }
        }
        let key = DatasetKey::Csv {
            id: "test".to_owned(),
        };
        let complete = products(
            &key,
            &columns,
            36,
            analysis::MAX_ANALYSIS_BYTES as u64 + 1,
            true,
        );
        let product = |lens| {
            complete
                .iter()
                .find(|product| product.lens == lens)
                .unwrap()
        };
        assert_eq!(product(Lens::Pulse).status, ProductStatus::Recommended);
        assert_eq!(
            product(Lens::ChangeInvestigation).status,
            ProductStatus::Unsupported
        );
        assert_eq!(
            product(Lens::ModelReadiness).status,
            ProductStatus::Unsupported
        );
        let links = product(Lens::EntityLinkReview);
        assert_eq!(links.status, ProductStatus::Available);
        assert_eq!(links.fields.first().map(String::as_str), Some("asset_id"));
        assert!(links.reason.contains("Bounded source preview"));
    }

    #[test]
    fn latest_week_gap_excludes_a_date_even_when_the_older_sketch_is_full() {
        let key = DatasetKey::Csv {
            id: "dated-alternatives".to_owned(),
        };
        let fields = ["bad_date", "good_date", "carrier", "delivery_minutes"];
        let count = 280;
        let mut dataset = DatasetRef::new(
            key.clone(),
            "Delivery records".to_owned(),
            "revision".to_owned(),
            fields.into_iter().map(str::to_owned).collect(),
        );
        dataset.row_count = Some(count);
        let scope = AnalysisScope::new(key, dataset.revision.clone());
        let mut profile = Checkpoint::new(scope, &dataset, "profile".to_owned());
        let start = NaiveDate::from_ymd_opt(2020, 1, 6).unwrap();
        let date = |week| Some((start + Days::new(week * 7)).to_string());
        for i in 0..count {
            let (bad, good) = if i < 270 {
                (i, i)
            } else {
                (
                    if i < 275 { 270 } else { 272 },
                    if i < 273 { 271 } else { 272 },
                )
            };
            let row = AnalysisRow::new(
                i.to_string(),
                vec![
                    date(bad),
                    date(good),
                    Some(format!("carrier-{}", i % 2)),
                    Some((20 + i % 13).to_string()),
                ],
            );
            profile.joint_sample.observe(&mut profile.columns, &row);
        }
        profile.rows_profiled = count;
        assert_eq!(profile.columns[0].weeks.len(), MAX_TRACKED_VALUES);
        assert!(!profile.columns[0].dated_comparison(count));
        assert!(profile.columns[1].dated_comparison(count));
        let change = recommendation::profile_products(&profile, true)
            .into_iter()
            .find(|product| product.lens == Lens::ChangeInvestigation)
            .unwrap();
        assert_eq!(change.status, ProductStatus::Available);
        assert_eq!(change.order_field.as_deref(), Some("good_date"));
        let config = recommendation::combined_configs(&profile)
            .find(|config| config.lens == Lens::ChangeInvestigation)
            .unwrap();
        let plan = recommendation::plan(&profile, config).unwrap().unwrap();
        assert!(recommendation::sampled_observation(&profile, &plan).is_some());
        profile.columns[1].recent_weeks = None;
        assert!(recommendation::sampled_observation(&profile, &plan).is_none());
    }

    #[test]
    fn resumed_legacy_profiles_keep_incomplete_week_counts_unknown() {
        let mut column = ColumnFacts::new("date".to_owned());
        let _ = column.observe(Some("2026-08-31"));
        let _ = column.observe(Some("2026-09-14"));
        let mut saved = serde_json::to_value(column).unwrap();
        let current: ColumnFacts = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(current.recent_weeks.as_ref().unwrap().len(), 2);
        let week_map = saved
            .as_object_mut()
            .unwrap()
            .remove("recent_weeks")
            .unwrap();
        assert!(week_map.is_object());
        let mut legacy: ColumnFacts = serde_json::from_value(saved).unwrap();
        let _ = legacy.observe(Some("2026-08-17"));
        let _ = legacy.observe(Some("2026-08-24"));
        let encoded = serde_json::to_value(legacy).unwrap();
        assert!(encoded.get("recent_weeks").is_none());
        let mut reopened: ColumnFacts = serde_json::from_value(encoded).unwrap();
        assert!(reopened.recent_weeks.is_none());
        assert_eq!(reopened.weeks.len(), 4);
        assert!(!reopened.dated_comparison(4));
        let _ = reopened.observe(Some("2026-09-07"));
        assert!(reopened.dated_comparison(5));
    }

    #[test]
    fn high_cardinality_group_recount_requires_matching_pinned_revision() {
        let mut column = ColumnFacts::new("site".to_owned());
        let rows: Vec<_> = (0..400)
            .map(|index| {
                AnalysisRow::new(
                    index.to_string(),
                    vec![Some(format!("site-{:03}", index % 160))],
                )
            })
            .collect();
        for row in &rows {
            let _ = column.observe(row.values[0].as_deref());
        }
        assert!(column.distinct_overflow);
        assert!(!column.eligible_group(400));
        assert!(!column.eligible_group_on_revision("rev-1", 400));

        let recount = column.recount_high_cardinality_groups("rev-1", 0, &rows);
        assert_eq!(recount.distinct_values, 160);
        assert_eq!(recount.recurring_groups, 160);
        assert_eq!(recount.rows_scanned, 400);
        assert_eq!(column.column.distinct_at_least, 160);
        assert!(column.eligible_group_on_revision("rev-1", 400));
        assert_eq!(column.recurring_groups_for_revision("rev-1", 400), 160);

        // Stale revision or mismatched row count must be rejected.
        assert!(!column.eligible_group_on_revision("rev-2", 400));
        assert!(!column.eligible_group_on_revision("rev-1", 401));
        assert_eq!(column.recurring_groups_for_revision("rev-2", 400), 0);
    }

    #[test]
    fn sixteen_mib_boundary_transitions_bounded_products_at_exact_limit() {
        let names = ["carrier", "event_time", "delivery_minutes", "final_status"];
        let mut columns: Vec<_> = names.map(|name| ColumnFacts::new(name.to_owned())).into();
        for index in 0..48 {
            let row = AnalysisRow::new(
                index.to_string(),
                vec![
                    Some(format!("carrier-{}", index % 4)),
                    Some(format!("2026-11-{:02}", index % 24 + 1)),
                    Some(format!("{}", index % 20 + 20)),
                    Some(format!("status-{}", index % 2)),
                ],
            );
            observe(&mut columns, &row);
        }
        let key = DatasetKey::Csv {
            id: "boundary-16mib".to_owned(),
        };
        let at_limit = products(
            &key,
            &columns,
            48,
            analysis::MAX_ANALYSIS_BYTES as u64,
            true,
        );
        let over_limit = products(
            &key,
            &columns,
            48,
            analysis::MAX_ANALYSIS_BYTES as u64 + 1,
            true,
        );
        let status_for = |list: &[DatasetProduct], lens: Lens| {
            list.iter().find(|p| p.lens == lens).unwrap().status
        };
        assert_eq!(
            status_for(&at_limit, Lens::Oracle),
            ProductStatus::NeedsInput
        );
        assert_eq!(
            status_for(&at_limit, Lens::ModelReadiness),
            ProductStatus::NeedsInput
        );
        assert_eq!(
            status_for(&over_limit, Lens::Oracle),
            ProductStatus::Unsupported
        );
        assert_eq!(
            status_for(&over_limit, Lens::ModelReadiness),
            ProductStatus::Unsupported
        );
    }
}
