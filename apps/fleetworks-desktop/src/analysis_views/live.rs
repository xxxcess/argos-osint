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
use crate::analysis::RunView;
use crate::app::State;
use crate::material;
use crate::material::MetalFinish;
use crate::theme::StatusTone;
use crate::ui_components::ActionButton;
use crate::views::quiet;

mod flow;
mod metrics;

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

fn track(run: &AnalysisRun, preferences: ViewPreferences, kit: &Kit) -> El {
    let mut bar = rune::row().w_full().gap(4.0).a11y_hidden();
    for stage in Stage::ALL {
        let status = metrics::receipt(run, stage).map_or(StageStatus::Pending, |r| r.status);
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
        bar = bar.child(
            rune::col()
                .key(format!("live-stage-{}", stage.id()))
                .grow(1.0)
                .min_w(0.0)
                .child(segment),
        );
    }
    bar
}

fn selected(state: &State, job: &str) -> Option<RunView> {
    state
        .analysis
        .run_view
        .as_ref()
        .filter(|(id, _)| id == job)
        .map(|(_, tab)| *tab)
}

fn switcher(state: &State, run: &AnalysisRun, preferences: ViewPreferences, kit: &Kit) -> El {
    let mut controls = rune::row()
        .w_full()
        .flex_wrap()
        .gap(5.0)
        .center_y()
        .role("group")
        .label("Run details");
    let current = selected(state, &run.job_id);
    for (tab, key, label) in [
        (RunView::Analysis, "live-analysis", "Analysis"),
        (RunView::Execution, "live-execution", "Execution"),
        (RunView::Results, "live-results", "Results"),
    ] {
        let id = run.job_id.clone();
        let expanded = current == Some(tab);
        controls = controls.child(
            ActionButton::new(label)
                .key(key)
                .finish(if expanded {
                    MetalFinish::GoldCta
                } else {
                    MetalFinish::Gunmetal
                })
                .on_press(move |state: &mut State| {
                    state.analysis.run_view = if selected(state, &id) == Some(tab) {
                        None
                    } else {
                        Some((id.clone(), tab))
                    };
                })
                .build(kit, preferences, None)
                .expanded(expanded),
        );
    }
    if run.status == RunStatus::Running {
        if let Some(r) = Stage::ALL
            .into_iter()
            .filter_map(|s| metrics::receipt(run, s))
            .find(|r| r.status == StageStatus::Running)
        {
            let mut label = format!("{} · Running", r.stage.label());
            if r.rows_read > 0 {
                label.push_str(&format!(" · {} rows read", grouped_count(r.rows_read)));
            }
            controls = controls.child(quiet(label, kit).role("status"));
        }
    }
    controls
}

fn columns(left: El, right: El) -> El {
    rune::row()
        .w_full()
        .gap(16.0)
        .flex_wrap()
        .child(rune::col().min_w(234.0).grow(2.0).child(left))
        .child(rune::col().min_w(190.0).grow(1.0).child(right))
}

pub(super) fn panel(
    state: &State,
    run: &AnalysisRun,
    selection: Option<&SelectionReceipt>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    if !matches!(run.status, RunStatus::Running | RunStatus::Completed) {
        return None;
    }
    let mut body = rune::col()
        .key("analysis-live-work")
        .gap(6.0)
        .min_w(0.0)
        .w_full()
        .child(switcher(state, run, preferences, kit));
    let tab = selected(state, &run.job_id);
    if run.status == RunStatus::Running && tab != Some(RunView::Execution) {
        body = body.child(track(run, preferences, kit));
    }
    let Some(tab) = tab else { return Some(body) };
    let selection = selection.filter(|s| s.schema_version == 1);
    let (key, content) = match tab {
        RunView::Analysis => {
            let coverage = metrics::coverage(run, kit);
            let view = if let Some(plan) = super::risk::view(run, selection, kit) {
                columns(coverage, plan)
            } else {
                coverage
            };
            ("live-analysis-body", view)
        }
        RunView::Execution => (
            "live-execution-body",
            columns(
                flow::view(run, selection, preferences, kit),
                metrics::scoring(selection, kit),
            ),
        ),
        RunView::Results => ("live-results-body", metrics::findings(run, kit)),
    };
    let transition = if preferences.reduced_motion {
        rune::Transition::none()
    } else {
        rune::Transition::opacity()
    };
    Some(
        body.child(super::panel(
            rune::col()
                .key(key)
                .transition(transition)
                .w_full()
                .min_w(0.0)
                .child(content),
            preferences,
        )),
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
