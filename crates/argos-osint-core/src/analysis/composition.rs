//! Products that combine compatible lenses within one pinned source scan.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use chrono::DateTime;
use chrono::Datelike;
use chrono::Days;
use chrono::NaiveDate;
use fleetworks_contracts::analysis::AnalysisRow;
use fleetworks_contracts::analysis::AnalysisScope;
use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::analysis::CHANGE_COMPARISON_COLUMNS;
use fleetworks_contracts::analysis::CHANGE_COMPARISON_TOTALS;
use serde_json::Number;

use super::cell;
use super::history;
use super::number;
use super::numeric;
use super::oracle;
use super::preview;
use super::profile;
use super::relations;
use super::table;
use super::Source;
use super::EVIDENCE_LIMIT;
use super::TABLE_LIMIT;

const GROUP_LIMIT: usize = 128;
const NEIGHBOR_LIMIT: usize = 24;
pub(super) const WEEKLY_CHANGE_METHOD: &str =
    "UTC weekly means and symmetric within-group and mix decomposition v1";

#[derive(Default)]
struct Measures {
    count: u64,
    sum: f64,
    correction: f64,
    example: Option<String>,
}

impl Measures {
    fn observe(&mut self, amount: f64, row_id: &str) {
        if self.count == 0 {
            self.example = Some(row_id.to_owned());
        }
        self.count += 1;
        let sum = self.sum + amount;
        self.correction += if self.sum.abs() >= amount.abs() {
            (self.sum - sum) + amount
        } else {
            (amount - sum) + self.sum
        };
        self.sum = sum;
    }

    fn mean(&self) -> f64 {
        self.total() / self.count as f64
    }

    fn total(&self) -> f64 {
        self.sum + self.correction
    }
}

#[derive(Default)]
struct Week {
    dated: u64,
    observed_days: u8,
    eligible: Measures,
    groups: BTreeMap<String, Measures>,
    excess_groups: bool,
    breakdown: BTreeMap<String, Week>,
    breakdown_groups: usize,
}

type DatedWeek<'a> = (NaiveDate, &'a Week);

impl Week {
    fn observe_group(&mut self, name: &str, amount: f64, row_id: &str) {
        if self.excess_groups || self.groups.len() == GROUP_LIMIT && !self.groups.contains_key(name)
        {
            self.excess_groups = true;
            return;
        }
        self.eligible.observe(amount, row_id);
        if let Some(group) = self.groups.get_mut(name) {
            group.observe(amount, row_id);
        } else {
            let mut group = Measures::default();
            group.observe(amount, row_id);
            self.groups.insert(name.to_owned(), group);
        }
    }
}

/// Keeps the two most recent observed UTC weeks regardless of storage order.
/// The caller must reconcile the pinned scan before requesting a finding.
pub(super) struct ChangeSummary {
    order_field: usize,
    group_field: usize,
    group_name: String,
    measure_field: usize,
    measure_name: String,
    breakdown_field: Option<(usize, String)>,
    scanned: u64,
    undated: u64,
    weeks: BTreeMap<NaiveDate, Week>,
}

