//! Render counts in known analysis summaries. The stored wording is part of the
//! finding identity and is checked again when a saved analysis is verified.

use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::SelectionReceipt;
use fleetworks_contracts::analysis::Stage;

use crate::views::count_label;

pub(super) fn grouped_count(count: u64) -> String {
    let digits = count.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// Selection samples and profile size are distinct from execution coverage.
pub(super) fn selection_coverage(profiled: u64, receipt: Option<&SelectionReceipt>) -> String {
    let profile = count_label(profiled, "row");
    let sample = receipt
        .filter(|receipt| receipt.schema_version == 1)
        .and_then(|receipt| receipt.model_funnel.as_ref());
    match sample {
        Some(funnel) => format!(
            "{profile} profiled · Selection sample of {}",
            count_label(funnel.sample_count as u64, "row")
        ),
        None => format!("{profile} profiled · Selection sample not recorded"),
    }
}

// Accept only complete, canonical counts from the versioned templates. Never
// search and replace inside a field name, source value or free-form explanation.
fn number(text: &str) -> Option<u64> {
    let value = text.parse::<u64>().ok()?;
    (value.to_string() == text).then_some(value)
}

fn pair(text: &str, separator: &str, end: &str) -> Option<(u64, u64)> {
    let (first, second) = text.strip_suffix(end)?.split_once(separator)?;
    Some((number(first)?, number(second)?))
}

pub(super) fn reason(text: &str) -> String {
    if let Some((columns, rows)) = pair(text, " columns profiled across ", " records.") {
        format!(
            "{} profiled across {}.",
            count_label(columns, "column"),
            count_label(rows, "record")
        )
    } else if let Some((columns, rows)) = pair(text, " columns across ", " profiled records") {
        format!(
            "{} across {}",
            count_label(columns, "column"),
            count_label(rows, "profiled record")
        )
    } else {
        text.to_owned()
    }
}

pub(super) fn detail(finding: &Finding, lens: Lens) -> String {
    counted_detail(finding, lens).unwrap_or_else(|| finding.detail.clone())
}

fn counted_detail(finding: &Finding, lens: Lens) -> Option<String> {
    let text = finding.detail.as_str();
    let message = match (finding.stage, finding.title.as_str(), finding.method.as_str()) {
        (Stage::Ingest, "Pinned source", "Authorized revision window v1") => {
            let (rows, fields) = pair(text.strip_prefix("Read ")?, " source rows and ", " selected fields.")?;
            format!("Read {} and {}.", count_label(rows, "source row"), count_label(fields, "selected field"))
        }
        (Stage::Extract, "Column profile", "Full-window type and frequency profile v1")
            if text == "Profiled 1 fields over the source window." => {
            "Profiled 1 field over the source window.".to_owned()
        }
        (Stage::Vet, "Missing values by field", "Trimmed cell presence v1") => {
            let (fields, rows) = pair(text.strip_prefix("Checked ")?, " selected fields across ", " records.")?;
            format!("Checked {} across {}.", count_label(fields, "selected field"), count_label(rows, "record"))
        }
        (Stage::Vet, "Field review", "Bounded cardinality and complete-window column equality v1")
            if text == "1 fields are empty, low-variation, redundant or high-cardinality in this window." => {
            "1 field is empty, low-variation, redundant or high-cardinality in this window.".to_owned()
        }
        (Stage::Organize, "Comparable attribute blocks", "Lowercased attribute index v1") => {
            let (values, fields) = pair(text, " shared values can seed bounded pair review over ", " fields.")?;
            format!("{} can seed bounded pair review over {}.", count_label(values, "shared value"), count_label(fields, "field"))
        }
        (Stage::Publish, "Published analysis", "Deterministic report v1") => {
            let name = finding.lens.unwrap_or(lens).label();
            let summary = text.strip_prefix(name)?.strip_prefix(" published ")?;
            let (findings, rows) = pair(summary, " reproducible findings from ", " source rows.")?;
            format!("{name} published {} from {}.", count_label(findings, "reproducible finding"), count_label(rows, "source row"))
        }
        _ => return None,
    };
    Some(message)
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::analysis::Finding;
    use fleetworks_contracts::analysis::Lens;
    use fleetworks_contracts::analysis::Stage;
    use fleetworks_contracts::analysis::Verification;

    use super::detail;
    use super::reason;
    use crate::views::count_with_total;

    #[test]
    fn selection_coverage_distinguishes_unknown_from_zero() {
        use fleetworks_contracts::analysis::{
            SelectionFunnel, SelectionProducer, SelectionReceipt,
        };

        let mut receipt = SelectionReceipt::new(SelectionProducer::DeterministicRule);
        fn label(receipt: Option<&SelectionReceipt>) -> String {
            super::selection_coverage(48_000, receipt)
        }
        assert_eq!(
            label(None),
            "48000 rows profiled · Selection sample not recorded"
        );
        assert_eq!(label(Some(&receipt)), label(None));
        for (sample, expected) in [(0, "0 rows"), (1, "1 row"), (256, "256 rows")] {
            receipt.model_funnel = Some(SelectionFunnel::new(
                Default::default(),
                sample,
                "fixture".into(),
            ));
            assert_eq!(
                super::selection_coverage(48_000, Some(&receipt)),
                format!("48000 rows profiled · Selection sample of {expected}")
            );
        }
        receipt.schema_version = 99;
        assert_eq!(
            super::selection_coverage(48_000, Some(&receipt)),
            label(None)
        );
    }

    #[test]
    fn totals_and_independent_counts_use_the_right_noun() {
        assert_eq!(count_with_total(0, Some(1), "row"), "0 of 1 row");
        assert_eq!(count_with_total(1, Some(8), "row"), "1 of 8 rows");
        assert_eq!(count_with_total(1, None, "row"), "1 row");
        assert_eq!(
            reason("1 columns profiled across 11 records."),
            "1 column profiled across 11 records."
        );
        assert_eq!(
            reason("21 columns across 1 profiled records"),
            "21 columns across 1 profiled record"
        );
        for text in [
            "0 columns across 2 profiled records",
            "01 columns across 1 profiled records",
            "18446744073709551616 columns across 1 profiled records",
            "1 columns profiled across 1 records. Review the source.",
            "Field name: 1 columns profiled across 1 records.",
        ] {
            assert_eq!(reason(text), text);
        }
    }

    #[test]
    fn presentation_preserves_pinned_evidence_and_unrecognized_text() {
        let mut finding = Finding::new(
            "Pinned source".into(),
            "Read 1 source rows and 1 selected fields.".into(),
            "Authorized revision window v1".into(),
            Verification::Observed,
        )
        .with_stage(Stage::Ingest);
        finding.id = Some("saved-id".into());
        finding.evidence.push("source-1".into());
        let original = finding.clone();
        assert_eq!(
            detail(&finding, Lens::Spectrum),
            "Read 1 source row and 1 selected field."
        );
        assert_eq!(finding, original);
        finding.method = "Custom".into();
        assert_eq!(detail(&finding, Lens::Spectrum), original.detail);
        let mut amended = original;
        amended.detail.push_str(" Extra.");
        assert_eq!(detail(&amended, Lens::Spectrum), amended.detail);
    }

    #[test]
    fn saved_findings_use_the_reported_counts() {
        for (stage, title, method, raw, shown) in [
            (
                Stage::Extract,
                "Column profile",
                "Full-window type and frequency profile v1",
                "Profiled 1 fields over the source window.",
                "Profiled 1 field over the source window.",
            ),
            (
                Stage::Vet,
                "Missing values by field",
                "Trimmed cell presence v1",
                "Checked 1 selected fields across 8 records.",
                "Checked 1 selected field across 8 records.",
            ),
            (
                Stage::Vet,
                "Field review",
                "Bounded cardinality and complete-window column equality v1",
                "1 fields are empty, low-variation, redundant or high-cardinality in this window.",
                "1 field is empty, low-variation, redundant or high-cardinality in this window.",
            ),
            (
                Stage::Organize,
                "Comparable attribute blocks",
                "Lowercased attribute index v1",
                "1 shared values can seed bounded pair review over 1 fields.",
                "1 shared value can seed bounded pair review over 1 field.",
            ),
            (
                Stage::Publish,
                "Published analysis",
                "Deterministic report v1",
                "Spectrum published 5 reproducible findings from 1 source rows.",
                "Spectrum published 5 reproducible findings from 1 source row.",
            ),
        ] {
            let finding = Finding::new(
                title.into(),
                raw.into(),
                method.into(),
                Verification::Observed,
            )
            .with_stage(stage);
            assert_eq!(detail(&finding, Lens::Spectrum), shown);
        }
    }
}
