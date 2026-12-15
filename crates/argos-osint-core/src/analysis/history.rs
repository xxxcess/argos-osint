use std::collections::BTreeMap;

use chrono::DateTime;
use chrono::NaiveDate;
use chrono::NaiveDateTime;
use chrono::Timelike;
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

/// Explicit regional date-order scope required to decode two-digit-first slash dates.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DateOrderScope {
    MonthDayYear,
    DayMonthYear,
}

/// Independently switchable typed decoding controls for STU-1.
///
/// Defaults keep all switches off, preserving baseline RFC 3339 / ISO `YYYY-MM-DD`
/// and plain ASCII `f64` behavior.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct TypedDecodeOptions {
    /// Enable typed calendar and space-separated timestamp decoding.
    pub(crate) typed_calendar: bool,
    /// Enable typed formatted numeric decoding (grouping, currency, percent).
    pub(crate) typed_numeric: bool,
    /// Explicit date-order scope for slash dates such as `MM/DD/YYYY` or `DD/MM/YYYY`.
    pub(crate) date_order: Option<DateOrderScope>,
    /// Allow magnitude unit suffixes (`K`, `M`, `B`) when `typed_numeric` is enabled.
    pub(crate) allow_scaled_units: bool,
}

/// Timezone certainty preserved by typed temporal decoding.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TimezoneCertainty {
    ExplicitUtc,
    ExplicitOffsetSeconds(i32),
    UnspecifiedLocalOrNaive,
}

/// Source calendar/format family preserved by typed temporal decoding.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SourceCalendar {
    Iso8601,
    GregorianSlashYmd,
    GregorianSlashMdy,
    GregorianSlashDmy,
    GregorianSpaceTimestamp,
}

/// Finest time precision observed in the raw temporal string.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TemporalPrecision {
    Day,
    Minute,
    Second,
    Subsecond,
}

/// Typed temporal decoding result preserving original text and provenance metadata.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DecodedTemporal<'a> {
    pub(crate) original: &'a str,
    pub(crate) timestamp_micros: i64,
    pub(crate) timezone: TimezoneCertainty,
    pub(crate) calendar: SourceCalendar,
    pub(crate) precision: TemporalPrecision,
}

/// Reason a temporal candidate was refused instead of guessed.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TemporalRefusal {
    Empty,
    AmbiguousSlashDate,
    UnrecognizedFormat,
}

/// Typed numeric decoding result preserving original text, scale, and precision.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DecodedNumeric<'a> {
    pub(crate) original: &'a str,
    pub(crate) value: f64,
    pub(crate) scale_factor: f64,
    pub(crate) unit_hint: Option<&'a str>,
    pub(crate) decimal_places: u8,
    pub(crate) had_grouping: bool,
}

/// Reason a numeric candidate was refused instead of guessed.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NumericRefusal {
    Empty,
    AmbiguousSeparator,
    AmbiguousUnitScale,
    OutOfRange,
    InvalidSyntax,
}

#[allow(dead_code)]
fn time_precision(dt: NaiveDateTime, has_seconds: bool) -> TemporalPrecision {
    if dt.nanosecond() != 0 {
        TemporalPrecision::Subsecond
    } else if has_seconds {
        TemporalPrecision::Second
    } else {
        TemporalPrecision::Minute
    }
}