impl ChangeSummary {
    pub(super) fn new(scope: &AnalysisScope, dataset: &DatasetRef) -> Result<Self, &'static str> {
        let field = |name: Option<&str>| {
            name.and_then(|name| dataset.fields.iter().position(|field| field == name))
        };
        let order_field =
            field(scope.order_field.as_deref()).ok_or("Choose a date field for the comparison.")?;
        let group_field = field(scope.group_field.as_deref())
            .ok_or("Choose a group field for the comparison.")?;
        let measure_field = field(scope.target_field.as_deref())
            .ok_or("Choose a numeric measure for the comparison.")?;
        if order_field == group_field
            || order_field == measure_field
            || group_field == measure_field
        {
            return Err("Choose distinct date, group, and measure fields.");
        }
        // A single additional selected column is an explicit breakdown.
        // An empty field selection retains the original three-role method.
        let mut extra = scope.fields.iter().filter_map(|name| {
            field(Some(name))
                .filter(|index| ![order_field, group_field, measure_field].contains(index))
        });
        let breakdown_field = extra
            .next()
            .filter(|_| extra.next().is_none())
            .map(|index| (index, preview(&dataset.fields[index])));
        Ok(Self {
            order_field,
            group_field,
            measure_field,
            group_name: preview(&dataset.fields[group_field]),
            measure_name: preview(&dataset.fields[measure_field]),
            breakdown_field,
            scanned: 0,
            undated: 0,
            weeks: BTreeMap::new(),
        })
    }

    pub(super) fn observe(&mut self, row: &AnalysisRow) {
        self.scanned += 1;
        let Some(day) = cell(row, self.order_field)
            .and_then(history::date_time)
            .and_then(DateTime::from_timestamp_micros)
            .map(|time| time.date_naive())
        else {
            self.undated += 1;
            return;
        };
        let weekday = day.weekday().num_days_from_monday();
        let Some(week_start) = day.checked_sub_days(Days::new(u64::from(weekday))) else {
            self.undated += 1;
            return;
        };
        if self.weeks.len() == 2 && !self.weeks.contains_key(&week_start) {
            let Some((&oldest, _)) = self.weeks.first_key_value() else {
                return;
            };
            if week_start < oldest {
                return;
            }
            self.weeks.pop_first();
        }
        let week = self.weeks.entry(week_start).or_default();
        week.dated += 1;
        week.observed_days |= 1 << weekday;
        let Some((group, amount)) =
            cell(row, self.group_field).zip(cell(row, self.measure_field).and_then(numeric))
        else {
            return;
        };
        week.observe_group(group, amount, &row.id);
        if week.excess_groups {
            return;
        }
        if let Some((field, _)) = &self.breakdown_field {
            let subweek = week.breakdown.entry(group.to_owned()).or_default();
            subweek.dated += 1;
            subweek.observed_days |= 1 << weekday;
            if let Some(name) = cell(row, *field) {
                if !subweek.groups.contains_key(name) {
                    if week.breakdown_groups == GROUP_LIMIT {
                        subweek.excess_groups = true;
                    } else {
                        week.breakdown_groups += 1;
                    }
                }
                subweek.observe_group(name, amount, &row.id);
            }
        }
    }

    fn weeks(&self) -> Result<(DatedWeek<'_>, DatedWeek<'_>), &'static str> {
        let mut weeks = self.weeks.iter();
        let (Some((&first_date, first)), Some((&last_date, last))) = (weeks.next(), weeks.next())
        else {
            return Err("Change investigation needs dated observations in two consecutive weeks.");
        };
        if first_date.checked_add_days(Days::new(7)) != Some(last_date) {
            return Err(
                "The most recent observed weeks are separated by a gap. Choose an ordered field with consecutive weeks.",
            );
        }
        Ok(((first_date, first), (last_date, last)))
    }

    pub(super) fn finding(&self) -> Result<Finding, &'static str> {
        let ((first_date, first), (last_date, last)) = self.weeks()?;
        self.finding_for_weeks(first_date, first, last_date, last, None)
    }

    pub(super) fn breakdown_finding(&self) -> Option<Finding> {
        let (_, field) = self.breakdown_field.as_ref()?;
        let ((first_date, first), (last_date, last)) = self.weeks().ok()?;
        let ranked = first.groups.iter().filter_map(|(name, earlier)| {
            let later = last.groups.get(name)?;
            let change = GroupChange::new(
                name,
                Some(earlier),
                Some(later),
                first.eligible.count,
                last.eligible.count,
            );
            Some((change.total().abs(), name))
        });
        let (magnitude, parent) = ranked.max_by(|(left, left_name), (right, right_name)| {
            left.total_cmp(right)
                .then_with(|| right_name.cmp(left_name))
        })?;
        if magnitude == 0.0 {
            return None;
        }
        self.finding_for_weeks(
            first_date,
            first.breakdown.get(parent)?,
            last_date,
            last.breakdown.get(parent)?,
            Some((parent, field)),
        )
        .ok()
    }

    fn finding_for_weeks(
        &self,
        first_date: NaiveDate,
        first: &Week,
        last_date: NaiveDate,
        last: &Week,
        breakdown: Option<(&str, &str)>,
    ) -> Result<Finding, &'static str> {
        if first.excess_groups || last.excess_groups {
            return Err(
                "Change investigation supports up to 128 eligible groups per week. Choose a coarser group field.",
            );
        }
        if first.eligible.count < 2 || last.eligible.count < 2 {
            return Err("Each compared week needs at least two numeric observations with a group.");
        }

        let labels: BTreeSet<&str> = first
            .groups
            .keys()
            .chain(last.groups.keys())
            .map(String::as_str)
            .collect();
        let mut changes: Vec<_> = labels
            .into_iter()
            .map(|label| {
                GroupChange::new(
                    label,
                    first.groups.get(label),
                    last.groups.get(label),
                    first.eligible.count,
                    last.eligible.count,
                )
            })
            .collect();
        let within = changes.iter().map(|change| change.within).sum();
        let mix = changes.iter().map(|change| change.mix).sum();
        changes.sort_by(|left, right| {
            right
                .total()
                .abs()
                .total_cmp(&left.total().abs())
                .then_with(|| left.label.cmp(right.label))
        });
        let overall = GroupChange {
            label: "All eligible groups",
            before: Some(&first.eligible),
            after: Some(&last.eligible),
            within,
            mix,
        };
        let before = first.eligible.mean();
        let after = last.eligible.mean();
        let measure = &self.measure_name;
        let title = breakdown.map_or_else(
            || format!("Change in mean {measure}"),
            |(parent, _)| format!("Change in mean {measure} within {}", preview(parent)),
        );
        let mut finding = Finding::new(
            title,
            format!(
                "Mean {measure} changed from {} to {} from {first_date} to {last_date}. Within-group changes contributed {} and the changing group mix contributed {}.",
                number(before),
                number(after),
                number(within),
                number(mix),
            ),
            WEEKLY_CHANGE_METHOD.to_owned(),
            Verification::Observed,
        )
        .with_stage(Stage::Analyze);
        finding.denominator = Some(first.eligible.count + last.eligible.count);
        if let Some((parent, field)) = breakdown {
            finding.limitations.push(format!(
                "Breakdown by {field} for {}. This was the recurring group with the largest absolute contribution to the overall change. The chart includes only records with a usable breakdown value.",
                preview(parent),
            ));
        }
        finding.limitations.push(format!(
            "Complete scan of {} stored rows, including {} without a usable date. Earlier week: {} of {} records eligible, across {} observed days. Later week: {} of {} records eligible, across {} observed days. Eligibility requires a group and numeric measure.",
            self.scanned,
            self.undated,
            first.eligible.count,
            first.dated,
            first.observed_days.count_ones(),
            last.eligible.count,
            last.dated,
            last.observed_days.count_ones(),
        ));
        finding.limitations.push(
            "Within-group contributions use each group's average share across both weeks. Mix contributions use its average weekly mean. Entering and leaving groups contribute to mix at their one observed mean and appear in the evidence table. The comparison describes observed differences."
                .to_owned(),
        );
        if changes.len() >= TABLE_LIMIT {
            finding.limitations.push(format!(
                "Shows the {} groups with the largest absolute contributions out of {}. Overall contributions include every eligible group.",
                TABLE_LIMIT - 1,
                changes.len(),
            ));
        }
        let mut rows = Vec::new();
        let mut marks = Vec::new();
        for (index, change) in std::iter::once(&overall)
            .chain(&changes)
            .take(TABLE_LIMIT)
            .enumerate()
        {
            let mut examples = Vec::new();
            for summary in [change.before, change.after].into_iter().flatten() {
                if let Some(id) = &summary.example {
                    if !finding.evidence.contains(id) && finding.evidence.len() < EVIDENCE_LIMIT {
                        finding.evidence.push(id.clone());
                    }
                    if finding.evidence.contains(id) {
                        examples.push(id.clone());
                    }
                }
            }
            let mean = |summary: Option<&Measures>| {
                summary.map_or_else(|| "—".to_owned(), |summary| number(summary.mean()))
            };
            let total = |summary: Option<&Measures>| {
                summary
                    .and_then(|summary| Number::from_f64(summary.total()))
                    .map_or_else(|| "—".to_owned(), |total| total.to_string())
            };
            rows.push(vec![
                preview(change.label),
                mean(change.before),
                mean(change.after),
                change.before.map_or(0, |summary| summary.count).to_string(),
                change.after.map_or(0, |summary| summary.count).to_string(),
                number(change.within),
                number(change.mix),
                number(change.total()),
                total(change.before),
                total(change.after),
            ]);
            if let Some((earlier, later)) = change.before.zip(change.after) {
                let Some(mut mark) = ChartMark::numeric(preview(change.label), later.mean()) else {
                    continue;
                };
                mark.comparison = Number::from_f64(earlier.mean());
                mark.count = Some(earlier.count + later.count);
                mark.table_row = Some(index);
                mark.evidence = examples;
                marks.push(mark);
            }
        }
        let mut chart = ChartData::new(ChartKind::Paired, measure.clone(), marks);
        chart.x_label = Some(
            breakdown
                .map_or(self.group_name.as_str(), |(_, field)| field)
                .to_owned(),
        );
        chart.comparison_labels = Some([first_date.to_string(), last_date.to_string()]);
        finding.chart = Some(chart);
        let columns: Vec<_> = CHANGE_COMPARISON_COLUMNS
            .into_iter()
            .chain(CHANGE_COMPARISON_TOTALS)
            .collect();
        finding.data = table(&columns, rows);
        Ok(finding)
    }
}

