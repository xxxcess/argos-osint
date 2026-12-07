//! Bounded reductions for products that can use every stored row in a revision.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use chrono::DateTime;
use chrono::Datelike;
use chrono::Days;
use chrono::NaiveDate;
use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageReceipt;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::Verification;

use super::cell;
use super::date_time;
use super::history::Order;
use super::number;
use super::numeric;
use super::preview;
use super::table;
use super::validate_scope;
use super::verification_candidate;
use super::Source;
use super::StageOutput;
use super::EVIDENCE_LIMIT;
use super::FULL_SOURCE_RECEIPT;
use super::TABLE_LIMIT;

const DISTINCT_LIMIT: usize = 32;
const GROUP_LIMIT: usize = 128;
const WEEK_LIMIT: usize = 12;

#[derive(Default)]
struct NumericSummary {
    count: u64,
    sum: f64,
    correction: f64,
    min: f64,
    max: f64,
}

impl NumericSummary {
    fn observe(&mut self, value: f64) {
        if self.count == 0 {
            self.min = value;
            self.max = value;
        } else {
            self.min = self.min.min(value);
            self.max = self.max.max(value);
        }
        self.count += 1;
        // Preserve small addends when large measurements cancel.
        let sum = self.sum + value;
        self.correction += if self.sum.abs() >= value.abs() {
            (self.sum - sum) + value
        } else {
            (value - sum) + self.sum
        };
        self.sum = sum;
    }

    fn mean_value(&self) -> Option<f64> {
        (self.count != 0).then(|| (self.sum + self.correction) / self.count as f64)
    }

    fn mean(&self) -> String {
        self.mean_value().map_or_else(String::new, number)
    }
}

#[derive(Default)]
enum Distinct {
    #[default]
    None,
    Counted(BTreeSet<String>),
    High,
}

impl Distinct {
    fn observe(&mut self, value: &str) {
        match self {
            Self::None => *self = Self::Counted(BTreeSet::from([value.to_owned()])),
            Self::Counted(values) if !values.contains(value) => {
                if values.len() == DISTINCT_LIMIT {
                    *self = Self::High;
                } else {
                    values.insert(value.to_owned());
                }
            }
            _ => {}
        }
    }

    fn display(&self) -> String {
        match self {
            Self::None => "0".to_owned(),
            Self::Counted(values) => values.len().to_string(),
            Self::High => format!(">{DISTINCT_LIMIT}"),
        }
    }
}

#[derive(Default)]
struct ColumnSummary {
    present: u64,
    dates: u64,
    booleans: u64,
    distinct: Distinct,
    numbers: NumericSummary,
}

impl ColumnSummary {
    fn observe(&mut self, value: &str) {
        self.present += 1;
        self.distinct.observe(value);
        if let Some(value) = numeric(value) {
            self.numbers.observe(value);
        } else if date_time(value).is_some() {
            self.dates += 1;
        } else if value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false") {
            self.booleans += 1;
        }
    }

    fn kind(&self) -> &'static str {
        match self.present {
            0 => "Empty",
            count if count == self.numbers.count => "Numeric",
            count if count == self.dates => "Date / time",
            count if count == self.booleans => "Boolean",
            _ if self.numbers.count + self.dates + self.booleans > 0 => "Mixed",
            _ => "Text",
        }
    }
}

#[derive(Default)]
struct GroupSummary {
    rows: u64,
    numbers: NumericSummary,
    example: String,
    ordered: u64,
    first: Option<(Order, String)>,
    last: Option<(Order, String)>,
    weeks: BTreeMap<NaiveDate, WeekSummary>,
}

#[derive(Default)]
struct WeekSummary {
    rows: u64,
    numbers: NumericSummary,
    example: String,
}

impl GroupSummary {
    fn observe(&mut self, row_id: &str, value: Option<f64>) {
        if self.rows == 0 {
            self.example = row_id.to_owned();
        }
        self.rows += 1;
        if let Some(value) = value {
            self.numbers.observe(value);
        }
    }

