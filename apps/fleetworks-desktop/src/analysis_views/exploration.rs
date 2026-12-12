//! Visual stages and evidence for a pinned dataset revision.

use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::ChartData;
use fleetworks_contracts::analysis::ChartKind;
use fleetworks_contracts::analysis::ChartMark;
use fleetworks_contracts::analysis::Finding;
use fleetworks_contracts::analysis::FindingData;
use fleetworks_contracts::analysis::GraphEdge;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::GraphNode;
use fleetworks_contracts::analysis::RunStatus;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::StageStatus;
use rune::Cx;
use rune::El;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::analysis::exploration::stage_findings;
use crate::analysis::exploration::Exploration;
use crate::analysis::exploration::Phase;
use crate::analysis::exploration::BACK_KEY;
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
                    .child(heading("Explore the dataset", kit).role("heading"))
                    .child(
                        quiet(
                            "Start an exploration or review saved evidence for this revision.",
                            kit,
                        )
                        .wrap(),
                    ),
            )
            .child(
                ActionButton::new("Open investigation")
                    .key(ENTRY_KEY)
                    .icon(&icons::OBSERVE)
                    .finish(MetalFinish::GoldCta)
                    .on_press_tx(State::open_analysis_exploration)
                    .build(kit, preferences, None),
            ),
        preferences,
    )
}