struct GroupChange<'a> {
    label: &'a str,
    before: Option<&'a Measures>,
    after: Option<&'a Measures>,
    within: f64,
    mix: f64,
}

impl<'a> GroupChange<'a> {
    fn new(
        label: &'a str,
        before: Option<&'a Measures>,
        after: Option<&'a Measures>,
        earlier_count: u64,
        later_count: u64,
    ) -> Self {
        let before_share = before.map_or(0.0, |value| value.count as f64 / earlier_count as f64);
        let after_share = after.map_or(0.0, |value| value.count as f64 / later_count as f64);
        let (within, mix) = match (before, after) {
            (Some(before), Some(after)) => {
                let before = before.mean();
                let after = after.mean();
                (
                    (before_share + after_share) * 0.5 * (after - before),
                    (before + after) * 0.5 * (after_share - before_share),
                )
            }
            (Some(before), None) => (0.0, -before_share * before.mean()),
            (None, Some(after)) => (0.0, after_share * after.mean()),
            (None, None) => (0.0, 0.0),
        };
        Self {
            label,
            before,
            after,
            within,
            mix,
        }
    }

    fn total(&self) -> f64 {
        self.within + self.mix
    }
}

pub(super) fn change_investigation(source: &Source<'_>) -> Result<Vec<Finding>, &'static str> {
    if source.total_rows != Some(source.rows.len() as u64) {
        return Err("Change investigation needs a complete scan to identify the latest weeks.");
    }
    let mut summary = ChangeSummary::new(source.scope, source.dataset)?;
    for row in source.rows {
        summary.observe(row);
    }
    let mut findings = vec![summary.finding()?];
    findings.extend(summary.breakdown_finding());
    Ok(findings)
}

pub(super) fn entity_link_review(source: &Source<'_>) -> Result<Vec<Finding>, &'static str> {
    let mut candidates = relations::resolve(source)?;
    let pair = candidates.iter().find_map(|finding| match &finding.data {
        Some(FindingData::Graph { edges, .. }) => edges.first(),
        _ => None,
    });
    let Some(pair) = pair else {
        return Err("The selected fields yielded no pairs for entity link review.");
    };
    let first = source.rows.iter().find(|row| row.id == pair.from);
    let second = source.rows.iter().find(|row| row.id == pair.to);
    let Some((first, second)) = first.zip(second) else {
        return Err("The candidate pair could not be located in the pinned window.");
    };
    let mut findings = vec![attribute_quality(source)];
    let (comparison, mut neighborhoods) = candidate_context(source, first, second)?;
    findings.append(&mut candidates);
    findings.push(comparison);
    findings.append(&mut neighborhoods);
    Ok(findings)
}

fn attribute_quality(source: &Source<'_>) -> Finding {
    let mut evidence = BTreeSet::new();
    let mut rows = Vec::new();
    for &field in source.fields.iter().take(relations::MAX_RELATION_FIELDS) {
        let mut counts = BTreeMap::new();
        let mut missing = 0;
        let mut too_long = 0;
        for row in source.rows {
            let Some(value) = cell(row, field) else {
                missing += 1;
                if evidence.len() < EVIDENCE_LIMIT {
                    evidence.insert(row.id.clone());
                }
                continue;
            };
            if value.len() > relations::MAX_ATTRIBUTE_BYTES {
                too_long += 1;
                continue;
            }
            let (count, first) = counts
                .entry(value.to_lowercase())
                .or_insert((0_u64, row.id.as_str()));
            *count += 1;
            if *count == 2 && evidence.len() + 2 <= EVIDENCE_LIMIT {
                evidence.insert((*first).to_owned());
                evidence.insert(row.id.clone());
            }
        }
        let repeated = counts.values().filter(|(count, _)| *count > 1).count();
        rows.push(vec![
            preview(&source.dataset.fields[field]),
            missing.to_string(),
            too_long.to_string(),
            repeated.to_string(),
        ]);
    }
    let mut finding = source.finding(
        "Link field quality",
        format!(
            "Checked blank and repeated values across {} records in the analysis window.",
            source.rows.len()
        ),
        "Bounded link field coverage and case-normalized counts v1",
        Verification::Observed,
    );
    finding.evidence = evidence.into_iter().collect();
    finding.data = table(
        &[
            "Field",
            "Blank records",
            "Over value limit",
            "Shared values",
        ],
        rows,
    );
    finding.limitations.push(
        "Repeated values can describe distinct entities or separate records of the same entity. Review the evidence when resolving identity.".to_owned(),
    );
    finding
}

fn comparable(value: Option<&str>) -> Option<String> {
    value
        .filter(|value| value.len() <= relations::MAX_ATTRIBUTE_BYTES)
        .map(str::to_lowercase)
}

fn candidate_context(
    source: &Source<'_>,
    first: &AnalysisRow,
    second: &AnalysisRow,
) -> Result<(Finding, Vec<Finding>), &'static str> {
    let mut shared = BTreeMap::new();
    let mut cells = Vec::new();
    for &field in source.fields.iter().take(relations::MAX_RELATION_FIELDS) {
        let left = cell(first, field);
        let right = cell(second, field);
        let comparison = match (comparable(left), comparable(right)) {
            (Some(a), Some(b)) if a == b => {
                shared.insert(field, a);
                "Shared value"
            }
            (Some(_), Some(_)) => "Different values",
            _ if left.is_none() || right.is_none() => "Missing value",
            _ => "Over comparison limit",
        };
        cells.push(vec![
            preview(&source.dataset.fields[field]),
            left.map_or_else(|| "—".to_owned(), preview),
            right.map_or_else(|| "—".to_owned(), preview),
            comparison.to_owned(),
        ]);
    }
    let mut review = source.finding(
        "Highest-ranked candidate",
        format!(
            "{} and {} share {} comparable fields. Open both records before deciding whether they refer to the same entity.",
            preview(&first.id),
            preview(&second.id),
            shared.len(),
        ),
        "Side-by-side review of the top Jaccard candidate v1",
        Verification::Inferred,
    );
    review.denominator = Some(2);
    review.evidence = vec![first.id.clone(), second.id.clone()];
    review.data = table(&["Field", "First record", "Second record", "Review"], cells);

    let mut neighbors = vec![first.clone(), second.clone()];
    let mut matching = neighbors.len();
    for row in source.rows {
        if row.id != first.id
            && row.id != second.id
            && shared.iter().any(|(&field, value)| {
                comparable(cell(row, field)).is_some_and(|candidate| candidate == *value)
            })
        {
            matching += 1;
            if neighbors.len() < NEIGHBOR_LIMIT {
                neighbors.push(row.clone());
            }
        }
    }
    let local = Source {
        scope: source.scope,
        dataset: source.dataset,
        rows: &neighbors,
        total_rows: Some(neighbors.len() as u64),
        fields: shared.keys().copied().collect(),
    };
    let mut neighborhoods = relations::graph(&local)?;
    for finding in &mut neighborhoods {
        finding.title = "Neighborhood of the highest-ranked pair".to_owned();
        finding.limitations.push(format!(
            "This neighborhood uses {} of {matching} records in the analysis window that share at least one of the pair's matching field values.",
            neighbors.len(),
        ));
    }
    if matches!(
        &source.dataset.key,
        DatasetKey::Bbk {
            session_id: Some(_)
        }
    ) {
        neighborhoods.extend(relations::graph(source)?.into_iter().filter(|finding| {
            matches!(&finding.data, Some(FindingData::Graph { edges, .. })
                if edges.iter().any(|edge| edge.kind == GraphEdgeKind::Recorded))
        }));
    }
    Ok((review, neighborhoods))
}

pub(super) fn model_readiness(source: &Source<'_>) -> Result<Vec<Finding>, &'static str> {
    let target = source
        .field(source.scope.target_field.as_deref())
        .ok_or("Confirm a target field before checking model readiness.")?;
    let group = source.field(source.scope.group_field.as_deref());
    let order = source.field(source.scope.order_field.as_deref());
    if group == Some(target) || order == Some(target) || group.is_some() && group == order {
        return Err("Choose distinct target and holdout fields.");
    }
    if source.rows.is_empty() {
        return Err("Model readiness needs stored records to check target coverage.");
    }

    let mut coverage = [0_u64; 3];
    let mut examples = [Vec::new(), Vec::new(), Vec::new()];
    let mut labels = BTreeSet::new();
    for row in source.rows {
        let bucket = if let Some(label) = cell(row, target) {
            labels.insert(label);
            let group_present = group.is_none_or(|field| cell(row, field).is_some());
            let order_present = order
                .is_none_or(|field| cell(row, field).and_then(history::Order::parse).is_some());
            usize::from(!(group_present && order_present))
        } else {
            2
        };
        coverage[bucket] += 1;
        if examples[bucket].len() < 2 {
            examples[bucket].push(row.id.clone());
        }
    }
    let numeric_target = !labels.is_empty() && labels.iter().all(|label| numeric(label).is_some());
    let leakage = source
        .fields
        .iter()
        .any(|&field| field != target && profile::target_copy(source, field, target));
    let split_hint = if order.is_none() && group.is_none() {
        likely_dependent_field(source, target)
    } else {
        None
    };
    let split = match (order, group, split_hint) {
        (Some(order), Some(group), _) => format!(
            "Both {} and {} were declared for the holdout. Evaluation needs partitions that preserve both boundaries.",
            preview(&source.dataset.fields[order]),
            preview(&source.dataset.fields[group]),
        ),
        (Some(order), None, _) => format!(
            "Use chronological partitions along {}.",
            preview(&source.dataset.fields[order]),
        ),
        (None, Some(group), _) => format!(
            "Keep all observations sharing {} in the same partition.",
            preview(&source.dataset.fields[group]),
        ),
        (None, None, Some((field, role))) => format!(
            "Observations may share a {role} boundary in {}. Confirm the holdout role before evaluating independent rows.",
            preview(field),
        ),
        (None, None, None) => {
            "Record-ID splitting assumes observations represent independent cases.".to_owned()
        }
    };
    let mut readiness = source.finding(
        "Target coverage and holdout",
        format!(
            "Target {} is present on {} of {} scanned records. {split}",
            preview(&source.dataset.fields[target]),
            coverage[0] + coverage[1],
            source.rows.len(),
        ),
        "Target and selected split-key coverage v1",
        Verification::Observed,
    );
    let categories = [
        "Target and split keys present",
        "Target present, split key missing or invalid",
        "Target missing",
    ];
    let mut marks = Vec::new();
    let mut rows = Vec::new();
    for (index, category) in categories.into_iter().enumerate() {
        let count = coverage[index];
        let mut mark = ChartMark::new(category, Number::from(count));
        mark.table_row = Some(index);
        mark.count = Some(count);
        mark.evidence.clone_from(&examples[index]);
        readiness.evidence.extend(examples[index].iter().cloned());
        marks.push(mark);
        rows.push(vec![category.to_owned(), count.to_string()]);
    }
    readiness.chart = Some(ChartData::new(ChartKind::Bars, "records", marks));
    readiness.data = table(&["Population", "Records"], rows);
    readiness.limitations.push(
        "Check feature availability at prediction time as well as the exact target-copy screen in Data quality."
            .to_owned(),
    );

    let mut findings = vec![readiness];
    let cutoff_check = order.and_then(|cutoff| future_features(source, cutoff, target, group));
    let unavailable = cutoff_check.is_some();
    findings.extend(cutoff_check);
    let evaluation = if leakage {
        Err(
            "The quality check found an exact copy of the target. Review the candidate fields before evaluating.",
        )
    } else if unavailable {
        Err("A selected field is recorded after the time cutoff. Exclude it before evaluating.")
    } else if group.is_some() && order.is_some() {
        Err("Evaluation requires a holdout that preserves both time and entity boundaries.")
    } else if split_hint.is_some() {
        Err("Choose a group or ordered holdout field for potentially dependent observations.")
    } else if numeric_target && (group.is_some() || order.is_some()) {
        Err("Numeric evaluation needs support for the declared group or time holdout.")
    } else {
        oracle::prediction(source)
    };
    match evaluation {
        Ok(mut results) => findings.append(&mut results),
        Err(reason) => findings.push(Finding::new(
            "Evaluation eligibility".to_owned(),
            reason.to_owned(),
            "Scope-aware Oracle qualification v1".to_owned(),
            Verification::Unsupported,
        )),
    }
    Ok(findings)
}

/// Screen timestamp features against the declared prediction clock. A column
/// with inconsistent values needs a different check: this one requires every
/// populated value to have a usable, later date and matched cutoff.
fn future_features(
    source: &Source<'_>,
    cutoff: usize,
    target: usize,
    group: Option<usize>,
) -> Option<Finding> {
    let mut rows = Vec::new();
    let mut marks = Vec::new();
    let mut chart_field = None;
    let mut evidence = BTreeSet::new();
    let mut count = 0;
    for field in source
        .fields
        .iter()
        .copied()
        .filter(|field| *field != cutoff && *field != target && Some(*field) != group)
    {
        let mut observed = BTreeMap::<&str, (u64, u64)>::new();
        let mut populated = 0;
        let mut future = 0;
        let mut first_example = None;
        for row in source.rows {
            let value = cell(row, field);
            let after_cutoff = value
                .and_then(history::date_time)
                .zip(cell(row, cutoff).and_then(history::date_time))
                .is_some_and(|(value, cutoff)| value > cutoff);
            populated += u64::from(value.is_some());
            future += u64::from(after_cutoff);
            if after_cutoff {
                first_example.get_or_insert(&row.id);
            }
            if let Some(label) = cell(row, target) {
                let (present, total) = observed.entry(label).or_default();
                *total += 1;
                *present += u64::from(value.is_some());
            }
        }
        if populated == 0 || future != populated {
            continue;
        }
        count += 1;
        if rows.len() >= TABLE_LIMIT {
            continue;
        }
        let field = preview(&source.dataset.fields[field]);
        let charted = chart_field.is_none();
        if charted {
            chart_field = Some(field.clone());
        }
        let summary = |label: &str, present: u64, total: u64| {
            vec![
                field.clone(),
                label.to_owned(),
                present.to_string(),
                total.to_string(),
                future.to_string(),
            ]
        };
        rows.push(summary(
            "All scanned rows",
            populated,
            source.rows.len() as u64,
        ));
        for (label, (present, total)) in observed.into_iter().take(TABLE_LIMIT - rows.len()) {
            if charted {
                let percent = 100.0 * present as f64 / total as f64;
                if let Some(mut mark) = ChartMark::numeric(preview(label), percent) {
                    mark.count = Some(present);
                    mark.denominator = Some(total);
                    mark.table_row = Some(rows.len());
                    marks.push(mark);
                }
            }
            rows.push(summary(&preview(label), present, total));
        }
        if let Some(id) = first_example.filter(|_| evidence.len() < EVIDENCE_LIMIT) {
            evidence.insert(id.clone());
        }
    }
    if count == 0 {
        return None;
    }
    let mut finding = source.finding(
        "Features unavailable at prediction time",
        format!(
            "{count} selected fields contain populated dates exclusively after {} on the scanned rows. Exclude these fields before evaluating a model at that cutoff.",
            preview(&source.dataset.fields[cutoff])
        ),
        "Observed feature availability against the declared time cutoff v1",
        Verification::Observed,
    );
    finding.evidence = evidence.into_iter().collect();
    finding.data = table(
        &[
            "Feature",
            "Target value",
            "Populated",
            "Records",
            "After cutoff (all scanned)",
        ],
        rows,
    );
    if let Some(field) = chart_field.filter(|_| !marks.is_empty()) {
        let mut chart = ChartData::new(ChartKind::Bars, format!("{field} populated (%)"), marks);
        chart.x_label = Some("Target value".to_owned());
        finding.chart = Some(chart);
    }
    finding.limitations.push(
        "Uses the selected order field as the prediction cutoff. This screen only checks fully parseable date features on the scanned rows and does not establish availability of the remaining fields."
            .to_owned(),
    );
    Some(finding)
}

fn likely_dependent_field<'a>(
    source: &'a Source<'_>,
    target: usize,
) -> Option<(&'a str, &'static str)> {
    for (index, name) in source.dataset.fields.iter().enumerate() {
        if index == target {
            continue;
        }
        let has_word = |words: &[&str]| {
            name.split(|character: char| !character.is_ascii_alphanumeric())
                .any(|piece| words.iter().any(|word| piece.eq_ignore_ascii_case(word)))
        };
        let date = has_word(&["date", "time", "timestamp", "week"]);
        let sequence = has_word(&["sequence", "turn"]);
        if date || sequence {
            let mut first = None;
            let mut varied = false;
            let mut ordered = 0;
            for value in source.rows.iter().filter_map(|row| cell(row, index)) {
                let Some(value) = history::Order::parse(value).filter(|order| match order {
                    history::Order::Time(_) => date,
                    history::Order::Integer(_) => sequence,
                }) else {
                    continue;
                };
                ordered += 1;
                varied |= value != *first.get_or_insert(value);
            }
            if varied && ordered >= source.rows.len().div_ceil(2) {
                return Some((name, "time or sequence"));
            }
        }
        if has_word(&[
            "id", "entity", "actor", "account", "device", "sensor", "customer",
        ]) {
            let mut seen = BTreeSet::new();
            let mut repeated = false;
            for value in source.rows.iter().filter_map(|row| cell(row, index)) {
                repeated |= !seen.insert(value);
                if repeated && seen.len() >= 2 {
                    return Some((name, "shared-entity"));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::identify_findings;
    use crate::analysis::run_stage;
    use fleetworks_contracts::analysis::CoverageMethod;
    use fleetworks_contracts::analysis::Lens;
    use fleetworks_contracts::analysis::StageStatus;

    fn fixture(fields: &[&str]) -> (DatasetRef, AnalysisScope) {
        let dataset = DatasetRef::new(
            DatasetKey::Csv {
                id: "data".to_owned(),
            },
            "Sample data".to_owned(),
            "revision".to_owned(),
            fields.iter().map(|field| (*field).to_owned()).collect(),
        );
        let scope = AnalysisScope::new(dataset.key.clone(), dataset.revision.clone());
        (dataset, scope)
    }

    fn row(id: u64, cells: &[&str]) -> AnalysisRow {
        AnalysisRow::new(
            format!("csv/{id}"),
            cells.iter().map(|cell| Some((*cell).to_owned())).collect(),
        )
    }

    #[test]
    fn change_investigation_decomposes_matched_weeks_and_replays_persisted_marks() {
        let (dataset, mut scope) = fixture(&["event_date", "carrier", "delivery_minutes"]);
        scope.order_field = Some("event_date".to_owned());
        scope.group_field = Some("carrier".to_owned());
        scope.target_field = Some("delivery_minutes".to_owned());
        let rows = [
            row(0, &["2026-08-03", "Atlas", "99"]),
            row(1, &["2026-08-25", "Atlas", "20"]),
            row(2, &["2026-08-17", "Atlas", "10"]),
            row(3, &["2026-08-26", "Boreal", "40"]),
            row(4, &["2026-08-18", "Atlas", "10"]),
            row(5, &["2026-08-19", "Boreal", "30"]),
            row(6, &["2026-08-27", "Boreal", "40"]),
            row(7, &["2026-08-28", "Boreal", ""]),
            row(8, &["", "Boreal", "300"]),
        ];
        let run = |stage, upstream: &[Finding]| {
            run_stage(
                stage,
                Lens::ChangeInvestigation,
                &scope,
                &dataset,
                &rows,
                Some(rows.len() as u64),
                upstream,
            )
        };
        let mut analysis = run(Stage::Analyze, &[]);
        assert_eq!(analysis.receipt.status, StageStatus::Complete);
        let coverage = analysis.receipt.coverage.expect("observed source coverage");
        assert_eq!(coverage.method, CoverageMethod::Window);
        assert_eq!(coverage.rows_examined, rows.len() as u64);
        identify_findings("change-1", &mut analysis.findings).unwrap();
        let finding = &analysis.findings[0];
        let stable_id = finding.id.clone();
        let mut recomputed = run(Stage::Analyze, &[]).findings;
        identify_findings("change-1", &mut recomputed).unwrap();
        assert_eq!(recomputed[0].id, stable_id);
        let mut another_run = run(Stage::Analyze, &[]).findings;
        identify_findings("change-2", &mut another_run).unwrap();
        assert_ne!(another_run[0].id, stable_id);
        assert_eq!(finding.denominator, Some(6));
        let Some(FindingData::Table { rows, .. }) = &finding.data else {
            panic!("change investigation should present the paired values and contributions");
        };
        assert_eq!(
            rows[0],
            [
                "All eligible groups",
                "16.667",
                "33.333",
                "3",
                "3",
                "10.000",
                "6.667",
                "16.667",
                "50.0",
                "100.0",
            ]
        );
        let persisted = serde_json::to_string(&analysis.findings).expect("serialize findings");
        let mut reloaded: Vec<Finding> =
            serde_json::from_str(&persisted).expect("read saved findings");
        assert_eq!(
            run(Stage::Verify, &reloaded).receipt.status,
            StageStatus::Complete
        );
        let mut tampered = reloaded.clone();
        let Some(FindingData::Table { rows, .. }) = &mut tampered[0].data else {
            panic!("the stored comparison should have a structured table");
        };
        rows[0][CHANGE_COMPARISON_COLUMNS.len()] = "49.0".to_owned();
        assert_eq!(
            run(Stage::Verify, &tampered).receipt.status,
            StageStatus::Failed
        );
        let Some(FindingData::Table { columns, rows }) = &mut reloaded[0].data else {
            panic!("the stored comparison should have a structured table");
        };
        columns.truncate(CHANGE_COMPARISON_COLUMNS.len());
        for row in rows {
            row.truncate(CHANGE_COMPARISON_COLUMNS.len());
        }
        assert_eq!(
            run(Stage::Verify, &reloaded).receipt.status,
            StageStatus::Complete
        );
        reloaded[0].chart.as_mut().expect("paired chart").x_label = None;
        assert_eq!(
            run(Stage::Verify, &reloaded).receipt.status,
            StageStatus::Failed
        );
        reloaded[0].id = None;
        assert_eq!(
            run(Stage::Verify, &reloaded).receipt.status,
            StageStatus::Complete
        );
        reloaded[0]
            .chart
            .as_mut()
            .expect("legacy paired chart")
            .marks[0]
            .evidence
            .push("another-revision".to_owned());
        assert_eq!(
            run(Stage::Verify, &reloaded).receipt.status,
            StageStatus::Failed
        );
    }

    #[test]
    fn a_gap_between_observed_weeks_cannot_publish_change_investigation() {
        let (dataset, mut scope) = fixture(&["event_date", "vendor", "amount"]);
        scope.order_field = Some("event_date".to_owned());
        scope.group_field = Some("vendor".to_owned());
        scope.target_field = Some("amount".to_owned());
        let rows = [
            row(0, &["2026-08-10", "A", "9"]),
            row(1, &["2026-08-10", "B", "6"]),
            row(2, &["2026-08-24", "A", "2"]),
            row(3, &["2026-08-24", "B", "7"]),
        ];
        let run = |stage, upstream: &[Finding]| {
            run_stage(
                stage,
                Lens::ChangeInvestigation,
                &scope,
                &dataset,
                &rows,
                Some(rows.len() as u64),
                upstream,
            )
        };
        let extracted = run(Stage::Extract, &[]);
        let analyzed = run(Stage::Analyze, &[]);
        assert_eq!(analyzed.receipt.status, StageStatus::Skipped);
        assert_eq!(
            run(Stage::Verify, &extracted.findings).receipt.status,
            StageStatus::Failed
        );
        let stale_verification = Finding::new(
            "Prior verification".to_owned(),
            String::new(),
            String::new(),
            Verification::Verified,
        )
        .with_stage(Stage::Verify);
        assert_eq!(
            run(Stage::Publish, &[stale_verification]).receipt.status,
            StageStatus::Failed
        );
    }

    #[test]
    fn entity_link_review_distinguishes_the_candidate_from_its_shared_neighborhood() {
        let (dataset, scope) = fixture(&["vendor_code", "city", "name"]);
        let rows = [
            row(0, &["N-2", "Norfolk", "Harbor Transit"]),
            row(1, &["N-2", "Norfolk", "Harbor Transit LLC"]),
            row(2, &["N-3", "Norfolk", "Coastal Transit"]),
        ];
        let output = run_stage(
            Stage::Analyze,
            Lens::EntityLinkReview,
            &scope,
            &dataset,
            &rows,
            Some(rows.len() as u64),
            &[],
        );
        let candidate = output
            .findings
            .iter()
            .find(|finding| finding.title == "Highest-ranked candidate")
            .expect("side-by-side comparison");
        assert_eq!(candidate.verification, Verification::Inferred);
        assert_eq!(candidate.evidence, ["csv/0", "csv/1"]);
        let graph = output
            .findings
            .iter()
            .find(|finding| finding.title == "Neighborhood of the highest-ranked pair")
            .expect("focused neighborhood");
        let Some(FindingData::Graph { edges, .. }) = &graph.data else {
            panic!("the neighborhood should carry typed shared-attribute edges");
        };
        assert!(edges
            .iter()
            .all(|edge| edge.kind == GraphEdgeKind::SharedAttribute));
        assert!(graph.evidence.contains(&"csv/2".to_owned()));
    }

    #[test]
    fn temporal_model_readiness_compares_a_valid_baseline_until_a_target_copy_is_selected() {
        let (dataset, mut scope) = fixture(&["sequence", "outcome", "leaked_outcome"]);
        scope.order_field = Some("sequence".to_owned());
        scope.target_field = Some("outcome".to_owned());
        scope.fields = vec!["sequence".to_owned()];
        let rows: Vec<_> = (0..60)
            .map(|index| {
                let label = if index % 2 == 0 { "clear" } else { "late" };
                row(index, &[&index.to_string(), label, label])
            })
            .collect();
        let run = |scope: &AnalysisScope| {
            run_stage(
                Stage::Analyze,
                Lens::ModelReadiness,
                scope,
                &dataset,
                &rows,
                Some(rows.len() as u64),
                &[],
            )
        };
        let evaluated = run(&scope);
        assert!(evaluated
            .findings
            .iter()
            .any(|finding| finding.title == "Held-out majority baseline"));
        scope.fields.push("leaked_outcome".to_owned());
        let gated = run(&scope);
        assert!(gated.findings.iter().any(|finding| {
            finding.verification == Verification::Unsupported
                && finding.detail.contains("exact copy")
        }));
        assert!(gated
            .findings
            .iter()
            .all(|finding| finding.title != "Held-out majority baseline"));
    }
}
