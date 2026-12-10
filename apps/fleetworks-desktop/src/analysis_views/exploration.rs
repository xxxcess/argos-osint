//! Receipt-backed analysis runbook for the selected dataset revision.

use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::GraphEdge;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::GraphNode;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageStatus;
use fleetworks_contracts::analysis::Verification;
use rune::Cx;
use rune::El;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::analysis::exploration::Exploration;
use crate::analysis::exploration::Phase;
use crate::analysis::exploration::ENTRY_KEY;
use crate::analysis::exploration::PRODUCT_KEY;
use crate::app::State;
use crate::icons;
use crate::material::MetalFinish;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

use super::visuals;

pub(super) fn entry(preferences: ViewPreferences, kit: &Kit) -> El {
    super::panel(
        rune::row()
            .w_full()
            .min_w(0.0)
            .center_y()
            .flex_wrap()
            .gap(9.0)
            .child(
                rune::col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(3.0)
                    .child(heading("Analysis Runbook", kit).role("heading"))
                    .child(
                        quiet(
                            "Start an exploration or review saved evidence for this revision.",
                            kit,
                        )
                        .wrap(),
                    ),
            )
            .child(
                ActionButton::new("Open runbook")
                    .key(ENTRY_KEY)
                    .icon(&icons::OBSERVE)
                    .finish(MetalFinish::GoldCta)
                    .on_press_tx(State::open_analysis_exploration)
                    .build(kit, preferences, None),
            ),
        preferences,
    )
}

pub(super) fn dialog(
    state: &State,
    cx: &Cx<State>,
    preferences: ViewPreferences,
    kit: &Kit,
    layers: &mut Vec<El>,
) {
    let Some(exploration) = state.analysis.exploration.as_ref().filter(|item| item.open) else {
        return;
    };
    if state.analysis.product_modal.is_some() {
        return;
    }

    let (width, height) = cx.layout_size("app-shell").map_or((600.0, 350.0), |size| {
        (
            (size[0] - 36.0).clamp(250.0, 940.0),
            (size[1] - 96.0).clamp(166.0, 640.0),
        )
    });
    let body = rune::col()
        .key("analysis-exploration-body")
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .child(
            rune::row()
                .flex_wrap()
                .center_y()
                .gap(8.0)
                .child(heading(&exploration.source_title, kit).role("heading"))
                .child(quiet(
                    format!("Revision {}", exploration.scope.revision),
                    kit,
                )),
        )
        .children(exploration.read_error.as_ref().map(|error| {
            let message = if exploration.snapshot.is_some() {
                "Could not refresh this run. Showing the last saved progress."
            } else {
                error.as_str()
            };
            rune::row()
                .flex_wrap()
                .center_y()
                .gap(8.0)
                .child(line(message, kit).role("status"))
                .child(
                    ActionButton::new("Retry status")
                        .key("analysis-exploration-retry-status")
                        .icon(&icons::REFRESH)
                        .disabled(exploration.reading() || exploration.changing())
                        .on_press(State::read_analysis_exploration)
                        .build(kit, preferences, None),
                )
        }))
        .children(
            exploration
                .action_error
                .as_ref()
                .map(|error| line(error, kit).role("alert")),
        );
    let body = if let Some(snapshot) = &exploration.snapshot {
        body.child(progress(
            state,
            exploration,
            snapshot,
            width - 64.0,
            preferences,
            kit,
        ))
    } else if !exploration.checked && exploration.read_error.is_none() {
        body.child(quiet("Looking for a saved exploration…", kit).role("status"))
    } else {
        body.child(line("Explore this revision one lens at a time.", kit))
            .children(start_action(state, exploration, preferences, kit))
    };
    layers.extend(ui_components::glass_dialog(
        "analysis-exploration",
        "Analysis Runbook",
        width,
        crate::views::scroll_contents(body, "analysis-exploration-scroll").h(height),
        true,
        State::close_analysis_exploration,
        preferences,
        kit,
    ));
}

fn start_action(
    state: &State,
    exploration: &Exploration,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    if !state.analysis_can_run() || !exploration.checked {
        return None;
    }
    let label = if exploration.starting() {
        "Starting exploration…"
    } else if exploration.retrying_start() {
        "Retry exploration"
    } else if state.analysis_exploration_next_supported() && exploration.next_job().is_some() {
        "Explore next lens"
    } else if exploration.snapshot.is_some() {
        "Start new run"
    } else {
        "Start exploration"
    };
    Some(
        ActionButton::new(label)
            .key("analysis-exploration-start")
            .icon(&icons::OBSERVE)
            .finish(MetalFinish::Fractured)
            .busy(exploration.starting())
            .disabled(exploration.reading() || exploration.changing())
            .on_press_tx(State::start_analysis_exploration)
            .build(kit, preferences, None),
    )
}

