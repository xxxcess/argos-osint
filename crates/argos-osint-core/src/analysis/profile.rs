use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::Verification;
use serde_json::Number;

use super::cell;
use super::history::date_time;
use super::number;
use super::numeric;
use super::pca;
use super::preview;
use super::table;
use super::Source;
use super::EVIDENCE_LIMIT;
use super::TABLE_LIMIT;

const MAX_DISTINCT: usize = 256;
const MAX_GROUPS: usize = 128;
const MAX_CATEGORIES: usize = 8;

pub(super) fn extract(source: &Source<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut distributions = Vec::new();
    for fields in source.fields.chunks(TABLE_LIMIT) {
        let mut evidence = BTreeSet::new();
        let columns = fields
            .iter()
            .map(|&field| {
                let mut distinct = BTreeMap::new();
                let mut values = Vec::new();
                let mut dates = 0;
                let mut booleans = 0;
                let mut present = 0;
                let mut capped = false;
                for row in source.rows {
                    let Some(value) = cell(row, field) else {
                        continue;
                    };
                    present += 1;
                    if let Some(value) = numeric(value) {
                        values.push(value);
                    } else if date_time(value).is_some() {
                        dates += 1;
                    } else if value.eq_ignore_ascii_case("true")
                        || value.eq_ignore_ascii_case("false")
                    {
                        booleans += 1;
                    }
                    if distinct.len() < MAX_DISTINCT || distinct.contains_key(value) {
                        *distinct.entry(value).or_insert(0usize) += 1;
                    } else {
                        capped = true;
                    }
                    if evidence.len() < EVIDENCE_LIMIT {
                        evidence.insert(row.id.clone());
                    }
                }
                let profile = if present == 0 {
                    ("Empty", String::new())
                } else if values.len() == present {
                    ("Numeric", distribution(&values))
                } else if dates == present {
                    ("Date / time", "Explicit order candidate".to_owned())
                } else if booleans == present {
                    ("Boolean", frequency(&distinct, capped))
                } else if dates + booleans + values.len() > 0 {
                    ("Mixed", frequency(&distinct, capped))
                } else {
                    ("Text", frequency(&distinct, capped))
                };
                let missing = source.rows.len() - present;
                let diversity = if capped {
                    format!(">{MAX_DISTINCT}")
                } else {
                    distinct.len().to_string()
                };
                let interpretation =
                    if !capped && missing == 0 && distinct.len() > 1 && distinct.len() == present {
                        "Unique in window"
                    } else if !capped
                        && (2..=32).contains(&distinct.len())
                        && distinct.len() < present
                    {
                        "Group candidate"
                    } else {
                        ""
                    };
                let name = &source.dataset.fields[field];
                if distributions.len() < TABLE_LIMIT && !identifier(name) {
                    let chart = if values.len() == present && present >= 2 {
                        let observations = source.rows.iter().filter_map(|row| {
                            let value = cell(row, field).and_then(numeric)?;
                            Some((value, 1, row.id.as_str()))
                        });
                        histogram(name, observations, present as u64)
                    } else if !capped && dates == 0 && values.is_empty() {
                        let ranked = ranked_categories(&distinct);
                        let categories =
                            ranked
                                .into_iter()
                                .take(MAX_CATEGORIES)
                                .map(|(&value, &count)| {
                                    let evidence = source
                                        .rows
                                        .iter()
                                        .find(|row| cell(row, field) == Some(value))
                                        .map(|row| row.id.as_str());
                                    (value, count as u64, evidence)
                                });
                        category_chart(categories, present as u64, distinct.len())
                    } else {
                        None
                    };
                    if let Some(chart) = chart {
                        let finding = source.finding(
                            &format!("Distribution of {}", preview(name)),
                            format!("{present} populated values in the source window."),
                            "Exact window distribution v1",
                            Verification::Observed,
                        );
                        distributions.push(distribution_finding(finding, chart));
                    }
                }
                vec![
                    preview(&source.dataset.fields[field]),
                    profile.0.to_owned(),
                    missing.to_string(),
                    diversity,
                    profile.1,
                    interpretation.to_owned(),
                ]
            })
            .collect();
        let mut finding = source.finding(
            "Column profile",
            format!("Profiled {} fields over the source window.", fields.len()),
            "Full-window type and frequency profile v1",
            Verification::Observed,
        );
        finding.data = table(
            &[
                "Field",
                "Type",
                "Missing",
                "Distinct",
                "Distribution",
                "Interpretation",
            ],
            columns,
        );
        finding.evidence = evidence.into_iter().collect();
        finding.limitations.push(format!("Distinct values are counted exactly through {MAX_DISTINCT}. Whitespace-only cells count as missing."));
        findings.push(finding);
    }
    findings.extend(distributions);
    findings
}