    fn record_order(&mut self, order: Order, raw_order: &str, row_id: &str, value: Option<f64>) {
        self.ordered += 1;
        if self.first.as_ref().is_none_or(|(first, _)| order < *first) {
            self.first = Some((order, preview(raw_order)));
        }
        if self.last.as_ref().is_none_or(|(last, _)| order > *last) {
            self.last = Some((order, preview(raw_order)));
        }
        let Order::Time(micros) = order else {
            return;
        };
        let Some(day) = DateTime::from_timestamp_micros(micros).map(|time| time.date_naive())
        else {
            return;
        };
        let weekday = u64::from(day.weekday().num_days_from_monday());
        let Some(week) = day.checked_sub_days(Days::new(weekday)) else {
            return;
        };
        if self.weeks.len() == WEEK_LIMIT && !self.weeks.contains_key(&week) {
            let oldest = *self
                .weeks
                .first_key_value()
                .expect("week budget is nonzero")
                .0;
            if week < oldest {
                return;
            }
            self.weeks.pop_first();
        }
        let summary = self.weeks.entry(week).or_default();
        if summary.rows == 0 {
            summary.example = row_id.to_owned();
        }
        summary.rows += 1;
        if let Some(value) = value {
            summary.numbers.observe(value);
        }
    }
}

/// Accumulates bounded statistics from the authorized pages of a single revision.
/// The caller reconciles the final row count at EOF before producing a result.
pub struct FullSource {
    dataset: DatasetRef,
    columns: Vec<(usize, ColumnSummary)>,
    groups: BTreeMap<String, GroupSummary>,
    group_field: Option<usize>,
    order_field: Option<usize>,
    measure: Option<usize>,
    rows: u64,
    missing_rows: u64,
    too_many_groups: bool,
    order_is_time: Option<bool>,
    mixed_order: bool,
    evidence: Vec<String>,
    missing_evidence: Vec<String>,
}