fn progress(
    state: &State,
    exploration: &Exploration,
    snapshot: &AnalysisExploration,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let run = &snapshot.run;
    let live = Phase::current(run);
    let reviewing = exploration.review_phase.filter(|phase| *phase < live);
    let selected = reviewing.unwrap_or(live);
    let policy = match snapshot.context.policy_version.as_str() {
        "rule-based-v1" => "Rules",
        version if version.starts_with("deep-sets-v1:") => "Fleetworks Dense",
        _ => "Saved policy",
    };
    let followups = snapshot
        .context
        .eligible_lenses
        .iter()
        .filter(|lens| **lens != run.lens)
        .map(|lens| lens.label())
        .collect::<Vec<_>>();
    let wide = width >= 720.0;
    let rail = if wide {
        rune::col().w(162.0).shrink(0.0)
    } else {
        rune::row().flex_wrap().w_full()
    };
    let rail = Phase::ALL.into_iter().fold(
        rail.gap(6.0).role("group").label("Runbook stages"),
        |rail, phase| {
            let key = format!(
                "analysis-exploration-{}",
                phase.label().to_ascii_lowercase()
            );
            let finish = if selected == phase {
                MetalFinish::GoldCta
            } else {
                MetalFinish::Gunmetal
            };
            let button = ActionButton::new(phase.label())
                .key(key)
                .finish(finish)
                .disabled(phase > live)
                .on_press(move |state: &mut State| {
                    if let Some(exploration) = &mut state.analysis.exploration {
                        exploration.review_phase = (phase < live).then_some(phase);
                    }
                })
                .build(kit, preferences, None)
                .checked(selected == phase);
            if wide {
                let receipt = run.receipts.iter().rev().find(|receipt| {
                    Phase::from_stage(receipt.stage) == Some(phase)
                        && receipt.status != StageStatus::Pending
                });
                rail.child(
                    rune::col()
                        .w_full()
                        .gap(3.0)
                        .child(button.w_full())
                        .child(quiet(
                            receipt.map_or("Pending", |item| item.status.label()),
                            kit,
                        )),
                )
            } else {
                rail.child(button)
            }
        },
    );
    let mut controls = rune::row().flex_wrap().center_y().gap(8.0);
    if !crate::analysis::active(run) {
        controls = controls.children(start_action(state, exploration, preferences, kit));
    }
    if selected == Phase::Publish
        && snapshot.publication.is_some()
        && crate::analysis::published(run)
    {
        controls = controls.child(
            ActionButton::new("Open product and evidence")
                .key(PRODUCT_KEY)
                .icon(&icons::SOURCES)
                .on_press_tx(State::open_analysis_exploration_product)
                .build(kit, preferences, None),
        );
    }
    controls = controls.child(
        ActionButton::new("View job")
            .key("analysis-exploration-job")
            .icon(&icons::JOBS)
            .on_press_tx(State::open_analysis_exploration_job)
            .build(kit, preferences, None),
    );
    if reviewing.is_some() {
        controls = controls.child(
            ActionButton::new(if crate::analysis::active(run) {
                "Return to live"
            } else {
                "Latest stage"
            })
            .key("analysis-exploration-live")
            .icon(&icons::CHEVRON_RIGHT)
            .on_press_tx(move |state: &mut State, tx| {
                if let Some(exploration) = &mut state.analysis.exploration {
                    exploration.review_phase = None;
                }
                let key = format!("analysis-exploration-{}", live.label().to_ascii_lowercase());
                tx.focus(key.clone(), tx.focus_visible());
                tx.scroll_into_view(key);
            })
            .build(kit, preferences, None),
        );
    }
    if state.analysis_can_cancel(run.status) {
        controls = controls.child(
            ActionButton::new("Cancel run")
                .key("analysis-exploration-cancel")
                .disabled(exploration.reading() || exploration.changing())
                .on_press(State::cancel_analysis_exploration)
                .build(kit, preferences, None),
        );
    }
    let visual_width = if wide { width - 174.0 } else { width };
    let visual = match selected {
        Phase::Initialize => schema(snapshot, visual_width, kit),
        Phase::Explore => rune::col()
            .gap(8.0)
            .w_full()
            .child(line(&snapshot.context.selection_reason, kit))
            .child(schema(snapshot, visual_width, kit)),
        Phase::Verify => verification(snapshot, visual_width, kit),
        Phase::Publish => publication(snapshot, visual_width, kit),
    };
    let terminal_reason = if run.status == RunStatus::Failed {
        run.receipts
            .iter()
            .find(|receipt| receipt.status == StageStatus::Failed)
            .and_then(|receipt| receipt.detail.as_deref())
    } else {
        None
    };
    let stage = super::panel(
        rune::col()
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .child(
                heading(selected.title(), kit)
                    .key("analysis-exploration-heading")
                    .role("heading")
                    .wrap(),
            )
            .child(stage_receipts(snapshot, selected, kit))
            .child(visual),
        preferences,
    );
    let stage_layout = if wide {
        rune::row()
            .w_full()
            .min_w(0.0)
            .gap(12.0)
            .child(rail)
            .child(stage.grow(1.0))
    } else {
        rune::col().w_full().gap(8.0).child(rail).child(stage)
    };
    rune::col()
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .child(quiet(format!("{} · {}", run.lens.label(), policy), kit))
        .child(
            rune::row()
                .flex_wrap()
                .gap(8.0)
                .center_y()
                .child(super::run_status(run.status, kit))
                .child(
                    quiet(
                        if reviewing.is_some() {
                            format!(
                                "Reviewing {} · Latest stage {}",
                                selected.label(),
                                live.label()
                            )
                        } else {
                            format!("{} · {}", live.label(), activity(snapshot, live))
                        },
                        kit,
                    )
                    .role("status"),
                ),
        )
        .children(terminal_reason.map(|reason| line(reason, kit).role("alert")))
        .children(
            (state.analysis_exploration_next_supported() && snapshot.can_advance())
                .then(|| quiet(format!("Remaining lenses · {}", followups.join(", ")), kit)),
        )
        .child(controls)
        .child(stage_layout)
        .child(details(exploration, snapshot, kit))
}