pub(super) fn identifier(field: &str) -> bool {
    field
        .split(|character: char| !character.is_ascii_alphanumeric())
        .any(|part| {
            ["id", "identifier", "uuid", "guid", "key"]
                .iter()
                .any(|name| part.eq_ignore_ascii_case(name))
        })
}

pub(super) fn histogram<'a>(
    field: &str,
    values: impl Iterator<Item = (f64, u64, &'a str)> + Clone,
    present: u64,
) -> Option<ChartData> {
    let (min, max) = values.clone().fold(
        (f64::INFINITY, f64::NEG_INFINITY),
        |(min, max), (value, _, _)| (min.min(value), max.max(value)),
    );
    if min >= max {
        return None;
    }
    let step = (max - min) / 4.0;
    let boundaries = [min, min + step, min + 2.0 * step, min + 3.0 * step, max];
    if boundaries.windows(2).any(|pair| pair[0] >= pair[1]) {
        return None;
    }
    let mut counts = [0_u64; 4];
    let mut examples = [None; 4];
    for (value, count, row_id) in values {
        let index = boundaries[1..4].partition_point(|boundary| value >= *boundary);
        counts[index] += count;
        examples[index].get_or_insert(row_id);
    }
    // Keep familiar formatting only when the printed boundary can be used
    // to reproduce membership in the saved interval.
    let boundary_label = |value: f64| {
        let label = number(value);
        if label.parse::<f64>().ok() == Some(value) {
            label
        } else {
            format!("{value:?}")
        }
    };
    let marks = boundaries
        .windows(2)
        .enumerate()
        .map(|(index, pair)| {
            let [lower, upper] = [pair[0], pair[1]];
            let mut mark = ChartMark::new(
                format!(
                    "[{}, {}{}",
                    boundary_label(lower),
                    boundary_label(upper),
                    if index == 3 { "]" } else { ")" },
                ),
                counts[index].into(),
            );
            mark.bounds = Some([Number::from_f64(lower)?, Number::from_f64(upper)?]);
            mark.count = Some(counts[index]);
            mark.denominator = Some(present);
            mark.evidence.extend(examples[index].map(str::to_owned));
            Some(mark)
        })
        .collect::<Option<Vec<_>>>()?;
    let mut chart = ChartData::new(ChartKind::Histogram, "Records", marks);
    chart.x_label = Some(preview(field));
    Some(chart)
}

pub(super) fn category_chart<'a>(
    values: impl IntoIterator<Item = (&'a str, u64, Option<&'a str>)>,
    present: u64,
    distinct: usize,
) -> Option<ChartData> {
    if distinct < 2 || (distinct as u64) >= present {
        return None;
    }
    let mut ranked: Vec<_> = values.into_iter().collect();
    ranked.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(right.0)));
    let mut marks: Vec<_> = ranked
        .into_iter()
        .take(MAX_CATEGORIES)
        .map(|(label, count, row_id)| {
            let mut mark = ChartMark::new(preview(label), count.into());
            mark.count = Some(count);
            mark.denominator = Some(present);
            mark.evidence.extend(row_id.map(str::to_owned));
            mark
        })
        .collect();
    // Distinct values can have the same shortened or sanitized preview.
    // Prefix every displayed row in that case so a literal prefix in the
    // source cannot collide with a generated label.
    let mut seen = BTreeSet::new();
    if marks.iter().any(|mark| !seen.insert(mark.label.as_str())) {
        for (index, mark) in marks.iter_mut().enumerate() {
            mark.label = format!("{}. {}", index + 1, mark.label);
        }
    }
    Some(ChartData::new(ChartKind::Bars, "Records", marks))
}

