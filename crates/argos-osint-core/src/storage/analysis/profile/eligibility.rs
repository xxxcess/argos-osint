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

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct ColumnFacts {
    column: ProfileColumn,
    counts: BTreeMap<u64, u64>,
    distinct_overflow: bool,
    weeks: BTreeSet<i64>,
    integer_values: u64,
}

impl ColumnFacts {
    pub(super) fn new(name: String) -> Self {
        Self {
            column: ProfileColumn::new(name),
            counts: BTreeMap::new(),
            distinct_overflow: false,
            weeks: BTreeSet::new(),
            integer_values: 0,
        }
    }

    fn observe(&mut self, value: Option<&str>) {
        let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
            self.column.missing += 1;
            return;
        };
        self.column.numeric += u64::from(analysis::numeric(value).is_some());
        self.integer_values += u64::from(value.parse::<i64>().is_ok());
        if let Some(time) = analysis::date_time(value) {
            self.column.temporal += 1;
            if self.weeks.len() < MAX_TRACKED_VALUES {
                self.weeks
                    .insert((time + 3 * DAY_MICROS).div_euclid(7 * DAY_MICROS));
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
    }

    pub(super) fn view(&self) -> ProfileColumn {
        self.column.clone()
    }

    fn groups(&self) -> usize {
        self.counts.values().filter(|&&count| count >= 2).count()
    }

    fn eligible_group(&self, rows: u64) -> bool {
        !self.distinct_overflow
            && self.groups() >= 2
            && covers(rows - self.column.missing, rows)
            && self.column.numeric < rows.saturating_sub(self.column.missing)
    }

    fn comparable_block(&self) -> bool {
        self.counts.values().any(|&count| (2..=24).contains(&count))
    }

    fn named_order(&self) -> bool {
        self.column
            .name
            .split(|character: char| !character.is_ascii_alphanumeric())
            .any(|word| {
                ["turn", "sequence", "step"]
                    .iter()
                    .any(|key| word.eq_ignore_ascii_case(key))
            })
    }

    fn identifier_or_label(&self) -> bool {
        self.column
            .name
            .split(|character: char| !character.is_ascii_alphanumeric())
            .any(|word| {
                [
                    "id", "key", "uuid", "code", "outcome", "target", "label", "status",
                ]
                .iter()
                .any(|key| word.eq_ignore_ascii_case(key))
            })
    }
}

pub(super) fn observe(columns: &mut [ColumnFacts], row: &AnalysisRow) {
    for (column, value) in columns.iter_mut().zip(&row.values) {
        column.observe(value.as_deref());
    }
}

/// Enough populated values to recommend a role across the input.
fn covers(valid: u64, rows: u64) -> bool {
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
        } else if lens == Lens::Oracle {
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

    let mut result = Vec::with_capacity(Lens::ALL.len());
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
        let complete = products(&key, &columns, 48, 3_000, true);
        assert_eq!(complete.len(), 7);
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
    }
}