fn stage_receipts(snapshot: &AnalysisExploration, phase: Phase, kit: &Kit) -> El {
    let receipts = snapshot.run.receipts.iter().filter(|receipt| {
        Phase::from_stage(receipt.stage) == Some(phase) && receipt.status != StageStatus::Pending
    });
    let mut receipts = receipts.peekable();
    let mut view = rune::col()
        .key("analysis-exploration-stage-receipts")
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .role("group")
        .label("Saved stage receipts");
    if receipts.peek().is_none() {
        return view.child(quiet("No saved receipt for this stage yet.", kit).wrap());
    }
    for receipt in receipts {
        view = view
            .child(
                rune::row()
                    .key(format!(
                        "analysis-exploration-receipt-{}",
                        receipt.stage.label()
                    ))
                    .flex_wrap()
                    .center_y()
                    .gap(6.0)
                    .child(ui_components::status_pill(
                        receipt.status.label(),
                        Some(super::stage_icon(receipt.stage, receipt.status)),
                        super::stage_tone(receipt.status),
                        kit,
                    ))
                    .child(
                        quiet(
                            format!(
                                "{} · {} rows read",
                                receipt.stage.label(),
                                receipt.rows_read
                            ),
                            kit,
                        )
                        .wrap(),
                    ),
            )
            .children(
                receipt
                    .detail
                    .as_ref()
                    .map(|detail| quiet(detail, kit).wrap()),
            );
    }
    view
}

fn activity(snapshot: &AnalysisExploration, phase: Phase) -> String {
    snapshot
        .run
        .receipts
        .iter()
        .rev()
        .find(|receipt| {
            Phase::from_stage(receipt.stage) == Some(phase)
                && receipt.status != StageStatus::Pending
        })
        .map_or_else(
            || snapshot.run.status.label().to_owned(),
            |receipt| {
                format!(
                    "{} {}",
                    receipt.stage.label(),
                    receipt.status.label().to_lowercase()
                )
            },
        )
}