pub(super) fn distribution_finding(mut finding: Finding, mut chart: ChartData) -> Finding {
    let mut rows = Vec::with_capacity(chart.marks.len());
    for (index, mark) in chart.marks.iter_mut().enumerate() {
        mark.table_row = Some(index);
        finding.evidence.extend(mark.evidence.iter().cloned());
        rows.push(vec![mark.label.clone(), mark.value.to_string()]);
    }
    finding.denominator = chart.marks.first().and_then(|mark| mark.denominator);
    if chart.kind == ChartKind::Bars {
        finding.limitations.push(format!(
            "At most {MAX_CATEGORIES} categories are displayed by count."
        ));
    } else {
        finding.limitations.push(
            "Bins include their lower boundary. The last bin also includes its upper boundary."
                .to_owned(),
        );
    }
    finding.data = table(&["Range or category", "Records"], rows);
    finding.chart = Some(chart);
    finding
}

fn distribution(values: &[f64]) -> String {
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    if min == max {
        return format!("{} throughout", number(min));
    }
    let mut bins = [0; 4];
    for value in values {
        let bin = (4.0 * (value - min) / (max - min)) as usize;
        bins[bin.min(3)] += 1;
    }
    format!(
        "{}–{}, mean {}, four equal-width bin counts {}/{}/{}/{}",
        number(min),
        number(max),
        number(mean),
        bins[0],
        bins[1],
        bins[2],
        bins[3]
    )
}