pub(super) fn page(
    state: &State,
    cx: &Cx<State>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    let exploration = state
        .analysis
        .exploration
        .as_ref()
        .filter(|item| item.open)?;
    let width = cx
        .layout_size("page-content")
        .map_or(550.0, |size| (size[0] - 64.0).max(220.0));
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
                .child(
                    ActionButton::new("Back to overview")
                        .key(BACK_KEY)
                        .icon(&icons::CHEVRON_LEFT)
                        .on_press_tx(State::close_analysis_exploration)
                        .build(kit, preferences, None),
                )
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
    let body = body.children(
        exploration
            .bookmark_error
            .as_ref()
            .map(|error| quiet(error, kit).role("alert").wrap()),
    );
    let body = if let Some(snapshot) = &exploration.snapshot {
        body.child(progress(
            state,
            exploration,
            snapshot,
            width,
            preferences,
            kit,
        ))
    } else if !exploration.checked && exploration.read_error.is_none() {
        body.child(quiet("Looking for a saved exploration…", kit).role("status"))
    } else {
        body.child(line("Explore this revision one lens at a time.", kit))
            .children(start_action(state, exploration, preferences, kit))
            .children(automatic_action(state, exploration, preferences, kit))
    };
    Some(crate::views::scroll(body, "analysis-exploration-scroll"))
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

fn automatic_action(
    state: &State,
    exploration: &Exploration,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    if exploration.automatic_remaining > 0 {
        return Some(
            ActionButton::new("Stop automatic follow-ups")
                .key("analysis-exploration-stop-automatic")
                .on_press(State::stop_automatic_analysis_exploration)
                .build(kit, preferences, None),
        );
    }
    if !exploration.checked
        || exploration.reading()
        || exploration.changing()
        || exploration.retrying_start()
        || !state.analysis_can_run()
        || !state.analysis_exploration_next_supported()
        || exploration.snapshot.is_some()
    {
        return None;
    }
    Some(
        ActionButton::new("Explore up to 3 lenses")
            .key("analysis-exploration-start-automatic")
            .on_press_tx(State::start_automatic_analysis_exploration)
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
    let reviewing = exploration.review_phase.filter(|phase| *phase <= live);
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
    let rail = Phase::ALL.into_iter().fold(
        rune::row()
            .key("analysis-studio-stages")
            .w_full()
            .flex_wrap()
            .gap(6.0)
            .role("group")
            .label("Dataset Studio stages")
            .focus_group(),
        |rail, phase| {
            let finish = if selected == phase {
                MetalFinish::GoldCta
            } else {
                MetalFinish::Gunmetal
            };
            rail.child(
                ActionButton::new(phase.label())
                    .key(phase.key())
                    .finish(finish)
                    .disabled(phase > live)
                    .on_press_tx(move |state: &mut State, tx| {
                        state.select_analysis_stage(phase, tx);
                    })
                    .build(kit, preferences, None)
                    .checked(selected == phase),
            )
        },
    );
    let mut controls = rune::row().flex_wrap().center_y().gap(8.0);
    if !crate::analysis::active(run) && exploration.bookmark_live.is_none() {
        controls = controls.children(start_action(state, exploration, preferences, kit));
    }
    if selected == Phase::Publish
        && snapshot.publication.is_some()
        && crate::analysis::published(run)
    {
        controls = controls
            .child(
                ActionButton::new("Open product and evidence")
                    .key(PRODUCT_KEY)
                    .icon(&icons::SOURCES)
                    .on_press_tx(State::open_analysis_exploration_product)
                    .build(kit, preferences, None),
            )
            .children(super::ask_product(
                state,
                run,
                run.lens.label(),
                preferences,
                kit,
            ));
    }
    controls = controls
        .children(automatic_action(state, exploration, preferences, kit))
        .child(
            ActionButton::new("View job")
                .key("analysis-exploration-job")
                .icon(&icons::JOBS)
                .on_press_tx(State::open_analysis_exploration_job)
                .build(kit, preferences, None),
        );
    if reviewing.is_some() {
        controls = controls.child(
            ActionButton::new(
                if crate::analysis::active(run)
                    || exploration.automatic_remaining > 0
                    || exploration.bookmark_live.is_some()
                {
                    "Return to live"
                } else {
                    "Latest stage"
                },
            )
            .key("analysis-exploration-live")
            .icon(&icons::CHEVRON_RIGHT)
            .on_press_tx(State::return_to_analysis_live)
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
    let candidates = stage_findings(snapshot, selected);
    let step = exploration
        .review_step
        .min(candidates.len().saturating_sub(1));
    let visual = match selected {
        Phase::Ingest => ingest(snapshot, kit),
        Phase::Initialize => schema(snapshot, width, kit),
        Phase::Explore if candidates.is_empty() => rune::col()
            .gap(8.0)
            .w_full()
            .child(line(&snapshot.context.selection_reason, kit).wrap())
            .child(schema(snapshot, width, kit)),
        Phase::Explore | Phase::Verify | Phase::Publish => finding_step(
            snapshot,
            selected,
            &candidates,
            step,
            width,
            preferences,
            kit,
        ),
    };
    let terminal_reason = if run.status == RunStatus::Failed {
        run.receipts
            .iter()
            .find(|receipt| receipt.status == StageStatus::Failed)
            .and_then(|receipt| receipt.detail.as_deref())
    } else {
        None
    };
    let (x, y) = exploration.entry_offset;
    let transition = if preferences.reduced_motion || (x == 0.0 && y == 0.0) {
        rune::Transition::none()
    } else {
        let mut transition = rune::Transition::offset(x, y);
        transition.insertion.opacity = 0.88;
        transition.springs(rune::SpringPair::new(
            rune::Spring::new(0.08, 0.0),
            rune::Spring::NONE,
        ))
    };
    let stage = super::panel(
        rune::col()
            .w_full()
            .min_w(0.0)
            .gap(10.0)
            .child(
                heading(selected.title(), kit)
                    .key("analysis-exploration-heading")
                    .role("heading")
                    .wrap(),
            )
            .child(visual)
            .children(
                (selected == Phase::Publish
                    && snapshot.publication.is_some()
                    && crate::analysis::published(run))
                .then(|| evidence_path(exploration, snapshot, preferences, kit)),
            )
            .children((selected != Phase::Ingest).then(|| stage_receipts(snapshot, selected, kit))),
        preferences,
    )
    .key(format!("analysis-studio-stage-{}-{step}", selected.key()))
    .animated_changes()
    .transition(transition);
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
            snapshot
                .stop_reason()
                .map(|reason| quiet(reason, kit).wrap()),
        )
        .children((exploration.automatic_remaining > 0).then(|| {
            quiet(
                if reviewing.is_some() && !crate::analysis::active(run) {
                    "Automatic exploration will continue when you return to the live stage."
                        .to_owned()
                } else {
                    format!(
                        "Automatic exploration · {} follow-ups available",
                        exploration.automatic_remaining
                    )
                },
                kit,
            )
        }))
        .children(
            (state.analysis_exploration_next_supported() && snapshot.can_advance())
                .then(|| quiet(format!("Remaining lenses · {}", followups.join(", ")), kit)),
        )
        .child(controls)
        .child(rail)
        .child(bookmark_controls(state, exploration, preferences, kit))
        .child(stage)
        .child(details(exploration, snapshot, kit))
}

fn bookmark_controls(
    state: &State,
    exploration: &Exploration,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let available = state.can_save_analysis_position();
    let controls = rune::row().gap(6.0).flex_wrap().center_y();
    if !available && !exploration.bookmark_loading && exploration.bookmark.is_none() {
        return controls;
    }
    controls
        .child(
            ActionButton::new("Save place")
                .key("analysis-studio-save-position")
                .disabled(!available)
                .busy(exploration.bookmark_loading)
                .on_press(State::save_analysis_position)
                .build(kit, preferences, None),
        )
        .children(exploration.bookmark.as_ref().map(|_| {
            ActionButton::new("Resume saved place")
                .key("analysis-studio-resume-position")
                .disabled(!available)
                .on_press_tx(State::restore_analysis_position)
                .build(kit, preferences, None)
        }))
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
    let fields = preview_fields
        .iter()
        .map(|column| {
            ChartMark::new(
                column.name.clone(),
                source.rows_profiled.saturating_sub(column.missing).into(),
            )
        })
        .collect();
    let completeness = (source.rows_profiled > 0)
        .then(|| ChartData::new(ChartKind::Bars, "populated rows", fields));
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
        .children(
            completeness
                .as_ref()
                .and_then(|chart| visuals::chart(chart, 0, width, None, false, kit)),
        )
        .child(preview)
}

fn ingest(snapshot: &AnalysisExploration, kit: &Kit) -> El {
    rune::col()
        .gap(6.0)
        .w_full()
        .child(line("Source saved for analysis", kit))
        .child(
            quiet(
                format!(
                    "{} · Revision {}",
                    snapshot.context.source_title, snapshot.run.scope.revision
                ),
                kit,
            )
            .wrap(),
        )
        .child(
            quiet(
                format!(
                    "{} rows profiled · {} fields observed",
                    snapshot.context.rows_profiled,
                    snapshot.context.observed_fields.len()
                ),
                kit,
            )
            .wrap(),
        )
}

fn finding_step(
    snapshot: &AnalysisExploration,
    phase: Phase,
    candidates: &[(usize, &Finding)],
    step: usize,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let run = &snapshot.run;
    let mut content = rune::col().gap(8.0).w_full().min_w(0.0);
    if phase == Phase::Verify {
        let receipt = run
            .receipts
            .iter()
            .find(|receipt| receipt.stage == Stage::Verify);
        let label = match receipt.map(|receipt| receipt.status) {
            Some(StageStatus::Complete) => "Verification finished",
            Some(StageStatus::Failed) => "Source check failed",
            Some(StageStatus::Running) => "Checking source and evidence",
            Some(StageStatus::Skipped) => "Source check skipped",
            _ => "Source check pending",
        };
        content = content.child(quiet(label, kit).role("status"));
    } else if phase == Phase::Explore {
        content = content.child(quiet(&snapshot.context.selection_reason, kit).wrap());
    }
    let Some((index, finding)) = candidates.get(step) else {
        let label = match run.status {
            RunStatus::Completed => "No supported finding",
            RunStatus::Failed => "Analysis failed",
            RunStatus::Cancelled => "Run cancelled",
            _ => "Waiting for saved findings…",
        };
        return content.child(line(label, kit).role("status"));
    };
    if candidates.len() > 1 {
        let mut actions = rune::row().gap(6.0).flex_wrap().center_y().child(quiet(
            format!("Finding {} of {}", step + 1, candidates.len()),
            kit,
        ));
        for (target, label, offset, key) in [
            (
                step.checked_sub(1),
                "Previous finding ↑",
                -14.0,
                "analysis-studio-prev-step",
            ),
            (
                (step + 1 < candidates.len()).then_some(step + 1),
                "Next finding ↓",
                14.0,
                "analysis-studio-next-step",
            ),
        ] {
            actions = actions.child(
                ActionButton::new(label)
                    .key(key)
                    .disabled(target.is_none())
                    .on_press(move |state: &mut State| {
                        if let (Some(target), Some(exploration)) =
                            (target, &mut state.analysis.exploration)
                        {
                            exploration.review_phase = Some(phase);
                            exploration.review_step = target;
                            exploration.entry_offset = (0.0, offset);
                        }
                    })
                    .build(kit, preferences, None),
            );
        }
        content = content.child(actions);
    }
    if matches!(phase, Phase::Verify | Phase::Publish) {
        content = content.children(super::published_coverage(run, kit));
    }
    content.child(finding_preview(*index, finding, width, kit))
}

fn finding_preview(index: usize, finding: &Finding, width: f32, kit: &Kit) -> El {
    let visual = if let Some(chart) = &finding.chart {
        visuals::chart(chart, index, width, None, false, kit)
    } else if let Some(FindingData::Graph { nodes, edges }) = &finding.data {
        visuals::relationship_graph(nodes, edges, index, width, None, false, kit)
    } else if let Some(FindingData::Table { columns, rows }) = &finding.data {
        Some(super::value_table(columns, rows, width < 640.0, None, kit))
    } else {
        None
    };
    rune::col()
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .child(heading(&finding.title, kit).role("heading"))
        .child(line(&finding.detail, kit).wrap())
        .child({
            let (icon, tone) = super::verification_signal(finding.verification);
            ui_components::status_pill(finding.verification.label(), Some(icon), tone, kit)
        })
        .children(
            finding
                .denominator
                .map(|n| quiet(format!("{n} observations"), kit)),
        )
        .children(visual)
        .children(finding.limitations.iter().map(|limit| quiet(limit, kit)))
}

fn evidence_path(
    exploration: &Exploration,
    snapshot: &AnalysisExploration,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let mut view = rune::col()
        .key("analysis-studio-evidence-path")
        .gap(7.0)
        .w_full()
        .child(super::disclosure_header(
            "analysis-studio-evidence-path-toggle",
            &icons::ROUTE,
            "Evidence path".to_owned(),
            exploration.evidence_path,
            |state: &mut State| {
                if let Some(exploration) = &mut state.analysis.exploration {
                    exploration.evidence_path = !exploration.evidence_path;
                }
            },
            kit,
        ));
    if exploration.evidence_path {
        let mut path = rune::row()
            .role("group")
            .label("Source to publication")
            .w_full()
            .gap(6.0)
            .flex_wrap()
            .center_y();
        for (phase, label) in [
            (Phase::Ingest, "Dataset revision"),
            (Phase::Explore, "Analysis"),
            (Phase::Verify, "Verification receipt"),
            (Phase::Publish, "Saved product"),
        ] {
            if phase != Phase::Ingest {
                path = path.child(rune::icon(&icons::CHEVRON_RIGHT, 12.0).a11y_hidden());
            }
            path = path.child(
                ActionButton::new(label)
                    .key(format!("analysis-studio-provenance-{}", phase.key()))
                    .on_press_tx(move |state: &mut State, tx| {
                        state.select_analysis_stage(phase, tx);
                    })
                    .build(kit, preferences, None),
            );
        }
        view = view.child(path).child(
            quiet(
                format!(
                    "{} · Revision {} · {}",
                    snapshot.context.source_title,
                    snapshot.run.scope.revision,
                    snapshot.run.lens.label(),
                ),
                kit,
            )
            .wrap(),
        );
    }
    view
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
