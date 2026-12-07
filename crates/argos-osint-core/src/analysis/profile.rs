use std::collections::BTreeMap;
use std::collections::BTreeSet;

use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::Verification;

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

pub(super) fn extract(source: &Source<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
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
    findings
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
    let mut ranked: Vec<_> = distinct.iter().collect();
    ranked.sort_by(|(left, a), (right, b)| b.cmp(a).then_with(|| left.cmp(right)));
    ranked
        .into_iter()
        .take(2)
        .map(|(value, count)| format!("{} × {count}", preview(value)))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn vet(source: &Source<'_>) -> Vec<Finding> {
    let mut seen = BTreeMap::new();
    let mut repeated = 0;
    let mut missing = 0;
    let mut evidence = BTreeSet::new();
    let mut rows = Vec::new();
    for row in source.rows {
        let values: Vec<_> = source
            .fields
            .iter()
            .map(|&field| cell(row, field))
            .collect();
        let blanks = values.iter().filter(|value| value.is_none()).count();
        if blanks > 0 {
            missing += 1;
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
    let fields: Vec<_> = features.iter().map(|&(field, _, _)| field).collect();
    if let Some(pca) = pca::first_component(source, &fields) {
        findings.push(pca);
    }
    Ok(findings)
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
        for (row, value) in values {
            if value < lower - 1.5 * spread || value > upper + 1.5 * spread {
                flagged += 1;
                if evidence.len() < EVIDENCE_LIMIT {
                    evidence.insert(row.id.clone());
                }
                if data.len() < TABLE_LIMIT {
                    data.push(vec![
                        preview(&row.id),
                        preview(&source.dataset.fields[field]),
                        number(value),
                        number(lower - 1.5 * spread),
                        number(upper + 1.5 * spread),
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
        if group.members == 0 {
            group.first_row = row.id.as_str();
        }
        group.members += 1;
        if let Some(value) = measure.and_then(|field| cell(row, field)).and_then(numeric) {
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
    let data = ranked
        .into_iter()
        .take(TABLE_LIMIT)
        .map(|(label, group)| {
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
    let heading = measure.map(|field| format!("Mean {}", preview(&source.dataset.fields[field])));
    finding.data = match heading.as_deref() {
        Some(heading) => table(&["Group", "Members", "Numeric rows", heading], data),
        None => table(&["Group", "Members"], data),
    };
    finding.evidence = evidence;
    if group_count > TABLE_LIMIT {
        finding.limitations.push(format!(
            "{TABLE_LIMIT} groups displayed by member count, with ties ordered by label."
        ));
    }
    Ok(vec![finding])
}