fn frequency(distinct: &BTreeMap<&str, usize>, capped: bool) -> String {
    if capped {
        return "High cardinality".to_owned();
    }
    ranked_categories(distinct)
        .into_iter()
        .take(2)
        .map(|(value, count)| format!("{} × {count}", preview(value)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn ranked_categories<'a>(distinct: &'a BTreeMap<&str, usize>) -> Vec<(&'a &'a str, &'a usize)> {
    let mut ranked: Vec<_> = distinct.iter().collect();
    ranked.sort_by(|(left, a), (right, b)| b.cmp(a).then_with(|| left.cmp(right)));
    ranked
}

pub(super) fn vet(source: &Source<'_>) -> Vec<Finding> {
    let mut seen = BTreeMap::new();
    let mut repeated = 0;
    let mut missing = 0;
    let mut evidence = BTreeSet::new();
    let mut rows = Vec::new();
    let mut by_field = vec![(0_u64, None); source.fields.len()];
    for row in source.rows {
        let values: Vec<_> = source
            .fields
            .iter()
            .map(|&field| cell(row, field))
            .collect();
        let blanks = values.iter().filter(|value| value.is_none()).count();
        if blanks > 0 {
            missing += 1;
            for ((count, example), value) in by_field.iter_mut().zip(&values) {
                if value.is_none() {
                    *count += 1;
                    example.get_or_insert(row.id.as_str());
                }
            }
            if evidence.len() < EVIDENCE_LIMIT {
                evidence.insert(row.id.clone());
            }
            if rows.len() < TABLE_LIMIT {
                rows.push(vec![preview(&row.id), format!("{blanks} missing cells")]);
            }
        }
        if blanks == values.len() {
            continue;
        }
        match seen.entry(values) {
            std::collections::btree_map::Entry::Occupied(entry) => {
                repeated += 1;
                let first_id: &&str = entry.get();
                if evidence.len() < EVIDENCE_LIMIT - 1 {
                    evidence.insert((*first_id).to_owned());
                    evidence.insert(row.id.clone());
                }
                if rows.len() < TABLE_LIMIT {
                    rows.push(vec![
                        preview(&row.id),
                        format!("Matches selected values of {}", preview(first_id)),
                    ]);
                }
            }
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(row.id.as_str());
            }
        }
    }
    let mut quality = source.finding("Missingness and duplicates", format!("{missing} rows have missing selected cells. {repeated} rows repeat selected values of an earlier row."), "Trimmed exact row comparison v1", Verification::Observed);
    quality.evidence = evidence.into_iter().collect();
    quality.data = table(&["Row", "Review"], rows);
    quality.limitations.push(
        "A repeated row can be a valid observation. The source remains unchanged.".to_owned(),
    );
    let mut findings = vec![quality];
    if !source.rows.is_empty() {
        let field_count = source.fields.len();
        let scanned = source.rows.len() as u64;
        let mut ranked: Vec<_> = source.fields.iter().zip(by_field).collect();
        ranked.sort_by_key(|&(&field, (count, _))| (Reverse(count), field));
        let mut finding = source.finding(
            "Missing values by field",
            format!("Checked {field_count} selected fields across {scanned} records."),
            "Trimmed cell presence v1",
            Verification::Observed,
        );
        let mut marks = Vec::new();
        let mut rows = Vec::new();
        for (&field, (count, example)) in ranked.into_iter().take(TABLE_LIMIT) {
            let label = preview(&source.dataset.fields[field]);
            let row = rows.len();
            let mut mark = missingness_mark(label.clone(), count, scanned, row);
            if let Some(example) = example.filter(|_| finding.evidence.len() < EVIDENCE_LIMIT) {
                mark.evidence.push(example.to_owned());
                if !finding.evidence.iter().any(|id| id == example) {
                    finding.evidence.push(example.to_owned());
                }
            }
            marks.push(mark);
            rows.push(vec![label, count.to_string(), scanned.to_string()]);
        }
        if field_count > TABLE_LIMIT {
            finding.limitations.push(format!(
                "Displays the {TABLE_LIMIT} fields with the highest missing counts."
            ));
        }
        finding.data = table(&["Field", "Missing", "Scanned"], rows);
        finding.chart = Some(ChartData::new(ChartKind::Bars, "Missing (%)", marks));
        findings.push(finding);
    }
    if let Some(fields) = column_quality(source) {
        findings.push(fields);
    }
    if let Some(target) = source.field(source.scope.target_field.as_deref()) {
        let copies: Vec<_> = source
            .fields
            .iter()
            .copied()
            .filter(|field| *field != target && target_copy(source, *field, target))
            .collect();
        if !copies.is_empty() {
            let mut leakage = source.finding(
                "Possible target leakage",
                format!(
                    "{} columns repeat every observed target value.",
                    copies.len()
                ),
                "Exact target-copy screening v1",
                Verification::Inferred,
            );
            leakage.data = table(
                &["Review field"],
                copies
                    .iter()
                    .take(TABLE_LIMIT)
                    .map(|&field| vec![preview(&source.dataset.fields[field])])
                    .collect(),
            );
            leakage.evidence = source
                .rows
                .iter()
                .filter(|row| cell(row, target).is_some())
                .take(EVIDENCE_LIMIT)
                .map(|row| row.id.clone())
                .collect();
            leakage.limitations.push(
                "Exact copies are one leakage check. Review timing and meaning before modeling."
                    .to_owned(),
            );
            findings.push(leakage);
        }
    }
    findings
}

pub(super) fn missingness_mark(label: String, count: u64, scanned: u64, row: usize) -> ChartMark {
    let share = (count as f64 / scanned as f64) * 100.0;
    let mut mark = ChartMark::numeric(label, share).expect("nonempty source has a finite ratio");
    mark.count = Some(count);
    mark.denominator = Some(scanned);
    mark.table_row = Some(row);
    mark
}

fn column_quality(source: &Source<'_>) -> Option<Finding> {
    if source.rows.is_empty() {
        return None;
    }
    let mut seen = BTreeMap::new();
    let mut flags = Vec::new();
    let mut evidence = BTreeSet::new();
    for &field in &source.fields {
        let mut distinct = BTreeSet::new();
        let values: Vec<_> = source.rows.iter().map(|row| cell(row, field)).collect();
        let mut nonblank = 0;
        for value in values.iter().flatten() {
            nonblank += 1;
            if distinct.len() <= MAX_DISTINCT {
                distinct.insert(*value);
            }
        }
        let other = if nonblank > 0 {
            match seen.entry(values) {
                std::collections::btree_map::Entry::Occupied(entry) => Some(*entry.get()),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(field);
                    None
                }
            }
        } else {
            None
        };
        let reason = match (other, distinct.len()) {
            (Some(other), _) => Some(format!(
                "Repeats {}",
                preview(&source.dataset.fields[other])
            )),
            (_, 0) => Some("All values are missing".to_owned()),
            (_, 1) => Some("One observed value".to_owned()),
            (_, count) if count > MAX_DISTINCT || nonblank >= 24 && count * 5 >= nonblank * 4 => {
                Some("High cardinality".to_owned())
            }
            _ => None,
        };
        if let Some(reason) = reason {
            flags.push(vec![
                preview(&source.dataset.fields[field]),
                reason,
                nonblank.to_string(),
            ]);
            if evidence.len() < EVIDENCE_LIMIT {
                if let Some(row) = source.rows.iter().find(|row| cell(row, field).is_some()) {
                    evidence.insert(row.id.clone());
                }
            }
        }
    }
    if flags.is_empty() {
        return None;
    }
    let mut finding = source.finding(
        "Field review",
        format!(
            "{} fields are empty, low-variation, redundant or high-cardinality in this window.",
            flags.len()
        ),
        "Bounded cardinality and complete-window column equality v1",
        Verification::Observed,
    );
    finding.evidence = evidence.into_iter().collect();
    finding.data = table(
        &["Field", "Review", "Present"],
        flags.into_iter().take(TABLE_LIMIT).collect(),
    );
    Some(finding)
}