fn schema(snapshot: &AnalysisExploration, width: f32, kit: &Kit) -> El {
    let source = &snapshot.context;
    let preview_fields = source.observed_fields.iter().take(5).collect::<Vec<_>>();
    let root = "source".to_owned();
    let mut nodes = vec![GraphNode::new(root.clone(), source.source_title.clone())];
    let mut edges = Vec::new();
    for (index, column) in preview_fields.iter().enumerate() {
        let id = format!("field-{index}");
        nodes.push(GraphNode::new(id.clone(), column.name.clone()));
        edges.push(GraphEdge::new(root.clone(), id, GraphEdgeKind::Recorded));
    }
    let notes = format!(
        "{} rows profiled · {} of {} profiled fields shown",
        source.rows_profiled,
        preview_fields.len(),
        source.observed_fields.len()
    );
    let preview = visuals::relationship_graph(&nodes, &edges, 0, width, None, false, kit)
        .unwrap_or_else(|| {
            let labels = preview_fields
                .iter()
                .map(|column| column.name.as_str())
                .collect::<Vec<_>>();
            line(labels.join(" · "), kit)
        });
    rune::col()
        .gap(6.0)
        .min_w(0.0)
        .w_full()
        .child(quiet(notes, kit))
        .child(preview)
}

fn verification(snapshot: &AnalysisExploration, width: f32, kit: &Kit) -> El {
    let run = &snapshot.run;
    let receipt = run
        .receipts
        .iter()
        .find(|receipt| receipt.stage == Stage::Verify);
    let message = match receipt.map(|receipt| receipt.status) {
        Some(StageStatus::Complete) => "Source checked",
        Some(StageStatus::Failed) => "Source check failed",
        Some(StageStatus::Running) => "Checking source and evidence",
        Some(StageStatus::Skipped) => "Source check skipped",
        _ => "Source check pending",
    };
    let first = run.findings.iter().enumerate().find(|(_, finding)| {
        finding.lens == Some(run.lens) && finding.stage == crate::analysis::lens_stage(run.lens)
    });
    rune::col()
        .gap(8.0)
        .w_full()
        .min_w(0.0)
        .child(line(message, kit).role("status"))
        .children(first.map(|(index, finding)| finding_preview(index, finding, width, kit)))
}

fn publication(snapshot: &AnalysisExploration, width: f32, kit: &Kit) -> El {
    let run = &snapshot.run;
    let panel = rune::col().gap(8.0).w_full().min_w(0.0);
    if snapshot.publication.is_none() || !crate::analysis::published(run) {
        let message = match run.status {
            RunStatus::Completed => "No supported finding",
            RunStatus::Failed => "Publication failed",
            RunStatus::Cancelled => "Run cancelled",
            _ => "Preparing the publication",
        };
        return panel.child(heading(message, kit).role("status"));
    }
    let first = run.findings.iter().enumerate().find(|(_, finding)| {
        finding.lens == Some(run.lens)
            && finding.stage == crate::analysis::lens_stage(run.lens)
            && !matches!(
                finding.verification,
                Verification::Unsupported | Verification::Rejected
            )
    });
    panel.children(first.map(|(index, finding)| finding_preview(index, finding, width, kit)))
}

fn finding_preview(index: usize, finding: &Finding, width: f32, kit: &Kit) -> El {
    let visual = if let Some(chart) = &finding.chart {
        visuals::chart(chart, index, width, None, false, kit)
    } else if let Some(FindingData::Graph { nodes, edges }) = &finding.data {
        visuals::relationship_graph(nodes, edges, index, width, None, false, kit)
    } else {
        None
    };
    rune::col()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .child(heading(&finding.title, kit).role("heading"))
        .child(line(&finding.detail, kit))
        .children(
            finding
                .denominator
                .map(|n| quiet(format!("{n} observations"), kit)),
        )
        .children(visual)
        .children(
            finding
                .limitations
                .iter()
                .take(2)
                .map(|limit| quiet(limit, kit)),
        )
}

fn details(exploration: &Exploration, snapshot: &AnalysisExploration, kit: &Kit) -> El {
    let mut view = rune::col()
        .gap(6.0)
        .w_full()
        .min_w(0.0)
        .child(super::disclosure_header(
            "analysis-exploration-details",
            &icons::SOURCES,
            "Run details".to_owned(),
            exploration.details,
            |state: &mut State| {
                if let Some(exploration) = &mut state.analysis.exploration {
                    exploration.details = !exploration.details;
                }
            },
            kit,
        ));
    if exploration.details {
        view = view
            .child(quiet(
                format!("Policy {}", snapshot.context.policy_version),
                kit,
            ))
            .child(quiet(
                format!("Profile {}", snapshot.context.profile_job_id),
                kit,
            ))
            .child(quiet(format!("Job {}", snapshot.run.job_id), kit).wrap());
    }
    view
}
