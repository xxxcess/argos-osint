//! Run-scoped graphics. Do not combine per-stage reads into a source coverage total.
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::CoverageMethod;
use fleetworks_contracts::analysis::SelectionReceipt;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageReceipt;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::Verification;
use rune::El;
use rune_kit::Kit;

use super::grouped_count;
use crate::theme::StatusTone;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

fn proportion(value: u64, total: Option<u64>) -> Option<f32> {
    let total = total.filter(|n| *n > 0 && value <= *n)?;
    Some(value as f32 / total as f32)
}

fn meter(fraction: f32, tone: StatusTone, kit: &Kit) -> El {
    let mut row = rune::row()
        .h(6.0)
        .radius(3.0)
        .fill(kit.c.layer_02)
        .w_full()
        .a11y_hidden();
    if fraction > 0.0 {
        row = row.child(rune::el().grow(fraction).h(6.0).radius(3.0).fill(tone.fg()));
    }
    if fraction < 1.0 {
        row = row.child(rune::el().grow(1.0 - fraction));
    }
    row
}

fn measure(label: &str, value: u64, total: Option<u64>, tone: StatusTone, kit: &Kit) -> El {
    let fraction = proportion(value, total);
    let count = grouped_count(value);
    let caption = match total.filter(|_| fraction.is_some()) {
        Some(n) => format!("{count} / {}", grouped_count(n)),
        None => count,
    };
    rune::col()
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .child(
            rune::row()
                .center_y()
                .flex_wrap()
                .gap(6.0)
                .w_full()
                .child(quiet(label, kit).grow(1.0))
                .child(line(caption, kit).color(tone.fg())),
        )
        .children(fraction.map(|f| meter(f, tone, kit)))
}

pub(super) fn receipt(run: &AnalysisRun, stage: Stage) -> Option<&StageReceipt> {
    run.receipts.iter().rev().find(|r| r.stage == stage)
}

fn shared_full_scan(stages: [Option<&StageReceipt>; Stage::ALL.len()]) -> Option<u64> {
    let first = stages[0]?.coverage?;
    if first.method != CoverageMethod::FullScan
        || first.rows_examined == 0
        || first.total_rows != Some(first.rows_examined)
    {
        return None;
    }
    stages
        .into_iter()
        .all(|r| r.is_some_and(|r| r.status == StageStatus::Complete && r.coverage == Some(first)))
        .then_some(first.rows_examined)
}

pub(super) fn coverage(run: &AnalysisRun, kit: &Kit) -> El {
    let mut chart = rune::col()
        .key("studio-stage-coverage")
        .w_full()
        .gap(8.0)
        .child(heading("Observation coverage", kit));
    // Collapse only identical, completed full scans. Never sum across stages.
    if let Some(rows) = shared_full_scan(Stage::ALL.map(|stage| receipt(run, stage))) {
        return chart
            .child(measure(
                &format!("Full revision scan · All {} stages", Stage::ALL.len()),
                rows,
                Some(rows),
                StatusTone::Cyan,
                kit,
            ))
            .child(quiet("Every stage examined the full dataset.", kit));
    }
    let mut any = false;
    for stage in Stage::ALL {
        let Some(r) = receipt(run, stage) else {
            continue;
        };
        let tone = if stage == Stage::Verify {
            StatusTone::Accent
        } else {
            StatusTone::Cyan
        };
        if let Some(c) = r.coverage {
            chart = chart.child(measure(
                &format!("{} · {}", stage.label(), c.method.label()),
                c.rows_examined,
                c.total_rows,
                tone,
                kit,
            ));
        } else if r.rows_read > 0 || r.rows_total.is_some() {
            chart = chart.child(measure(
                &format!("{} · Rows read", stage.label()),
                r.rows_read,
                r.rows_total,
                tone,
                kit,
            ));
        } else {
            continue;
        }
        any = true;
    }
    if any {
        chart.child(quiet(
            "Each stage reports its own input. The same row can appear in several stages.",
            kit,
        ))
    } else {
        chart.child(quiet("No row counts recorded for this run yet.", kit).role("status"))
    }
}

pub(super) fn scoring(selection: Option<&SelectionReceipt>, kit: &Kit) -> El {
    let mut body = rune::col()
        .key("studio-selection-metrics")
        .w_full()
        .gap(8.0)
        .child(heading("Lens selection", kit));
    let Some(receipt) = selection else {
        return body.child(quiet("Selection details were not recorded.", kit));
    };
    body = body.child(line(super::selection_label(receipt), kit));
    if let Some(model) = receipt.used_model.as_deref().filter(|m| !m.is_empty()) {
        body = body.child(quiet(format!("Scored with {model}"), kit).wrap_anywhere());
    }
    if let Some(f) = &receipt.model_funnel {
        let c = f.counts;
        for (label, value) in [
            ("Selection sample · rows", f.sample_count),
            ("Candidate plans", c.plans),
            ("Observations", c.observations),
            ("Scoring calls", c.score_calls),
        ] {
            body = body.child(measure(label, value as u64, None, StatusTone::Cyan, kit));
        }
        body = body.child(measure(
            "Scores above threshold",
            c.above_threshold as u64,
            Some(c.scores as u64),
            StatusTone::Accent,
            kit,
        ));
    }
    body
}

pub(super) fn findings(run: &AnalysisRun, kit: &Kit) -> El {
    let total = run.findings.len() as u64;
    let mut body = rune::col()
        .key("studio-results-distribution")
        .w_full()
        .gap(8.0)
        .child(heading("Findings by evidence status", kit));
    if total == 0 {
        return body.child(quiet("No findings recorded for this run.", kit));
    }
    for (status, tone) in [
        (Verification::Verified, StatusTone::Ok),
        (Verification::Observed, StatusTone::Cyan),
        (Verification::Estimated, StatusTone::Accent),
        (Verification::Inferred, StatusTone::Violet),
        (Verification::Unsupported, StatusTone::Warn),
        (Verification::Rejected, StatusTone::Err),
    ] {
        let n = run
            .findings
            .iter()
            .filter(|f| f.verification == status)
            .count();
        if n > 0 {
            body = body.child(measure(status.label(), n as u64, Some(total), tone, kit));
        }
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use fleetworks_contracts::analysis::AnalysisCoverage;

    #[test]
    fn collapse_only_identical_completed_full_scans() {
        let mut stages = Stage::ALL.map(|s| {
            let mut r = StageReceipt::new(s, StageStatus::Complete);
            r.coverage = Some(AnalysisCoverage::new(
                CoverageMethod::FullScan,
                42,
                Some(42),
            ));
            r
        });
        assert_eq!(shared_full_scan(stages.each_ref().map(Some)), Some(42));
        stages[2].status = StageStatus::Running;
        assert_eq!(shared_full_scan(stages.each_ref().map(Some)), None);
        stages[2].status = StageStatus::Complete;
        stages[2].coverage = Some(AnalysisCoverage::new(CoverageMethod::Sample, 4, Some(42)));
        assert_eq!(shared_full_scan(stages.each_ref().map(Some)), None);
        stages[2].coverage = None;
        assert_eq!(shared_full_scan(stages.each_ref().map(Some)), None);
    }

    #[test]
    fn unknown_or_invalid_totals_never_imply_full_coverage() {
        assert_eq!(proportion(5, None), None);
        assert_eq!(proportion(0, Some(0)), None);
        assert_eq!(proportion(4, Some(3)), None);
        assert_eq!(proportion(1, Some(4)), Some(0.25));
    }
}
