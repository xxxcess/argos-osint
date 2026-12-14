//! Select facts by the producer's fixed schema. Only computed numbers and
//! fixed language cross the model boundary, even for user-defined headings.

use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::Verification;
use fleetworks_contracts::analysis::CHANGE_COMPARISON_COLUMNS;
use fleetworks_contracts::analysis::CHANGE_COMPARISON_TOTALS;

use super::ProductTopic;

pub(super) struct Detail<'a> {
    pub(super) text: String,
    pub(super) examples: &'a [String],
}

const WEEKLY_METHOD: &str = "UTC weekly means and symmetric within-group and mix decomposition v1";

fn weekly_finding(run: &AnalysisRun, finding: &Finding) -> bool {
    finding.stage == Stage::Analyze
        && finding.lens.unwrap_or(run.lens) == Lens::ChangeInvestigation
        && finding.method == WEEKLY_METHOD
}

pub(super) fn select(run: &AnalysisRun, topic: ProductTopic) -> Option<Detail<'_>> {
    let topic = match (topic, run.lens) {
        (ProductTopic::Summary, Lens::ChangeInvestigation) => ProductTopic::Change,
        (ProductTopic::Summary, Lens::EntityLinkReview) => ProductTopic::Links,
        (ProductTopic::Summary, Lens::ModelReadiness) => ProductTopic::Leakage,
        _ => topic,
    };
    let mut findings = run
        .findings
        .iter()
        .filter(|finding| finding.stage == Stage::Analyze);
    match topic {
        ProductTopic::Change | ProductTopic::Breakdown => {
            let breakdown = topic == ProductTopic::Breakdown;
            // The producer emits the overall comparison, then the optional
            // breakdown of the largest recurring contributor.
            let finding = findings
                .filter(|finding| weekly_finding(run, finding))
                .nth(usize::from(breakdown))?;
            weekly(finding, breakdown)
        }
        ProductTopic::Links => findings.find_map(|finding| links(run, finding)),
        ProductTopic::Leakage => findings.find_map(|finding| leakage(run, finding)),
        _ => None,
    }
}

pub(super) fn select_finding<'a>(run: &AnalysisRun, finding: &'a Finding) -> Option<Detail<'a>> {
    if finding.stage != Stage::Analyze {
        return None;
    }
    match finding.lens.unwrap_or(run.lens) {
        Lens::ChangeInvestigation if weekly_finding(run, finding) => {
            let breakdown = run
                .findings
                .iter()
                .filter(|candidate| weekly_finding(run, candidate))
                .nth(1)
                .is_some_and(|candidate| std::ptr::eq(candidate, finding));
            weekly(finding, breakdown)
        }
        Lens::EntityLinkReview => links(run, finding),
        Lens::ModelReadiness => leakage(run, finding),
        _ => None,
    }
}

fn links<'a>(run: &AnalysisRun, finding: &'a Finding) -> Option<Detail<'a>> {
    if finding.lens.unwrap_or(run.lens) != Lens::EntityLinkReview
        || finding.verification != Verification::Inferred
        || finding.method != "Side-by-side review of the top Jaccard candidate v1"
    {
        return None;
    }
    let Some(FindingData::Table { columns, rows }) = &finding.data else {
        return None;
    };
    if columns != &["Field", "First record", "Second record", "Review"]
        || rows.is_empty()
        || finding.denominator != Some(2)
    {
        return None;
    }
    let mut shared = 0;
    let mut different = 0;
    for row in rows {
        match row.get(3)?.as_str() {
            "Shared value" => shared += 1,
            "Different values" => different += 1,
            "Missing value" | "Over comparison limit" => {}
            _ => return None,
        }
    }
    Some(Detail {
                text: format!("Of {} fields reviewed for the top pair, {shared} matched and {different} differed. Identity remains unresolved. Review both records.", rows.len()),
                examples: &finding.evidence,
            })
}

fn leakage<'a>(run: &AnalysisRun, finding: &'a Finding) -> Option<Detail<'a>> {
    if finding.lens.unwrap_or(run.lens) != Lens::ModelReadiness
        || finding.verification != Verification::Observed
        || finding.method != "Observed feature availability against the declared time cutoff v1"
    {
        return None;
    }
    let Some(FindingData::Table { columns, rows }) = &finding.data else {
        return None;
    };
    if columns
        != &[
            "Feature",
            "Target value",
            "Populated",
            "Records",
            "After cutoff (all scanned)",
        ]
    {
        return None;
    }
    let row = rows.first()?;
    let present = row.get(2)?.parse::<u64>().ok()?;
    let total = row.get(3)?.parse::<u64>().ok()?;
    if present == 0 || present > total || row.get(4)?.parse::<u64>().ok()? != present {
        return None;
    }
    Some(Detail {
                text: format!("One feature had dates in {present} of {total} rows, all after the prediction cutoff. Exclude it before evaluation to prevent leakage."),
                // The finding pools example IDs across features. This answer
                // describes only the first feature.
                examples: &[],
            })
}

fn weekly(finding: &Finding, breakdown: bool) -> Option<Detail<'_>> {
    let chart = finding.chart.as_ref()?;
    let Some(FindingData::Table { columns, rows }) = &finding.data else {
        return None;
    };
    let (base, extra) = columns.split_at_checked(CHANGE_COMPARISON_COLUMNS.len())?;
    if finding.verification != Verification::Observed
        || chart.kind != ChartKind::Paired
        || base != CHANGE_COMPARISON_COLUMNS
        || (!extra.is_empty() && extra != CHANGE_COMPARISON_TOTALS)
    {
        return None;
    }
    let aggregate = chart.marks.first()?;
    let count = aggregate.count?;
    if aggregate.table_row != Some(0) || count == 0 || finding.denominator != Some(count) {
        return None;
    }
    // The chart stores the exact pair. The computed table carries the
    // corresponding decomposition, already rounded by the analysis engine.
    let before = aggregate.comparison.as_ref()?;
    let after = &aggregate.value;
    let number = |row: usize, column: usize| {
        let n = rows.get(row)?.get(column)?.parse::<f64>().ok()?;
        if !n.is_finite() {
            return None;
        }
        Some(if n == 0.0 || (0.001..10_000.0).contains(&n.abs()) {
            n.to_string()
        } else {
            format!("{n:e}")
        })
    };
    // A unit may be the suffix of a metric name. Never copy the name itself.
    let measure = chart.unit.to_ascii_lowercase();
    let unit = match measure.rsplit('_').next().unwrap_or_default() {
        "minutes" => " minutes",
        "seconds" => " seconds",
        "records" => " records",
        "percent" | "%" => " percent",
        _ => "",
    };
    let (text, examples) = if breakdown {
        let contribution = number(1, 7)?;
        let examples = chart
            .marks
            .iter()
            .find(|mark| mark.table_row == Some(1))
            .map_or(&[][..], |mark| mark.evidence.as_slice());
        (format!("For {count} eligible rows in the breakdown, the weekly mean went from {before} to {after}{unit}. The first listed subgroup contributed {contribution}. Cause remains unknown."), examples)
    } else {
        let within = number(0, 5)?;
        let mix = number(0, 6)?;
        (format!("Across {count} eligible rows, the weekly mean went from {before} to {after}{unit}. Within-group changes contributed {within} and group mix contributed {mix}. Cause remains unknown."), aggregate.evidence.as_slice())
    };
    Some(Detail { text, examples })
}
