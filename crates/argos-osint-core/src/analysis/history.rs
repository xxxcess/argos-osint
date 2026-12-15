use std::collections::BTreeMap;

use chrono::DateTime;
use chrono::NaiveDate;
use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::Verification;

use super::cell;
use super::number;
use super::numeric;
use super::preview;
use super::stream;
use super::table;
use super::Source;
use super::EVIDENCE_LIMIT;
use super::TABLE_LIMIT;

const MAX_SERIES: usize = 128;

pub(crate) fn date_time(value: &str) -> Option<i64> {
    if let Ok(parsed) = DateTime::parse_from_rfc3339(value) {
        return Some(parsed.timestamp_micros());
    }
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .ok()?
        .and_hms_opt(0, 0, 0)
        .map(|date| date.and_utc().timestamp_micros())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum Order {
    Time(i64),
    Integer(i64),
}

impl Order {
    pub(super) fn parse(value: &str) -> Option<Self> {
        date_time(value)
            .map(Self::Time)
            .or_else(|| value.parse().ok().map(Self::Integer))
    }

    fn step(self, prior: Self) -> Option<i64> {
        match (self, prior) {
            (Self::Time(current), Self::Time(prior))
            | (Self::Integer(current), Self::Integer(prior)) => current.checked_sub(prior),
            _ => None,
        }
    }
}

struct Observation<'a> {
    row: &'a AnalysisRow,
    order: Order,
    raw_order: &'a str,
    value: Option<f64>,
}