#[allow(dead_code)]
fn decode_slash_date<'a>(
    original: &'a str,
    date_part: &str,
    time_part: Option<&str>,
    options: TypedDecodeOptions,
) -> Result<DecodedTemporal<'a>, TemporalRefusal> {
    let parts: Vec<_> = date_part.split('/').collect();
    if parts.len() != 3
        || parts
            .iter()
            .any(|part| part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(TemporalRefusal::UnrecognizedFormat);
    }
    let (year, month, day, calendar) = if parts[0].len() == 4 {
        let year = parts[0]
            .parse::<i32>()
            .map_err(|_| TemporalRefusal::UnrecognizedFormat)?;
        let month = parts[1]
            .parse::<u32>()
            .map_err(|_| TemporalRefusal::UnrecognizedFormat)?;
        let day = parts[2]
            .parse::<u32>()
            .map_err(|_| TemporalRefusal::UnrecognizedFormat)?;
        (year, month, day, SourceCalendar::GregorianSlashYmd)
    } else if parts[2].len() == 4 {
        let first = parts[0]
            .parse::<u32>()
            .map_err(|_| TemporalRefusal::UnrecognizedFormat)?;
        let second = parts[1]
            .parse::<u32>()
            .map_err(|_| TemporalRefusal::UnrecognizedFormat)?;
        let year = parts[2]
            .parse::<i32>()
            .map_err(|_| TemporalRefusal::UnrecognizedFormat)?;
        match options.date_order {
            None => return Err(TemporalRefusal::AmbiguousSlashDate),
            Some(DateOrderScope::MonthDayYear) => {
                (year, first, second, SourceCalendar::GregorianSlashMdy)
            }
            Some(DateOrderScope::DayMonthYear) => {
                (year, second, first, SourceCalendar::GregorianSlashDmy)
            }
        }
    } else {
        return Err(TemporalRefusal::UnrecognizedFormat);
    };
    let date =
        NaiveDate::from_ymd_opt(year, month, day).ok_or(TemporalRefusal::UnrecognizedFormat)?;
    let Some(time_str) = time_part else {
        let micros = date
            .and_hms_opt(0, 0, 0)
            .ok_or(TemporalRefusal::UnrecognizedFormat)?
            .and_utc()
            .timestamp_micros();
        return Ok(DecodedTemporal {
            original,
            timestamp_micros: micros,
            timezone: TimezoneCertainty::UnspecifiedLocalOrNaive,
            calendar,
            precision: TemporalPrecision::Day,
        });
    };
    let canonical = format!("{:04}-{:02}-{:02} {}", year, month, day, time_str);
    decode_space_timestamp(original, &canonical, calendar)
}

#[allow(dead_code)]
fn decode_space_timestamp<'a>(
    original: &'a str,
    candidate: &str,
    calendar: SourceCalendar,
) -> Result<DecodedTemporal<'a>, TemporalRefusal> {
    for format in [
        "%Y-%m-%d %H:%M:%S%.f %z",
        "%Y-%m-%d %H:%M:%S %z",
        "%Y-%m-%d %H:%M:%S%.f%#z",
        "%Y-%m-%d %H:%M:%S%#z",
    ] {
        if let Ok(parsed) = DateTime::parse_from_str(candidate, format) {
            let offset = parsed.offset().local_minus_utc();
            let timezone = if offset == 0 && (candidate.ends_with('Z') || candidate.ends_with('z'))
            {
                TimezoneCertainty::ExplicitUtc
            } else {
                TimezoneCertainty::ExplicitOffsetSeconds(offset)
            };
            let precision = if parsed.nanosecond() != 0 {
                TemporalPrecision::Subsecond
            } else {
                TemporalPrecision::Second
            };
            return Ok(DecodedTemporal {
                original,
                timestamp_micros: parsed.timestamp_micros(),
                timezone,
                calendar,
                precision,
            });
        }
    }
    if let Some(stripped) = candidate
        .strip_suffix('Z')
        .or_else(|| candidate.strip_suffix('z'))
    {
        for (format, has_seconds) in [
            ("%Y-%m-%d %H:%M:%S%.f", true),
            ("%Y-%m-%d %H:%M:%S", true),
            ("%Y-%m-%d %H:%M", false),
        ] {
            if let Ok(parsed) = NaiveDateTime::parse_from_str(stripped, format) {
                return Ok(DecodedTemporal {
                    original,
                    timestamp_micros: parsed.and_utc().timestamp_micros(),
                    timezone: TimezoneCertainty::ExplicitUtc,
                    calendar,
                    precision: time_precision(parsed, has_seconds),
                });
            }
        }
    }
    for (format, has_seconds) in [
        ("%Y-%m-%d %H:%M:%S%.f", true),
        ("%Y-%m-%d %H:%M:%S", true),
        ("%Y-%m-%d %H:%M", false),
    ] {
        if let Ok(parsed) = NaiveDateTime::parse_from_str(candidate, format) {
            return Ok(DecodedTemporal {
                original,
                timestamp_micros: parsed.and_utc().timestamp_micros(),
                timezone: TimezoneCertainty::UnspecifiedLocalOrNaive,
                calendar,
                precision: time_precision(parsed, has_seconds),
            });
        }
    }
    Err(TemporalRefusal::UnrecognizedFormat)
}