pub(super) fn target_copy(source: &Source<'_>, field: usize, target: usize) -> bool {
    let mut compared = 0;
    let mut first_label = None;
    let mut has_variation = false;
    for row in source.rows {
        let Some(label) = cell(row, target) else {
            continue;
        };
        if cell(row, field) != Some(label) {
            return false;
        }
        if let Some(first) = first_label {
            has_variation |= first != label;
        } else {
            first_label = Some(label);
        }
        compared += 1;
    }
    compared >= 4 && has_variation
}

pub(super) fn features(source: &Source<'_>) -> Result<Vec<Finding>, &'static str> {
    let features = normalized_features(source);
    if features.is_empty() {
        return Err("Select a varying numeric field with at least two nonblank observations to preview normalized features.");
    }
    let mut columns = vec!["Row"];
    columns.extend(
        features
            .iter()
            .map(|&(field, _, _)| source.dataset.fields[field].as_str()),
    );
    let mut evidence = Vec::new();
    let data = source
        .rows
        .iter()
        .filter(|row| {
            features
                .iter()
                .any(|&(field, _, _)| cell(row, field).is_some())
        })
        .take(EVIDENCE_LIMIT)
        .map(|row| {
            evidence.push(row.id.clone());
            let mut cells = vec![preview(&row.id)];
            cells.extend(features.iter().map(|&(field, mean, deviation)| {
                cell(row, field)
                    .and_then(numeric)
                    .map_or_else(String::new, |value| number((value - mean) / deviation))
            }));
            cells
        })
        .collect();
    let mut finding = source.finding(
        "Normalized feature preview",
        format!(
            "Standardized {} varying numeric fields for exploration.",
            features.len()
        ),
        "Population z-score v1",
        Verification::Observed,
    );
    finding.data = table(&columns, data);
    finding.evidence = evidence;
    finding.limitations.push("This preview uses the source window. A predictive model must fit scaling on its training partition.".to_owned());
    let mut findings = vec![finding];
    let mut projection =
        pca::Projection::new(source.scope, source.dataset, source.fields.iter().copied());
    for row in source.rows {
        projection.observe(row);
    }
    findings.extend(projection.finding(
        source.dataset,
        source.rows.len() as u64,
        source.total_rows,
    ));
    Ok(findings)
}

pub(super) fn legacy_projection(source: &Source<'_>) -> Option<Finding> {
    let fields: Vec<_> = normalized_features(source)
        .into_iter()
        .map(|(field, _, _)| field)
        .collect();
    pca::legacy_first_component(source, &fields).map(|finding| finding.with_stage(Stage::Analyze))
}

fn normalized_features(source: &Source<'_>) -> Vec<(usize, f64, f64)> {
    let mut features = Vec::new();
    for field in numeric_fields(source).take(pca::MAX_FIELDS) {
        let values: Vec<_> = source
            .rows
            .iter()
            .filter_map(|row| cell(row, field).and_then(numeric))
            .collect();
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        let variance = values
            .iter()
            .map(|value| (value - mean).powi(2))
            .sum::<f64>()
            / values.len() as f64;
        if variance > f64::MIN_POSITIVE {
            features.push((field, mean, variance.sqrt()));
        }
    }
    features
}

fn numeric_fields<'a>(source: &'a Source<'_>) -> impl Iterator<Item = usize> + 'a {
    source.fields.iter().copied().filter(|&field| {
        let mut count = 0;
        for row in source.rows {
            if let Some(value) = cell(row, field) {
                if numeric(value).is_none() {
                    return false;
                }
                count += 1;
            }
        }
        count >= 2
    })
}

pub(super) fn outliers(source: &Source<'_>) -> Result<Vec<Finding>, &'static str> {
    let mut tested = 0;
    let mut flagged = 0;
    let mut eligible = 0;
    let mut data = Vec::new();
    let mut evidence = BTreeSet::new();
    let mut marks = Vec::new();
    let mut shown_field = None;
    for field in numeric_fields(source) {
        let values: Vec<_> = source
            .rows
            .iter()
            .filter_map(|row| cell(row, field).and_then(numeric).map(|value| (row, value)))
            .collect();
        if values.len() < 8 {
            continue;
        }
        let mut sorted: Vec<_> = values.iter().map(|&(_, value)| value).collect();
        sorted.sort_by(f64::total_cmp);
        let (lower, upper) = (quartile(&sorted, 0.25), quartile(&sorted, 0.75));
        let spread = upper - lower;
        if spread == 0.0 {
            continue;
        }
        tested += 1;
        eligible += values.len();
        let lower_fence = lower - 1.5 * spread;
        let upper_fence = upper + 1.5 * spread;
        for (row, value) in values {
            if value < lower_fence || value > upper_fence {
                flagged += 1;
                if evidence.len() < EVIDENCE_LIMIT {
                    evidence.insert(row.id.clone());
                }
                if data.len() < TABLE_LIMIT {
                    if *shown_field.get_or_insert(field) == field {
                        if let Some(mut mark) = ChartMark::numeric(preview(&row.id), value) {
                            mark.bounds = Number::from_f64(lower_fence)
                                .zip(Number::from_f64(upper_fence))
                                .map(|(lower, upper)| [lower, upper]);
                            mark.table_row = Some(data.len());
                            if evidence.contains(&row.id) {
                                mark.evidence.push(row.id.clone());
                            }
                            marks.push(mark);
                        }
                    }
                    data.push(vec![
                        preview(&row.id),
                        preview(&source.dataset.fields[field]),
                        number(value),
                        number(lower_fence),
                        number(upper_fence),
                    ]);
                }
            }
        }
    }
    if tested == 0 {
        return Err("Outlier screening requires eight numeric values and a nonzero interquartile range in at least one selected field.");
    }
    let mut finding = source.finding("Numeric outlier review", format!("{flagged} of {eligible} comparable cells cross the field fences across {tested} numeric fields."), "Tukey fences at 1.5 × IQR v1", Verification::Inferred);
    finding.denominator = Some(eligible as u64);
    finding.evidence = evidence.into_iter().collect();
    finding.data = table(
        &["Row", "Field", "Value", "Lower fence", "Upper fence"],
        data,
    );
    if let Some(field) = shown_field.filter(|_| !marks.is_empty()) {
        finding.chart = Some(ChartData::new(
            ChartKind::Dots,
            preview(&source.dataset.fields[field]),
            marks,
        ));
    }
    finding
        .limitations
        .push("A flag requests source review and may be a valid extreme value.".to_owned());
    Ok(vec![finding])
}

fn quartile(sorted: &[f64], fraction: f64) -> f64 {
    let index = (sorted.len() - 1) as f64 * fraction;
    let (lower, upper) = (index.floor() as usize, index.ceil() as usize);
    sorted[lower] + (sorted[upper] - sorted[lower]) * index.fract()
}

#[derive(Default)]
struct Group<'a> {
    members: usize,
    first_row: &'a str,
    first_row_measured: bool,
    numeric_count: usize,
    sum: f64,
}

pub(super) fn groups(source: &Source<'_>, compare: bool) -> Result<Vec<Finding>, &'static str> {
    let group_field = source
        .field(source.scope.group_field.as_deref())
        .ok_or("Select a group field to compare record composition.")?;
    let measure = if !compare {
        None
    } else if let Some(field) = source.scope.target_field.as_deref() {
        source
            .field(Some(field))
            .filter(|field| *field != group_field)
    } else {
        numeric_fields(source).find(|field| *field != group_field)
    };
    let mut groups: BTreeMap<&str, Group<'_>> = BTreeMap::new();
    let mut missing = 0;
    for row in source.rows {
        let Some(label) = cell(row, group_field) else {
            missing += 1;
            continue;
        };
        if groups.len() == MAX_GROUPS && !groups.contains_key(label) {
            return Err("The group field exceeds 128 distinct groups in this window. Choose a coarser field.");
        }
        let group = groups.entry(label).or_default();
        let value = measure.and_then(|field| cell(row, field)).and_then(numeric);
        if group.members == 0 {
            group.first_row = row.id.as_str();
            group.first_row_measured = value.is_some();
        }
        group.members += 1;
        if let Some(value) = value {
            group.numeric_count += 1;
            group.sum += value;
        }
    }
    if groups.is_empty() {
        return Err("The selected group field has no usable labels in this window.");
    }
    let group_count = groups.len();
    let mut ranked: Vec<_> = groups.into_iter().collect();
    ranked.sort_by(|(a, left), (b, right)| right.members.cmp(&left.members).then_with(|| a.cmp(b)));
    let mut evidence = Vec::new();
    let mut marks = Vec::new();
    let data = ranked
        .into_iter()
        .take(TABLE_LIMIT)
        .enumerate()
        .map(|(index, (label, group))| {
            if evidence.len() < EVIDENCE_LIMIT {
                evidence.push(group.first_row.to_owned());
            }
            let mut values = vec![preview(label), group.members.to_string()];
            if measure.is_some() {
                values.push(group.numeric_count.to_string());
                values.push(if group.numeric_count == 0 {
                    String::new()
                } else {
                    number(group.sum / group.numeric_count as f64)
                });
            }
            let mark = match measure {
                Some(_) if group.numeric_count > 0 => {
                    ChartMark::numeric(preview(label), group.sum / group.numeric_count as f64).map(
                        |mut mark| {
                            mark.count = Some(group.numeric_count as u64);
                            mark.denominator = Some(group.members as u64);
                            mark
                        },
                    )
                }
                Some(_) => None,
                None => {
                    let mut mark = ChartMark::new(preview(label), (group.members as u64).into());
                    mark.count = Some(group.members as u64);
                    Some(mark)
                }
            };
            if let Some(mut mark) = mark {
                mark.table_row = Some(index);
                if index < EVIDENCE_LIMIT && (measure.is_none() || group.first_row_measured) {
                    mark.evidence.push(group.first_row.to_owned());
                }
                marks.push(mark);
            }
            values
        })
        .collect();
    let mut finding = source.finding(
        if compare {
            "Group comparison"
        } else {
            "Group membership"
        },
        format!(
            "{} has {group_count} groups with {} labeled rows. {missing} rows lack a group label.",
            preview(&source.dataset.fields[group_field]),
            source.rows.len() - missing
        ),
        "Exact trimmed group labels and window statistics v1",
        Verification::Observed,
    );
    finding.denominator = Some((source.rows.len() - missing) as u64);
    let heading = measure.map(|field| format!("Mean {}", preview(&source.dataset.fields[field])));
    finding.data = match heading.as_deref() {
        Some(heading) => table(&["Group", "Members", "Numeric rows", heading], data),
        None => table(&["Group", "Members"], data),
    };
    finding.evidence = evidence;
    if !marks.is_empty() {
        let (kind, unit) = heading.map_or_else(
            || (ChartKind::Bars, "Records".to_owned()),
            |unit| (ChartKind::Dots, unit),
        );
        finding.chart = Some(ChartData::new(kind, unit, marks));
    }
    if group_count > TABLE_LIMIT {
        finding.limitations.push(format!(
            "{TABLE_LIMIT} groups displayed by member count, with ties ordered by label."
        ));
    }
    Ok(vec![finding])
}