pub(super) fn sequence(source: &Source<'_>, analyze: bool) -> Result<Vec<Finding>, &'static str> {
    let order_field = source.field(source.scope.order_field.as_deref()).ok_or("Select a date, timestamp or meaningful integer order field. Source row order does not establish a timeline.")?;
    let measure = source
        .field(source.scope.target_field.as_deref())
        .filter(|&field| field != order_field);
    let group_field = source.field(source.scope.group_field.as_deref());
    if let DatasetKey::Bbk { session_id: None } = &source.dataset.key {
        return Err("Open a single BBK session from Data to analyze its timeline.");
    }
    let mut series = BTreeMap::<&str, Vec<Observation<'_>>>::new();
    let mut rejected = 0;
    let mut previous_kind = None;
    for row in source.rows {
        let group = match group_field {
            Some(field) => cell(row, field),
            None => Some("All selected rows"),
        };
        let Some((group, raw_order, order)) = group
            .zip(cell(row, order_field))
            .and_then(|(group, raw)| Order::parse(raw).map(|order| (group, raw, order)))
        else {
            rejected += 1;
            continue;
        };
        let kind = std::mem::discriminant(&order);
        if previous_kind.is_some_and(|previous| previous != kind) {
            return Err("The order field mixes timestamps and integers. Choose a consistently ordered column.");
        }
        previous_kind = Some(kind);
        if series.len() == MAX_SERIES && !series.contains_key(group) {
            return Err(
                "The group field yields more than 128 ordered series. Choose a coarser grouping.",
            );
        }
        let value = measure.and_then(|field| cell(row, field)).and_then(numeric);
        series.entry(group).or_default().push(Observation {
            row,
            order,
            raw_order,
            value,
        });
    }
    if series.is_empty() {
        return Err("The selected field has no usable ISO dates, RFC 3339 timestamps or integer sequence values.");
    }
    for records in series.values_mut() {
        records.sort_by_key(|observation| observation.order);
    }
    let mut evidence = Vec::new();
    let mut repeats = 0;
    for records in series.values() {
        repeats += records
            .windows(2)
            .filter(|pair| pair[0].order == pair[1].order)
            .count();
    }
    let data = series
        .iter()
        .take(TABLE_LIMIT)
        .map(|(group, records)| {
            let first = &records[0];
            let last = &records[records.len() - 1];
            if evidence.len() < EVIDENCE_LIMIT - 1 {
                evidence.push(first.row.id.clone());
                if first.row.id != last.row.id {
                    evidence.push(last.row.id.clone());
                }
            }
            vec![
                preview(group),
                records.len().to_string(),
                preview(first.raw_order),
                preview(last.raw_order),
                last.value.map_or_else(String::new, number),
            ]
        })
        .collect();
    let mut history = source.finding("Explicitly ordered history", format!("{} rows across {} series. {rejected} rows are missing a valid order or group, and {repeats} positions repeat within a series.", source.rows.len() - rejected, series.len()), "Stable chronological or integer ordering v1", Verification::Observed);
    history.denominator = Some((source.rows.len() - rejected) as u64);
    history.data = table(
        &["Series", "Rows", "First", "Last", "Latest selected metric"],
        data,
    );
    history.evidence = evidence;
    if source.rows.len() as u64 != source.total_rows.unwrap_or_default() {
        history
            .limitations
            .push("Sequence bounds describe the available window only.".to_owned());
    }
    if !analyze {
        return Ok(vec![history]);
    }
    let mut findings = vec![history];
    if let Some(trend) = stream::window_trend(source) {
        findings.push(trend);
    }
    if measure.is_none() {
        findings.push(Finding::new(
            "Forecast eligibility".to_owned(),
            "Select a numeric outcome field to test a one-step forecast.".to_owned(),
            "Temporal qualification v1".to_owned(),
            Verification::Unsupported,
        ));
        return Ok(findings);
    }
    if source.total_rows != Some(source.rows.len() as u64) {
        findings.push(Finding::new(
            "Forecast eligibility".to_owned(),
            "Forecasting requires a complete source window for the selected series.".to_owned(),
            "Temporal qualification v1".to_owned(),
            Verification::Unsupported,
        ));
        return Ok(findings);
    }
    let mut eligible = 0;
    for (label, records) in series.iter().take(4) {
        if let Some(finding) = forecast(source, label, records) {
            findings.push(finding);
            eligible += 1;
        }
    }
    if eligible == 0 {
        findings.push(Finding::new("Forecast eligibility".to_owned(), "A forecast needs twenty or more numeric observations at unique, regularly spaced positions in a series.".to_owned(), "Temporal qualification v1".to_owned(), Verification::Unsupported));
    }
    Ok(findings)
}

fn forecast(source: &Source<'_>, label: &str, series: &[Observation<'_>]) -> Option<Finding> {
    if series.len() < 20 {
        return None;
    }
    let step = series[1].order.step(series[0].order)?;
    if step <= 0
        || series
            .windows(2)
            .any(|pair| pair[1].order.step(pair[0].order) != Some(step))
    {
        return None;
    }
    let values: Vec<_> = series
        .iter()
        .map(|observation| observation.value)
        .collect::<Option<_>>()?;
    let validation = values.len() * 3 / 5;
    let holdout = values.len() * 4 / 5;
    let mut sum = values[..validation].iter().sum::<f64>();
    let mut error = [(0.0, 0.0); 2];
    for position in validation..values.len() {
        let actual = values[position];
        let (last_error, mean_error) = &mut error[usize::from(position >= holdout)];
        *last_error += (actual - values[position - 1]).abs();
        *mean_error += (actual - sum / position as f64).abs();
        sum += actual;
    }
    let qualified = error.iter().all(|&(last, mean)| last < 0.95 * mean);
    let mut finding = source.finding("One-step temporal backtest", if qualified {
        format!("{} qualifies on both temporal partitions. The next-step last-value estimate is {}.", preview(label), number(*values.last()?))
    } else {
        format!("{} did not improve on the expanding historical mean by 5% in both temporal partitions.", preview(label))
    }, "Rolling one-step MAE, chronological 60/20/20 partition v1", if qualified { Verification::Estimated } else { Verification::Observed });
    finding.denominator = Some((values.len() - holdout) as u64);
    let partitions = [
        ("Validation", holdout - validation, error[0]),
        ("Holdout", values.len() - holdout, error[1]),
    ];
    finding.data = table(
        &[
            "Partition",
            "Observations",
            "Last-value MAE",
            "Expanding-mean MAE",
        ],
        partitions
            .into_iter()
            .map(|(name, count, (last, mean))| {
                vec![
                    name.to_owned(),
                    count.to_string(),
                    number(last / count as f64),
                    number(mean / count as f64),
                ]
            })
            .collect(),
    );
    finding.evidence = series[holdout..]
        .iter()
        .take(EVIDENCE_LIMIT)
        .map(|observation| observation.row.id.clone())
        .collect();
    let mut marks = Vec::new();
    for (row, (section, count, (last, mean))) in partitions.into_iter().enumerate() {
        for (label, value) in [("Last value", last), ("Expanding mean", mean)] {
            if let Some(mut mark) = ChartMark::numeric(label, value / count as f64) {
                mark.section = Some(section.to_owned());
                mark.denominator = Some(count as u64);
                mark.table_row = Some(row);
                if row == 1 {
                    mark.evidence.clone_from(&finding.evidence);
                }
                marks.push(mark);
            }
        }
    }
    finding.chart = Some(ChartData::new(
        ChartKind::Bars,
        "MAE (lower is better)",
        marks,
    ));
    finding.limitations.push("Each historical forecast uses only preceding observations. The holdout errors describe observed performance.".to_owned());
    Some(finding)
}