/// Decode a calendar date or timestamp with explicit STU-1 switch controls.
///
/// When `options.typed_calendar` is `false`, only RFC 3339 timestamps and
/// ISO `YYYY-MM-DD` dates are accepted, matching baseline behavior.
#[allow(dead_code)]
#[must_use]
pub(crate) fn decode_temporal(
    value: &str,
    options: TypedDecodeOptions,
) -> Result<DecodedTemporal<'_>, TemporalRefusal> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(TemporalRefusal::Empty);
    }
    if let Ok(parsed) = DateTime::parse_from_rfc3339(trimmed) {
        let offset = parsed.offset().local_minus_utc();
        let timezone = if offset == 0 && (trimmed.ends_with('Z') || trimmed.ends_with('z')) {
            TimezoneCertainty::ExplicitUtc
        } else {
            TimezoneCertainty::ExplicitOffsetSeconds(offset)
        };
        let precision = if parsed.nanosecond() != 0 {
            TemporalPrecision::Subsecond
        } else {
            TemporalPrecision::Second
        };
        return Ok(DecodedTemporal {
            original: value,
            timestamp_micros: parsed.timestamp_micros(),
            timezone,
            calendar: SourceCalendar::Iso8601,
            precision,
        });
    }
    if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        let micros = date
            .and_hms_opt(0, 0, 0)
            .ok_or(TemporalRefusal::UnrecognizedFormat)?
            .and_utc()
            .timestamp_micros();
        return Ok(DecodedTemporal {
            original: value,
            timestamp_micros: micros,
            timezone: TimezoneCertainty::UnspecifiedLocalOrNaive,
            calendar: SourceCalendar::Iso8601,
            precision: TemporalPrecision::Day,
        });
    }
    if !options.typed_calendar {
        return Err(TemporalRefusal::UnrecognizedFormat);
    }
    if let Some((date_part, rest)) = trimmed.split_once(' ') {
        if date_part.contains('/') {
            return decode_slash_date(value, date_part, Some(rest.trim()), options);
        }
        return decode_space_timestamp(value, trimmed, SourceCalendar::GregorianSpaceTimestamp);
    }
    if trimmed.contains('/') {
        return decode_slash_date(value, trimmed, None, options);
    }
    Err(TemporalRefusal::UnrecognizedFormat)
}

#[allow(dead_code)]
fn count_decimal_places(mantissa: &str) -> u8 {
    let Some((_, frac)) = mantissa.split_once('.') else {
        return 0;
    };
    let digits = frac
        .bytes()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    digits.min(u8::MAX as usize) as u8
}

/// Decode a numeric value with explicit STU-1 switch controls.
///
/// When `options.typed_numeric` is `false`, only plain ASCII floating-point
/// values within `|x| <= 1e100` are accepted, matching baseline behavior.
#[allow(dead_code)]
#[must_use]
pub(crate) fn decode_numeric(
    value: &str,
    options: TypedDecodeOptions,
) -> Result<DecodedNumeric<'_>, NumericRefusal> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(NumericRefusal::Empty);
    }
    if !options.typed_numeric {
        let parsed = trimmed
            .parse::<f64>()
            .map_err(|_| NumericRefusal::InvalidSyntax)?;
        if !parsed.is_finite() || parsed.abs() > 1e100 {
            return Err(NumericRefusal::OutOfRange);
        }
        return Ok(DecodedNumeric {
            original: value,
            value: parsed,
            scale_factor: 1.0,
            unit_hint: None,
            decimal_places: count_decimal_places(trimmed),
            had_grouping: false,
        });
    }

    let mut body = trimmed;
    let mut negative = false;
    if let Some(rest) = body.strip_prefix('-') {
        negative = true;
        body = rest.trim_start();
    } else if let Some(rest) = body.strip_prefix('+') {
        body = rest.trim_start();
    }

    let mut unit_hint = None;
    for symbol in ["$", "€", "£", "¥"] {
        if let Some(rest) = body.strip_prefix(symbol) {
            unit_hint = Some(symbol);
            body = rest.trim_start();
            break;
        }
    }
    if !negative {
        if let Some(rest) = body.strip_prefix('-') {
            negative = true;
            body = rest.trim_start();
        }
    }

    let mut scale_factor = 1.0_f64;
    if let Some(rest) = body.strip_suffix('%') {
        if unit_hint.is_some() {
            return Err(NumericRefusal::InvalidSyntax);
        }
        unit_hint = Some("%");
        scale_factor = 0.01;
        body = rest.trim_end();
    } else if let Some(last) = body.chars().last() {
        if matches!(last, 'k' | 'K' | 'm' | 'M' | 'b' | 'B') {
            if !options.allow_scaled_units {
                return Err(NumericRefusal::AmbiguousUnitScale);
            }
            let suffix = &body[body.len() - last.len_utf8()..];
            body = body[..body.len() - last.len_utf8()].trim_end();
            unit_hint = Some(suffix);
            scale_factor = match last {
                'k' | 'K' => 1e3,
                'm' | 'M' => 1e6,
                'b' | 'B' => 1e9,
                _ => unreachable!(),
            };
        }
    }

    if body.is_empty() {
        return Err(NumericRefusal::InvalidSyntax);
    }

    let had_grouping = body.contains(',');
    let normalized = if had_grouping {
        let (int_part, frac_part) = match body.split_once('.') {
            Some((left, right)) => {
                if right.contains(',') || right.contains('.') {
                    return Err(NumericRefusal::AmbiguousSeparator);
                }
                (left, Some(right))
            }
            None => (body, None),
        };
        let groups: Vec<_> = int_part.split(',').collect();
        if groups.len() < 2
            || groups[0].is_empty()
            || groups[0].len() > 3
            || !groups[0].bytes().all(|b| b.is_ascii_digit())
            || groups[1..]
                .iter()
                .any(|group| group.len() != 3 || !group.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(NumericRefusal::AmbiguousSeparator);
        }
        let mut clean = groups.concat();
        if let Some(frac) = frac_part {
            clean.push('.');
            clean.push_str(frac);
        }
        clean
    } else {
        if body.matches('.').count() > 1 {
            return Err(NumericRefusal::AmbiguousSeparator);
        }
        body.to_owned()
    };

    let decimal_places = count_decimal_places(&normalized);
    let parsed = normalized
        .parse::<f64>()
        .map_err(|_| NumericRefusal::InvalidSyntax)?;
    let signed = if negative { -parsed } else { parsed };
    let scaled = signed * scale_factor;
    if !scaled.is_finite() || scaled.abs() > 1e100 {
        return Err(NumericRefusal::OutOfRange);
    }
    Ok(DecodedNumeric {
        original: value,
        value: scaled,
        scale_factor,
        unit_hint,
        decimal_places,
        had_grouping,
    })
}