impl FullSource {
    /// Start a reduction with the dataset schema and explicitly assigned roles.
    pub fn new(scope: &AnalysisScope, dataset: DatasetRef) -> Result<Self, &'static str> {
        validate_scope(scope, &dataset)?;
        let columns = dataset
            .fields
            .iter()
            .enumerate()
            .filter(|(_, field)| scope.fields.is_empty() || scope.fields.contains(field))
            .map(|(index, _)| (index, ColumnSummary::default()))
            .collect();
        let field = |name: Option<&str>| {
            dataset
                .fields
                .iter()
                .position(|field| Some(field.as_str()) == name)
        };
        let group_field = field(scope.group_field.as_deref());
        let order_field = field(scope.order_field.as_deref());
        let measure = field(scope.target_field.as_deref())
            .filter(|&index| Some(index) != group_field && Some(index) != order_field);
        Ok(Self {
            dataset,
            columns,
            groups: BTreeMap::new(),
            group_field,
            order_field,
            measure,
            rows: 0,
            missing_rows: 0,
            too_many_groups: false,
            order_is_time: None,
            mixed_order: false,
            evidence: Vec::new(),
            missing_evidence: Vec::new(),
        })
    }

    /// Return the number of source records seen in this pass.
    #[must_use]
    pub const fn rows_read(&self) -> u64 {
        self.rows
    }

    /// Reduce one pinned page in source order without retaining any complete rows.
    pub fn observe_page(&mut self, rows: &[AnalysisRow]) -> Result<(), &'static str> {
        for row in rows {
            if row.values.len() != self.dataset.fields.len() {
                return Err("A stored record does not match the pinned dataset schema.");
            }
            self.rows += 1;
            if self.evidence.len() < EVIDENCE_LIMIT {
                self.evidence.push(row.id.clone());
            }
            let mut missing = false;
            for (field, summary) in &mut self.columns {
                if let Some(value) = cell(row, *field) {
                    summary.observe(value);
                } else {
                    missing = true;
                }
            }
            if missing {
                self.missing_rows += 1;
                if self.missing_evidence.len() < EVIDENCE_LIMIT {
                    self.missing_evidence.push(row.id.clone());
                }
            }
            if self.group_field.is_some() || self.order_field.is_some() {
                self.observe_group(row);
            }
        }
        Ok(())
    }

    fn observe_group(&mut self, row: &AnalysisRow) {
        if self.too_many_groups {
            return;
        }
        let label = match self.group_field {
            Some(field) => cell(row, field),
            None => Some("All selected rows"),
        };
        let Some(label) = label else {
            return;
        };
        if self.groups.len() == GROUP_LIMIT && !self.groups.contains_key(label) {
            self.too_many_groups = true;
            self.groups.clear();
            return;
        }
        let value = self
            .measure
            .and_then(|field| cell(row, field))
            .and_then(numeric);
        let summary = if let Some(existing) = self.groups.get_mut(label) {
            existing
        } else {
            self.groups.entry(label.to_owned()).or_default()
        };
        summary.observe(&row.id, value);
        let Some((order, raw_order)) = self
            .order_field
            .and_then(|field| cell(row, field))
            .and_then(|raw| Order::parse(raw).map(|order| (order, raw)))
        else {
            return;
        };
        let is_time = matches!(order, Order::Time(_));
        if let Some(previous) = self.order_is_time.replace(is_time) {
            self.mixed_order |= previous != is_time;
        }
        summary.record_order(order, raw_order, &row.id, value);
    }

    /// Render one stage of a reconciled source pass. Verify expects a fresh pass
    /// and compares its findings against all candidates committed by earlier stages.
    #[must_use]
    pub fn run_stage(&self, stage: Stage, lens: Lens, upstream: &[Finding]) -> StageOutput {
        let mut receipt = StageReceipt::new(stage, StageStatus::Complete);
        receipt.rows_read = self.rows;
        receipt.rows_total = Some(self.rows);
        let findings = match stage {
            Stage::Verify => match self.verify(lens, upstream) {
                Ok(finding) => vec![finding],
                Err(reason) => {
                    receipt.status = StageStatus::Failed;
                    receipt.detail = Some(reason.to_owned());
                    vec![Finding::new(
                        "Verification failed".to_owned(),
                        reason.to_owned(),
                        "Pinned source rescan v1".to_owned(),
                        Verification::Rejected,
                    )
                    .with_stage(stage)]
                }
            },
            Stage::Publish => {
                if upstream.iter().any(|finding| {
                    finding.stage == Stage::Verify && finding.verification == Verification::Verified
                }) {
                    let count = upstream
                        .iter()
                        .filter(|finding| verification_candidate(finding))
                        .count();
                    vec![self.finding(
                        stage,
                        "Published analysis",
                        format!(
                            "{} published {count} reproducible findings from all {} stored rows.",
                            lens.label(),
                            self.rows
                        ),
                        "Pinned dataset report v1",
                    )]
                } else {
                    receipt.status = StageStatus::Failed;
                    receipt.detail = Some("Verify the analysis before publishing it.".to_owned());
                    Vec::new()
                }
            }
            _ => match self.compute(stage, lens) {
                Ok(finding) => vec![finding],
                Err(reason) => {
                    receipt.status = StageStatus::Skipped;
                    receipt.detail = Some(reason.to_owned());
                    vec![Finding::new(
                        lens.label().to_owned(),
                        reason.to_owned(),
                        "Full-source eligibility v1".to_owned(),
                        Verification::Unsupported,
                    )
                    .with_stage(stage)]
                }
            },
        };
        if receipt.status == StageStatus::Complete {
            receipt.detail = Some(FULL_SOURCE_RECEIPT.to_owned());
        }
        StageOutput { receipt, findings }
    }

    fn compute(&self, stage: Stage, lens: Lens) -> Result<Finding, &'static str> {
        match (stage, lens) {
            (Stage::Ingest, _) => {
                let mut finding = self.finding(
                    stage,
                    "Pinned source",
                    format!(
                        "Read all {} stored rows and {} selected fields.",
                        self.rows,
                        self.columns.len()
                    ),
                    "Authorized revision scan v1",
                );
                finding.evidence.clone_from(&self.evidence);
                Ok(finding)
            }
            (Stage::Extract, _) => Ok(self.profile()),
            (Stage::Vet, _) | (Stage::Analyze, Lens::Sentinel) => Ok(self.quality(stage)),
            (Stage::Organize, Lens::Ensemble) | (Stage::Analyze, Lens::Ensemble) => {
                self.group_finding(stage)
            }
            (Stage::Organize, Lens::Pulse) | (Stage::Analyze, Lens::Pulse) => self.sequence(stage),
            (Stage::Analyze, Lens::Spectrum) => Ok(self.numeric_summary()),
            (Stage::Organize, _) => {
                Err("This product does not require a graph, group or sequence index.")
            }
            _ => Err("This product requires a bounded detailed analysis."),
        }
    }

    fn finding(&self, stage: Stage, title: &str, detail: String, method: &str) -> Finding {
        let mut finding = Finding::new(
            title.to_owned(),
            detail,
            method.to_owned(),
            Verification::Observed,
        )
        .with_stage(stage);
        finding.denominator = Some(self.rows);
        finding
    }

    fn profile(&self) -> Finding {
        let mut finding = self.finding(
            Stage::Extract,
            "Column profile",
            format!(
                "Profiled {} selected fields over all {} stored rows.",
                self.columns.len(),
                self.rows
            ),
            "Full-source typed counts v1",
        );
        finding.data = table(
            &["Field", "Type", "Missing", "Distinct"],
            self.columns
                .iter()
                .map(|(field, summary)| {
                    vec![
                        preview(&self.dataset.fields[*field]),
                        summary.kind().to_owned(),
                        (self.rows - summary.present).to_string(),
                        summary.distinct.display(),
                    ]
                })
                .collect(),
        );
        finding.evidence.clone_from(&self.evidence);
        finding.limitations.push(format!(
            "Distinct counts above {DISTINCT_LIMIT} are reported as a lower bound."
        ));
        finding
    }

    fn quality(&self, stage: Stage) -> Finding {
        let mut finding = self.finding(
            stage,
            "Data quality report",
            format!(
                "{} rows have missing selected cells. Coverage includes all {} stored rows.",
                self.missing_rows, self.rows
            ),
            "Full-source missingness and type checks v1",
        );
        let rows = self
            .columns
            .iter()
            .map(|(field, summary)| {
                vec![
                    preview(&self.dataset.fields[*field]),
                    (self.rows - summary.present).to_string(),
                    summary.kind().to_owned(),
                ]
            })
            .collect();
        finding.data = table(&["Field", "Missing", "Type"], rows);
        finding.evidence.clone_from(&self.missing_evidence);
        finding.limitations.push(
            "Exact duplicates, leakage and outlier checks require a bounded detailed run."
                .to_owned(),
        );
        finding
    }

    fn numeric_summary(&self) -> Finding {
        let mut finding = self.finding(
            Stage::Analyze,
            "Numeric summary",
            "Counts, extrema and means use every numeric cell in the selected fields.".to_owned(),
            "Full-source finite numeric reductions v1",
        );
        let rows = self
            .columns
            .iter()
            .filter_map(|(field, summary)| {
                let numbers = &summary.numbers;
                (numbers.count > 0).then(|| {
                    vec![
                        preview(&self.dataset.fields[*field]),
                        numbers.count.to_string(),
                        number(numbers.min),
                        number(numbers.max),
                        numbers.mean(),
                    ]
                })
            })
            .collect();
        finding.data = table(&["Field", "Numeric rows", "Min", "Max", "Mean"], rows);
        finding
            .limitations
            .push("Normalized examples and PCA require a bounded detailed run.".to_owned());
        finding
    }

    fn group_finding(&self, stage: Stage) -> Result<Finding, &'static str> {
        let field = self
            .group_field
            .ok_or("Select a group field to compare record composition.")?;
        self.check_groups()?;
        let mut groups: Vec<_> = self.groups.iter().collect();
        groups.sort_by_key(|(label, summary)| (Reverse(summary.rows), *label));
        let labels = groups.len();
        let members: u64 = groups.iter().map(|(_, summary)| summary.rows).sum();
        let mut finding = self.finding(
            stage,
            if stage == Stage::Organize { "Group membership" } else { "Group comparison" },
            format!("{} has {labels} groups with {members} labeled records. {} records lack a group label.", preview(&self.dataset.fields[field]), self.rows - members),
            "Full-source trimmed group reductions v1",
        );
        let measure = (stage == Stage::Analyze).then_some(self.measure).flatten();
        let rows = groups
            .iter()
            .take(TABLE_LIMIT)
            .map(|(label, summary)| {
                let mut row = vec![preview(label), summary.rows.to_string()];
                if measure.is_some() {
                    row.push(summary.numbers.count.to_string());
                    row.push(summary.numbers.mean());
                }
                row
            })
            .collect();
        finding.evidence = groups
            .iter()
            .take(EVIDENCE_LIMIT)
            .map(|(_, summary)| summary.example.clone())
            .collect();
        finding.data = if let Some(field) = measure {
            let heading = format!("Mean {}", self.dataset.fields[field]);
            table(&["Group", "Members", "Numeric rows", &heading], rows)
        } else {
            table(&["Group", "Members"], rows)
        };
        if labels > TABLE_LIMIT {
            finding
                .limitations
                .push(format!("The {TABLE_LIMIT} largest groups are displayed."));
        }
        Ok(finding)
    }

    fn check_groups(&self) -> Result<(), &'static str> {
        if self.too_many_groups {
            Err("The group field has more than 128 groups. Select a coarser grouping.")
        } else if self.groups.is_empty() {
            Err("The selected grouping has no usable labels.")
        } else {
            Ok(())
        }
    }

    fn sequence(&self, stage: Stage) -> Result<Finding, &'static str> {
        if matches!(&self.dataset.key, DatasetKey::Bbk { session_id: None }) {
            return Err("Open a single BBK session from Data to analyze its timeline.");
        }
        if self.order_field.is_none() {
            return Err("Select a date, timestamp or meaningful integer order field.");
        }
        if self.mixed_order {
            return Err(
                "The order field mixes dates and integers. Choose a consistently ordered column.",
            );
        }
        self.check_groups()?;
        let ordered: u64 = self.groups.values().map(|summary| summary.ordered).sum();
        if ordered == 0 {
            return Err(
                "The order field has no usable dates, timestamps or integer sequence values.",
            );
        }
        if stage == Stage::Analyze && self.order_is_time == Some(true) {
            return Ok(self.weekly_trend(ordered));
        }
        let mut finding = self.finding(
            stage,
            "Explicitly ordered history",
            format!(
                "{ordered} records have a usable order and group. {} records lack one or both.",
                self.rows - ordered
            ),
            "Full-source chronological or integer bounds v1",
        );
        let rows = self
            .groups
            .iter()
            .filter_map(|(label, summary)| {
                let (_, first) = summary.first.as_ref()?;
                let (_, last) = summary.last.as_ref()?;
                Some(vec![
                    preview(label),
                    summary.ordered.to_string(),
                    first.clone(),
                    last.clone(),
                ])
            })
            .take(TABLE_LIMIT)
            .collect();
        finding.data = table(&["Series", "Records", "First", "Last"], rows);
        if self.groups.len() > TABLE_LIMIT {
            finding
                .limitations
                .push(format!("At most {TABLE_LIMIT} series are displayed."));
        }
        Ok(finding)
    }

    fn weekly_trend(&self, ordered: u64) -> Finding {
        let mut weeks: Vec<_> = self
            .groups
            .iter()
            .flat_map(|(label, summary)| {
                summary
                    .weeks
                    .iter()
                    .map(move |(week, summary)| (week, label, summary))
            })
            .collect();
        weeks.sort_by_key(|(week, label, _)| (Reverse(*week), *label));
        weeks.truncate(TABLE_LIMIT);
        let coverage = format!(
            "{ordered} records have valid dates and groups. {} records lack one or both.",
            self.rows - ordered
        );
        let change = self.measure.and_then(|field| {
            weeks.iter().find_map(|(week, label, summary)| {
                let previous_week = week.checked_sub_days(Days::new(7))?;
                let (_, _, previous) = weeks.iter().find(|(day, series, _)| {
                    **day == previous_week && series == label
                })?;
                let before = previous.numbers.mean_value()?;
                let after = summary.numbers.mean_value()?;
                let measure = preview(&self.dataset.fields[field]);
                let series = preview(label);
                Some(format!(
                    "Mean {measure} for {series} moved from {} to {} between {previous_week} and {week}.",
                    number(before), number(after)
                ))
            })
        });
        let mut finding = self.finding(
            Stage::Analyze,
            "Weekly trend",
            match change {
                Some(change) => format!("{change} {coverage}"),
                None => coverage,
            },
            "Full-source UTC weekly reductions v1",
        );
        let rows = weeks
            .iter()
            .map(|(week, label, summary)| {
                let mut row = vec![preview(label), week.to_string(), summary.rows.to_string()];
                if self.measure.is_some() {
                    row.push(summary.numbers.count.to_string());
                    row.push(summary.numbers.mean());
                }
                row
            })
            .collect();
        finding.evidence = weeks
            .iter()
            .take(EVIDENCE_LIMIT)
            .map(|(_, _, summary)| summary.example.clone())
            .collect();
        finding.data = if let Some(field) = self.measure {
            let heading = format!("Mean {}", self.dataset.fields[field]);
            table(
                &[
                    "Series",
                    "Week starting",
                    "Records",
                    "Numeric rows",
                    &heading,
                ],
                rows,
            )
        } else {
            table(&["Series", "Week starting", "Records"], rows)
        };
        finding.limitations.push(format!("Displays up to {TABLE_LIMIT} recent series-weeks (Monday UTC). Forecasts require a bounded detailed run."));
        finding
    }

    fn verify(&self, lens: Lens, upstream: &[Finding]) -> Result<Finding, &'static str> {
        let expected: Vec<_> = Stage::ALL
            .into_iter()
            .take_while(|stage| *stage < Stage::Verify)
            .filter_map(|stage| self.compute(stage, lens).ok())
            .collect();
        let candidates: Vec<_> = upstream
            .iter()
            .filter(|finding| verification_candidate(finding))
            .collect();
        if candidates.is_empty()
            || candidates
                .iter()
                .any(|candidate| !expected.contains(candidate))
        {
            return Err(
                "The stored findings or source evidence differ from a fresh revision scan.",
            );
        }
        if matches!(lens, Lens::Ensemble | Lens::Pulse)
            && !candidates
                .iter()
                .any(|finding| finding.stage == Stage::Analyze)
        {
            return Err("The selected fields could not produce the requested dataset product.");
        }
        let mut finding = self.finding(
            Stage::Verify,
            "Source verification",
            format!("Recomputed {} findings and their cited record IDs in a fresh scan of all {} stored rows.", candidates.len(), self.rows),
            "Pinned source rescan v1",
        );
        finding.verification = Verification::Verified;
        finding.evidence = candidates
            .iter()
            .flat_map(|finding| finding.evidence.iter())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .take(EVIDENCE_LIMIT)
            .cloned()
            .collect();
        Ok(finding)
    }
}

/// The same weekly rollup supplements the windowed sequence/forecast on small
/// complete datasets. A partial source must never present this as a full scan.
pub(super) fn complete_weekly_trend(source: &Source<'_>) -> Option<Finding> {
    if source.total_rows != Some(source.rows.len() as u64) {
        return None;
    }
    let mut summary = FullSource::new(source.scope, source.dataset.clone()).ok()?;
    summary.observe_page(source.rows).ok()?;
    if summary.order_is_time != Some(true) {
        return None;
    }
    summary.sequence(Stage::Analyze).ok()
}
