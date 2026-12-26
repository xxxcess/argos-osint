//! Render only the current revision's observed work. A moving segment is
//! indeterminate activity, never a proxy for elapsed or remaining work.
use fleetworks_contracts::analysis::AnalysisRun;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::SelectionProducer;
use fleetworks_contracts::analysis::SelectionReceipt;
use fleetworks_contracts::analysis::SelectionStage;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageStatus;
use rune::El;
use rune_kit::Kit;

use super::counts::grouped_count;
use crate::accessibility::ViewPreferences;
use crate::material;
use crate::theme::StatusTone;
use crate::views::line;
use crate::views::quiet;

fn selection_label(receipt: &SelectionReceipt) -> &'static str {
    match receipt.producer {
        SelectionProducer::NeuralPolicy => "Lens selected by neural ranking",
        SelectionProducer::FindingsContinuation => "Lens selected from previous findings",
        SelectionProducer::DeterministicRule => match receipt.model_stage {
            Some(SelectionStage::ModelUnavailable) => "Rule selection · Model unavailable",
            Some(SelectionStage::AllScoresBelowThreshold) => {
                "Rule selection · Scores below threshold"
            }
            Some(SelectionStage::AllPlansRejected) => "Rule selection · No eligible model plan",
            Some(SelectionStage::Error) => "Rule selection · Model error",
            _ => "Lens selected by rules",
        },
        _ => "Lens selection recorded",
    }
}

fn selection_view(receipt: &SelectionReceipt, kit: &Kit) -> El {
    let mut row = rune::row()
        .w_full()
        .flex_wrap()
        .center_y()
        .gap(8.0)
        .child(quiet(selection_label(receipt), kit).wrap());
    if let Some(funnel) = &receipt.model_funnel {
        row = row.child(quiet(
            format!(
                "Selection sample · {} rows",
                grouped_count(funnel.sample_count as u64)
            ),
            kit,
        ));
        if funnel.counts.score_calls > 0 {
            row = row.child(quiet(
                format!("Scoring calls · {}", funnel.counts.score_calls),
                kit,
            ));
        }
    }
    row
}

pub(super) fn panel(
    run: &AnalysisRun,
    selection: Option<&SelectionReceipt>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    if !matches!(run.status, RunStatus::Running | RunStatus::Completed) {
        return None;
    }
    let selection = selection.filter(|r| r.schema_version == 1);
    let mut body = rune::col()
        .key("analysis-live-work")
        .gap(5.0)
        .min_w(0.0)
        .w_full();
    if run.status == RunStatus::Running {
        let mut track = rune::row().w_full().gap(4.0).a11y_hidden();
        for stage in Stage::ALL {
            let status = run
                .receipts
                .iter()
                .find(|r| r.stage == stage)
                .map_or(StageStatus::Pending, |r| r.status);
            let segment = if status == StageStatus::Running {
                material::skeleton_block(None, None, 5.0, 2.5, StatusTone::Cyan, preferences)
            } else {
                let fill = if status == StageStatus::Pending {
                    kit.c.layer_02
                } else {
                    super::stage_tone(status).fg()
                };
                rune::el().w_full().h(5.0).radius(2.5).fill(fill)
            };
            track = track.child(
                rune::col()
                    .key(format!("live-stage-{}", stage.id()))
                    .grow(1.0)
                    .min_w(0.0)
                    .child(segment),
            );
        }
        body = body.child(track);
        for receipt in run
            .receipts
            .iter()
            .filter(|r| r.status == StageStatus::Running)
        {
            let mut row =
                rune::row().w_full().gap(8.0).flex_wrap().center_y().child(
                    line(format!("{} · Running", receipt.stage.label()), kit).role("status"),
                );
            if let Some(coverage) = receipt.coverage {
                row = row.child(
                    quiet(
                        format!(
                            "{} · {} rows examined",
                            coverage.method.label(),
                            grouped_count(coverage.rows_examined)
                        ),
                        kit,
                    )
                    .wrap(),
                );
            } else if receipt.rows_read > 0 || receipt.rows_total.is_some() {
                let read = grouped_count(receipt.rows_read);
                let label = match receipt
                    .rows_total
                    .filter(|&n| n > 0 && n >= receipt.rows_read)
                {
                    Some(n) => format!("{read} of {} rows read", grouped_count(n)),
                    None => format!("{read} rows read"),
                };
                row = row.child(quiet(label, kit).wrap());
            }
            body = body.child(row);
        }
    }
    let plan = super::risk::view(run, selection, kit);
    if run.status == RunStatus::Completed && selection.is_none() && plan.is_none() {
        return None;
    }
    Some(
        body.children(selection.map(|r| selection_view(r, kit)))
            .children(plan),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_selection_preserves_recorded_fallback_reason() {
        let mut receipt = SelectionReceipt::new(SelectionProducer::DeterministicRule);
        assert_eq!(selection_label(&receipt), "Lens selected by rules");
        receipt.model_stage = Some(SelectionStage::ModelUnavailable);
        assert_eq!(
            selection_label(&receipt),
            "Rule selection · Model unavailable"
        );
        receipt.producer = SelectionProducer::NeuralPolicy;
        assert_eq!(selection_label(&receipt), "Lens selected by neural ranking");
    }
}