/// Decode a temporal string into UTC microseconds using explicit options.
#[allow(dead_code)]
#[must_use]
pub(crate) fn date_time_with_options(value: &str, options: TypedDecodeOptions) -> Option<i64> {
    decode_temporal(value, options)
        .ok()
        .map(|decoded| decoded.timestamp_micros)
}

pub(crate) fn date_time(value: &str) -> Option<i64> {
    date_time_with_options(value, TypedDecodeOptions::default())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_calendar_switch_off_preserves_baseline_behavior() {
        let off = TypedDecodeOptions::default();
        assert!(!off.typed_calendar);
        assert!(!off.typed_numeric);
        assert!(decode_temporal("2026-10-19", off).is_ok());
        assert!(decode_temporal("2026-10-19T12:34:56Z", off).is_ok());
        assert_eq!(
            decode_temporal("2026-10-19 12:34:56", off),
            Err(TemporalRefusal::UnrecognizedFormat)
        );
        assert_eq!(
            decode_temporal("2026/10/19", off),
            Err(TemporalRefusal::UnrecognizedFormat)
        );
        assert_eq!(
            decode_temporal("03/04/2026", off),
            Err(TemporalRefusal::UnrecognizedFormat)
        );
        assert_eq!(
            date_time("2026-10-19"),
            date_time_with_options("2026-10-19", off)
        );
        assert_eq!(date_time("2026/10/19"), None);
    }

    #[test]
    fn typed_calendar_preserves_original_timezone_calendar_and_precision() {
        let on = TypedDecodeOptions {
            typed_calendar: true,
            ..TypedDecodeOptions::default()
        };
        let space_naive = decode_temporal("2026-10-19 08:15:30", on).unwrap();
        assert_eq!(space_naive.original, "2026-10-19 08:15:30");
        assert_eq!(
            space_naive.timezone,
            TimezoneCertainty::UnspecifiedLocalOrNaive
        );
        assert_eq!(
            space_naive.calendar,
            SourceCalendar::GregorianSpaceTimestamp
        );
        assert_eq!(space_naive.precision, TemporalPrecision::Second);

        let space_subsec_offset = decode_temporal("2026-10-19 08:15:30.250 +0200", on).unwrap();
        assert_eq!(
            space_subsec_offset.timezone,
            TimezoneCertainty::ExplicitOffsetSeconds(7_200)
        );
        assert_eq!(space_subsec_offset.precision, TemporalPrecision::Subsecond);

        let slash_ymd = decode_temporal("2026/10/19", on).unwrap();
        assert_eq!(slash_ymd.original, "2026/10/19");
        assert_eq!(slash_ymd.calendar, SourceCalendar::GregorianSlashYmd);
        assert_eq!(slash_ymd.precision, TemporalPrecision::Day);
        assert_eq!(
            slash_ymd.timestamp_micros,
            decode_temporal("2026-10-19", on).unwrap().timestamp_micros
        );

        let rfc_utc = decode_temporal("2026-10-19T08:15:30Z", on).unwrap();
        assert_eq!(rfc_utc.timezone, TimezoneCertainty::ExplicitUtc);
        assert_eq!(rfc_utc.calendar, SourceCalendar::Iso8601);
        assert_eq!(rfc_utc.precision, TemporalPrecision::Second);
    }

    #[test]
    fn typed_calendar_refuses_ambiguous_slash_dates_without_explicit_scope() {
        let unscoped = TypedDecodeOptions {
            typed_calendar: true,
            date_order: None,
            ..TypedDecodeOptions::default()
        };
        assert_eq!(
            decode_temporal("03/04/2026", unscoped),
            Err(TemporalRefusal::AmbiguousSlashDate)
        );
        assert_eq!(
            decode_temporal("03/04/2026 09:30", unscoped),
            Err(TemporalRefusal::AmbiguousSlashDate)
        );

        let mdy = TypedDecodeOptions {
            typed_calendar: true,
            date_order: Some(DateOrderScope::MonthDayYear),
            ..TypedDecodeOptions::default()
        };
        let dmy = TypedDecodeOptions {
            typed_calendar: true,
            date_order: Some(DateOrderScope::DayMonthYear),
            ..TypedDecodeOptions::default()
        };
        let march_fourth = decode_temporal("03/04/2026", mdy).unwrap();
        let april_third = decode_temporal("03/04/2026", dmy).unwrap();
        assert_eq!(march_fourth.calendar, SourceCalendar::GregorianSlashMdy);
        assert_eq!(april_third.calendar, SourceCalendar::GregorianSlashDmy);
        assert_eq!(
            march_fourth.timestamp_micros,
            decode_temporal("2026-03-04", mdy).unwrap().timestamp_micros
        );
        assert_eq!(
            april_third.timestamp_micros,
            decode_temporal("2026-04-03", dmy).unwrap().timestamp_micros
        );
        assert_ne!(march_fourth.timestamp_micros, april_third.timestamp_micros);
    }

    #[test]
    fn typed_numeric_switch_preserves_precision_and_refuses_ambiguous_formats() {
        let off = TypedDecodeOptions::default();
        assert_eq!(decode_numeric("42.50", off).unwrap().value, 42.5);
        assert_eq!(decode_numeric("42.50", off).unwrap().decimal_places, 2);
        assert!(decode_numeric("$1,234.50", off).is_err());
        assert!(decode_numeric("12.5%", off).is_err());

        let on = TypedDecodeOptions {
            typed_numeric: true,
            ..TypedDecodeOptions::default()
        };
        let currency = decode_numeric("$1,234.50", on).unwrap();
        assert_eq!(currency.original, "$1,234.50");
        assert_eq!(currency.value, 1234.5);
        assert_eq!(currency.unit_hint, Some("$"));
        assert_eq!(currency.decimal_places, 2);
        assert!(currency.had_grouping);

        let pct = decode_numeric("12.5%", on).unwrap();
        assert!((pct.value - 0.125).abs() < 1e-12);
        assert_eq!(pct.scale_factor, 0.01);
        assert_eq!(pct.unit_hint, Some("%"));

        // Refuse ambiguous European/malformed separators and unscoped scale suffixes.
        assert_eq!(
            decode_numeric("1,23", on),
            Err(NumericRefusal::AmbiguousSeparator)
        );
        assert_eq!(
            decode_numeric("1.234,56", on),
            Err(NumericRefusal::AmbiguousSeparator)
        );
        assert_eq!(
            decode_numeric("1.5M", on),
            Err(NumericRefusal::AmbiguousUnitScale)
        );

        let scaled = TypedDecodeOptions {
            typed_numeric: true,
            allow_scaled_units: true,
            ..TypedDecodeOptions::default()
        };
        let millions = decode_numeric("1.5M", scaled).unwrap();
        assert_eq!(millions.value, 1_500_000.0);
        assert_eq!(millions.scale_factor, 1e6);
        assert_eq!(millions.unit_hint, Some("M"));
    }
}
