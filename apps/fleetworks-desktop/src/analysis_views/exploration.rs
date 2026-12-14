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
use rune::Tx;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::analysis::exploration::stage_findings;
use crate::analysis::exploration::Exploration;
use crate::analysis::exploration::Phase;
use crate::analysis::exploration::StudioView;
use crate::analysis::exploration::BACK_KEY;
use crate::analysis::exploration::ENTRY_KEY;
use crate::analysis::exploration::EVIDENCE_BACK_KEY;
use crate::analysis::exploration::EVIDENCE_KEY;
use crate::analysis::exploration::PRODUCT_KEY;
use crate::analysis::exploration::SOURCE_EXAMPLES_KEY;
use crate::app::State;
use crate::icons;
use crate::material::MetalFinish;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::views::count_label;
use crate::views::count_with_total;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

use super::counts;
use super::visuals;

// Group names and values come from the dataset and can be wider than the compact stage.
const FIELD_ACTION_MAX_WIDTH: f32 = 208.0;
const FINDINGS_KEY: &str = "analysis-studio-findings";
const FILTER_KEY: &str = "analysis-studio-filter";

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
        .layout_size("analysis-exploration-scroll")
        .or_else(|| cx.layout_size("page-content"))
        .map_or(550.0, |size| (size[0] - 40.0).max(220.0));
    let has_snapshot = exploration.snapshot.is_some();
    let body = rune::col()
        .key("analysis-exploration-body")
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .children((!has_snapshot).then(|| {
            rune::row()
                .flex_wrap()
                .center_y()
                .gap(8.0)
                .child(back_action(preferences, kit))
                .child(
                    heading(&exploration.source_title, kit)
                        .role("heading")
                        .min_w(0.0)
                        .shrink()
                        .wrap_anywhere(),
                )
                .child(
                    quiet(format!("Revision {}", exploration.scope.revision), kit)
                        .min_w(0.0)
                        .shrink()
                        .wrap_anywhere(),
                )
        }))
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
                .child(
                    line(message, kit)
                        .role("status")
                        .min_w(0.0)
                        .shrink()
                        .wrap_anywhere(),
                )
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
                .map(|error| line(error, kit).role("alert").wrap_anywhere()),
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
    let mut controls = rune::row().flex_wrap().center_y().gap(6.0);
    let next_phase = Phase::ALL
        .into_iter()
        .find(|phase| *phase > selected && *phase <= live);
    let primary = if let Some(phase) = next_phase {
        let label = match phase {
            Phase::Publish => "View product",
            next => next.label(),
        };
        Some(
            ActionButton::new(label)
                .key("analysis-studio-next-stage")
                .icon(&icons::CHEVRON_RIGHT)
                .finish(MetalFinish::Fractured)
                .on_press_tx(move |state: &mut State, tx| state.select_analysis_stage(phase, tx))
                .build(kit, preferences, None),
        )
    } else if !crate::analysis::active(run) && exploration.bookmark_live.is_none() {
        start_action(state, exploration, preferences, kit)
    } else {
        None
    };
    let published = selected == Phase::Publish
        && snapshot.publication.is_some()
        && crate::analysis::published(run);
    if published {
        controls = controls.child(
            ActionButton::new("Open product and evidence")
                .key(PRODUCT_KEY)
                .icon(&icons::SOURCES)
                .on_press_tx(State::open_analysis_exploration_product)
                .build(kit, preferences, None),
        );
    }
    if published || width < 690.0 {
        controls = controls.child(view_job_action(preferences, kit));
    }
    if reviewing.is_some() {
        controls = controls.child(return_action(exploration, run, preferences, kit));
    }
    if state.analysis_can_cancel(run.status) {
        controls = controls.child(cancel_action(exploration, preferences, kit));
    }
    controls = controls.children(automatic_action(state, exploration, preferences, kit));
    let candidates = stage_findings(snapshot, selected);
    let step = exploration
        .review_step
        .min(candidates.len().saturating_sub(1));
    let chosen = candidates.get(step).copied();
    let can_inspect = chosen.is_some();
    let sidebar = !exploration.studio.focus && width >= 770.0;
    let inspector = !exploration.studio.focus && width >= 940.0 && !state.inbox_is_docked();
    let visual_width =
        (width - if sidebar { 184.0 } else { 0.0 } - if inspector { 250.0 } else { 0.0 } - 26.0)
            .clamp(220.0, 1024.0);
    let visual = match selected {
        Phase::Ingest => ingest(snapshot, kit),
        Phase::Initialize => schema(snapshot, visual_width, kit),
        Phase::Explore if candidates.is_empty() => rune::col()
            .gap(8.0)
            .w_full()
            .child(line(counts::reason(&snapshot.context.selection_reason), kit).wrap_anywhere())
            .child(schema(snapshot, visual_width, kit)),
        Phase::Explore | Phase::Verify | Phase::Publish => finding_step(
            snapshot,
            selected,
            &candidates,
            step,
            visual_width,
            inspector,
            sidebar,
            &exploration.studio,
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
            .padding(4.0)
            .children(chosen.is_none().then(|| {
                heading(selected.title(), kit)
                    .key("analysis-exploration-heading")
                    .role("heading")
            }))
            .child(visual)
            .children(
                (published && !sidebar)
                    .then(|| evidence_path(exploration, snapshot, preferences, kit)),
            )
            .children(
                (selected != Phase::Ingest
                    && (chosen.is_none() || selected == Phase::Verify || exploration.details))
                    .then(|| stage_receipts(snapshot, selected, kit)),
            ),
        preferences,
    )
    .key(format!("analysis-studio-stage-{}-{step}", selected.key()))
    .animated_changes()
    .transition(transition);
    if !inspector && exploration.studio.evidence_opener.is_some() && can_inspect {
        if let Some((index, finding)) = chosen {
            return rune::col()
                .w_full()
                .gap(10.0)
                .child(
                    ActionButton::new("Back to analysis")
                        .key(EVIDENCE_BACK_KEY)
                        .icon(&icons::CHEVRON_LEFT)
                        .on_press_tx(|state: &mut State, tx| {
                            if let Some(view) = &mut state.analysis.exploration {
                                view.studio.leave_evidence(tx);
                            }
                        })
                        .build(kit, preferences, None),
                )
                .child(evidence_inspector(
                    snapshot,
                    index,
                    finding,
                    &exploration.studio,
                    preferences,
                    kit,
                ));
        }
    }
    let workspace =
        rune::row()
            .key("analysis-studio-workspace")
            .gap(12.0)
            .w_full()
            .min_w(0.0)
            .children(sidebar.then(|| {
                step_rail(snapshot, selected, &candidates, step, preferences, kit).w(172.0)
            }))
            .child(stage.grow(1.0))
            .children(inspector.then(|| {
                chosen
                    .map_or_else(
                        || source_inspector(snapshot, preferences, kit),
                        |(index, finding)| {
                            evidence_inspector(
                                snapshot,
                                index,
                                finding,
                                &exploration.studio,
                                preferences,
                                kit,
                            )
                        },
                    )
                    .w(238.0)
            }));
    let title = rune::col()
        .min_w(146.0)
        .grow(1.0)
        .gap(3.0)
        .child(title_label(&exploration.source_title, kit))
        .child(
            quiet(
                format!("{} · Revision {}", run.lens.label(), run.scope.revision),
                kit,
            )
            .wrap_anywhere(),
        );
    let ask = published
        .then(|| super::ask_product(state, run, run.lens.label(), preferences, kit))
        .flatten();
    let header_actions = rune::row()
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .children((width >= 800.0).then(|| save_action(state, exploration, preferences, kit)))
        .children(
            (width >= 800.0 && exploration.bookmark.is_some())
                .then(|| resume_action(state, preferences, kit)),
        )
        .children(
            (width >= 690.0)
                .then(|| {
                    if published {
                        ask
                    } else {
                        Some(view_job_action(preferences, kit))
                    }
                })
                .flatten(),
        )
        .children(primary)
        .child(
            ActionButton::new("More")
                .key("analysis-studio-more")
                .icon(&icons::CHEVRON_DOWN)
                .on_press(|state: &mut State| {
                    if let Some(exploration) = &mut state.analysis.exploration {
                        exploration.studio.show_menu = !exploration.studio.show_menu;
                    }
                })
                .build(kit, preferences, None)
                .expanded(exploration.studio.show_menu),
        );
    let show_aux = exploration.studio.show_menu
        || reviewing.is_some()
        || state.analysis_can_cancel(run.status)
        || exploration.automatic_remaining > 0;
    let overflow = show_aux.then(|| {
        let menu = if exploration.studio.show_menu {
            controls
                .children(
                    (next_phase.is_some()
                        && !crate::analysis::active(run)
                        && exploration.bookmark_live.is_none())
                    .then(|| start_action(state, exploration, preferences, kit))
                    .flatten(),
                )
                .child(bookmark_controls(
                    state,
                    exploration,
                    width < 800.0,
                    preferences,
                    kit,
                ))
                .children(
                    (published && width < 690.0)
                        .then(|| super::ask_product(state, run, run.lens.label(), preferences, kit))
                        .flatten(),
                )
                .child(details(exploration, snapshot, kit))
        } else {
            let mut live_actions = rune::row().gap(6.0).flex_wrap().center_y();
            if reviewing.is_some() {
                live_actions =
                    live_actions.child(return_action(exploration, run, preferences, kit));
            }
            if state.analysis_can_cancel(run.status) {
                live_actions = live_actions.child(cancel_action(exploration, preferences, kit));
            }
            live_actions.children(automatic_action(state, exploration, preferences, kit))
        };
        super::panel(menu, preferences)
    });
    let focus_action = ActionButton::new(if exploration.studio.focus {
        "Show panels"
    } else {
        "Focus"
    })
    .key("analysis-studio-focus")
    .on_press(|state: &mut State| {
        if let Some(exploration) = &mut state.analysis.exploration {
            exploration.studio.focus = !exploration.studio.focus;
            exploration.studio.evidence_opener = None;
        }
    })
    .build(kit, preferences, None);
    rune::col()
        .w_full()
        .min_w(0.0)
        .gap(12.0)
        .child(
            rune::row()
                .w_full()
                .flex_wrap()
                .center_y()
                .gap(8.0)
                .child(back_action(preferences, kit))
                .child(title)
                .child(header_actions),
        )
        .child(
            rune::row()
                .w_full()
                .center_y()
                .flex_wrap()
                .gap(6.0)
                .child(rail.grow(1.0).min_w(0.0))
                .children((width >= 700.0).then_some(focus_action)),
        )
        .children(overflow)
        .children(terminal_reason.map(|reason| line(reason, kit).role("alert").wrap_anywhere()))
        .children(
            (!published && !crate::analysis::active(run))
                .then(|| {
                    snapshot
                        .stop_reason()
                        .map(|reason| quiet(reason, kit).wrap_anywhere())
                })
                .flatten(),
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
        .child(workspace)
}

fn return_action(
    exploration: &Exploration,
    run: &fleetworks_contracts::analysis::AnalysisRun,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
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
    .build(kit, preferences, None)
}

fn cancel_action(exploration: &Exploration, preferences: ViewPreferences, kit: &Kit) -> El {
    ActionButton::new("Cancel run")
        .key("analysis-exploration-cancel")
        .disabled(exploration.reading() || exploration.changing())
        .on_press(State::cancel_analysis_exploration)
        .build(kit, preferences, None)
}

fn save_action(
    state: &State,
    exploration: &Exploration,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    ActionButton::new("Save place")
        .key("analysis-studio-save-position")
        .icon(&icons::PAPERCLIP)
        .disabled(!state.can_save_analysis_position())
        .busy(exploration.bookmark_loading)
        .on_press(State::save_analysis_position)
        .build(kit, preferences, None)
}

fn view_job_action(preferences: ViewPreferences, kit: &Kit) -> El {
    ActionButton::new("View job")
        .key("analysis-exploration-job")
        .icon(&icons::JOBS)
        .on_press_tx(State::open_analysis_exploration_job)
        .build(kit, preferences, None)
}

fn back_action(preferences: ViewPreferences, kit: &Kit) -> El {
    ActionButton::icon_only("Back to overview", &icons::CHEVRON_LEFT)
        .key(BACK_KEY)
        .on_press_tx(State::close_analysis_exploration)
        .build(kit, preferences, None)
}

fn bookmark_controls(
    state: &State,
    exploration: &Exploration,
    compact: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    rune::row()
        .gap(6.0)
        .flex_wrap()
        .center_y()
        .children(compact.then(|| save_action(state, exploration, preferences, kit)))
        .children(
            (compact && exploration.bookmark.is_some())
                .then(|| resume_action(state, preferences, kit)),
        )
}

fn resume_action(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    ActionButton::new("Resume saved place")
        .key("analysis-studio-resume-position")
        .disabled(!state.can_save_analysis_position())
        .on_press_tx(State::restore_analysis_position)
        .build(kit, preferences, None)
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
                                "{} · {} read",
                                receipt.stage.label(),
                                count_label(receipt.rows_read, "row")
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
                    .map(|detail| quiet(detail, kit).wrap_anywhere()),
            );
    }
    view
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
        "{} profiled · {} of {} shown",
        count_label(source.rows_profiled, "row"),
        preview_fields.len(),
        count_label(source.observed_fields.len() as u64, "profiled field")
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
            line(labels.join(" · "), kit).wrap_anywhere()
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
            .wrap_anywhere(),
        )
        .child(
            quiet(
                format!(
                    "{} profiled · {} observed",
                    count_label(snapshot.context.rows_profiled, "row"),
                    count_label(snapshot.context.observed_fields.len() as u64, "field")
                ),
                kit,
            )
            .wrap(),
        )
}

fn section_name(label: impl Into<String>, kit: &Kit) -> El {
    rune::text(label.into())
        .font(kit.ty.small_medium)
        .color(kit.c.text_muted)
        .wrap()
}

fn title_label(label: impl Into<String>, kit: &Kit) -> El {
    rune::text(label.into())
        .font(rune::TextStyle {
            size: 20.0,
            line_height: 25.0,
            ..kit.ty.body_medium
        })
        .color(kit.c.text_base)
        .role("heading")
        .wrap_anywhere()
}

fn focus_control(tx: &mut Tx, key: &str) {
    tx.focus(key, tx.focus_visible());
    tx.scroll_into_view(key);
}

fn finding_key(step: usize) -> String {
    format!("analysis-studio-finding-{step}")
}

fn select_step(phase: Phase, step: usize, sidebar: bool) -> impl Fn(&mut State, &mut Tx) + Copy {
    move |state, tx| {
        state.select_studio_finding(phase, step);
        // The compact list closes on selection, while the rail stays visible.
        if sidebar {
            focus_control(tx, &finding_key(step));
        } else {
            focus_control(tx, FINDINGS_KEY);
        }
    }
}

fn finding_button(
    button: ActionButton,
    activate: impl Fn(&mut State, &mut Tx) + Copy + 'static,
    handle_return: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let button = button.on_press_tx(activate).build(kit, preferences, None);
    if !handle_return {
        return button;
    }
    button.on_key(move |state: &mut State, event, tx| {
        if event.key != rune::Key::Enter || event.mods != rune::Mods::default() {
            return false;
        }
        if !tx.key_repeat() {
            activate(state, tx);
        }
        true
    })
}

fn toggle_findings(state: &mut State, _: &mut Tx) {
    if let Some(exploration) = &mut state.analysis.exploration {
        exploration.studio.show_findings = !exploration.studio.show_findings;
    }
}

fn step_links(
    phase: Phase,
    findings: &[(usize, &Finding)],
    selected: usize,
    sidebar: bool,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let mut list = rune::col()
        .w_full()
        .min_w(0.0)
        .gap(5.0)
        .role("group")
        .label("Analysis steps");
    for (step, (_, finding)) in findings.iter().enumerate() {
        let title = finding
            .chart
            .as_ref()
            .and_then(paired_group)
            .map_or_else(|| finding.title.clone(), |group| format!("By {group}"));
        // The narrow rail otherwise clips every "Distribution of …" before the field name.
        let label = if sidebar && finding.stage == Stage::Extract {
            title
                .strip_prefix("Distribution of ")
                .filter(|field| !field.trim().is_empty())
                .unwrap_or(&title)
        } else {
            &title
        };
        list = list.child(
            finding_button(
                ActionButton::new(label)
                    .key(finding_key(step))
                    .icon(&icons::OBSERVE)
                    .truncate_label()
                    .finish(if step == selected {
                        MetalFinish::Gunmetal
                    } else {
                        MetalFinish::ObsidianPill
                    }),
                select_step(phase, step, sidebar),
                !sidebar,
                preferences,
                kit,
            )
            .label(title)
            .checked(step == selected)
            .w_full()
            .help(finding.title.clone()),
        );
    }
    list.children((findings.len() > 1).then(|| {
        let can_go_back = selected > 0;
        let can_go_forward = selected + 1 < findings.len();
        rune::row()
            .flex_wrap()
            .gap(4.0)
            .child(finding_button(
                ActionButton::new("Previous")
                    .key("analysis-studio-prev-step")
                    .disabled(!can_go_back),
                select_step(phase, selected.saturating_sub(1), sidebar),
                !sidebar && can_go_back,
                preferences,
                kit,
            ))
            .child(finding_button(
                ActionButton::new("Next")
                    .key("analysis-studio-next-step")
                    .disabled(!can_go_forward),
                select_step(phase, selected + 1, sidebar),
                !sidebar && can_go_forward,
                preferences,
                kit,
            ))
    }))
}

fn step_rail(
    snapshot: &AnalysisExploration,
    phase: Phase,
    findings: &[(usize, &Finding)],
    selected: usize,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let mut rail = rune::col()
        .key("analysis-studio-step-rail")
        .min_w(0.0)
        .gap(10.0);
    if !findings.is_empty() {
        rail = rail
            .child(section_name(
                format!(
                    "{} · {}",
                    if phase == Phase::Explore {
                        "Analysis steps"
                    } else {
                        "Findings"
                    },
                    findings.len()
                ),
                kit,
            ))
            .child(step_links(
                phase,
                findings,
                selected,
                true,
                preferences,
                kit,
            ));
    }
    rail = rail
        .child(section_name("Dataset", kit))
        .child(
            ActionButton::new("Source details")
                .key("analysis-studio-source")
                .icon(&icons::DATA)
                .on_press_tx(|state: &mut State, tx| state.select_analysis_stage(Phase::Ingest, tx))
                .build(kit, preferences, None),
        )
        .child(
            ActionButton::new("Field profile")
                .key("analysis-studio-field-profile")
                .icon(&icons::FIELD)
                .on_press_tx(|state: &mut State, tx| {
                    state.select_analysis_stage(Phase::Initialize, tx)
                })
                .build(kit, preferences, None),
        );
    if phase == Phase::Explore {
        rail = rail.child(section_name("Fields", kit)).child(
            snapshot
                .context
                .observed_fields
                .iter()
                .take(8)
                .fold(rune::col().gap(6.0), |fields, field| {
                    fields.child(quiet(&field.name, kit).wrap_anywhere())
                }),
        );
    }
    if snapshot.publication.is_some() {
        rail = rail
            .child(
                ActionButton::new("Evidence path")
                    .key("analysis-studio-provenance")
                    .icon(&icons::ROUTE)
                    .on_press_tx(|state: &mut State, tx| {
                        state.select_analysis_stage(Phase::Verify, tx)
                    })
                    .build(kit, preferences, None),
            )
            .child(ui_components::status_pill(
                "Published",
                Some(&icons::CHECK),
                crate::theme::StatusTone::Ok,
                kit,
            ));
    }
    super::panel(rail, preferences)
}

#[allow(clippy::too_many_arguments)]
fn finding_step(
    snapshot: &AnalysisExploration,
    phase: Phase,
    candidates: &[(usize, &Finding)],
    step: usize,
    width: f32,
    docked_inspector: bool,
    sidebar: bool,
    view: &StudioView,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let run = &snapshot.run;
    let mut content = rune::col().gap(10.0).w_full().min_w(0.0);
    let Some(&(index, finding)) = candidates.get(step) else {
        let label = match run.status {
            RunStatus::Completed => "No supported finding",
            RunStatus::Failed => "Analysis failed",
            RunStatus::Cancelled => "Run cancelled",
            _ => "Waiting for saved findings…",
        };
        return content.child(line(label, kit).role("status"));
    };
    let (icon, tone) = super::verification_signal(finding.verification);
    let mut topline = rune::row()
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .child(ui_components::status_pill(
            finding.verification.label(),
            Some(icon),
            tone,
            kit,
        ))
        .children(super::published_coverage(run, kit));
    if !sidebar && candidates.len() > 1 {
        topline = topline.child(
            finding_button(
                ActionButton::new(format!("Findings {} of {}", step + 1, candidates.len()))
                    .key(FINDINGS_KEY)
                    .icon(&icons::CHEVRON_DOWN),
                toggle_findings,
                true,
                preferences,
                kit,
            )
            .help("Findings")
            .expanded(view.show_findings),
        );
    }
    content = content.child(topline);
    if view.show_findings && !sidebar {
        content = content.child(step_links(phase, candidates, step, false, preferences, kit));
    }
    content = content
        .child(
            title_label(
                if phase == Phase::Verify {
                    "Evidence path"
                } else {
                    &finding.title
                },
                kit,
            )
            .key("analysis-exploration-heading"),
        )
        .child(
            line(
                if phase == Phase::Verify {
                    finding.title.clone()
                } else {
                    counts::detail(finding, run.lens)
                },
                kit,
            )
            .wrap_anywhere(),
        );
    if phase == Phase::Verify {
        let receipt = run
            .receipts
            .iter()
            .find(|receipt| receipt.stage == Stage::Verify);
        let coverage = receipt
            .filter(|entry| entry.status != StageStatus::Pending)
            .map(|entry| {
                format!(
                    "{} examined",
                    count_with_total(entry.rows_read, entry.rows_total, "row")
                )
            })
            .unwrap_or_else(|| "Awaiting verification receipt".to_owned());
        let result = receipt.map_or("Pending", |entry| entry.status.label());
        let rows = vec![
            vec![
                "Source".into(),
                snapshot.context.source_title.clone(),
                run.scope.revision.clone(),
            ],
            vec!["Coverage".into(), coverage, result.into()],
            vec![
                "Method".into(),
                finding.method.clone(),
                finding.verification.label().into(),
            ],
        ];
        content = content.child(super::value_table(
            &["Check".into(), "Evidence".into(), "Result".into()],
            &rows,
            width < 530.0,
            None,
            kit,
        ));
    } else {
        content = content.child(finding_visual(
            snapshot,
            phase,
            candidates,
            step,
            index,
            finding,
            width,
            docked_inspector,
            sidebar,
            view,
            preferences,
            kit,
        ));
    }
    if !docked_inspector {
        content = content.child(
            ActionButton::new("Evidence")
                .key(EVIDENCE_KEY)
                .icon(&icons::SOURCES)
                .on_press_tx(|state: &mut State, tx| {
                    if let Some(exploration) = &mut state.analysis.exploration {
                        exploration.studio.inspect_evidence(EVIDENCE_KEY, tx);
                    }
                })
                .build(kit, preferences, None),
        );
    }
    content.children(
        finding
            .limitations
            .iter()
            .map(|limit| quiet(limit, kit).wrap_anywhere()),
    )
}

fn paired_group(chart: &ChartData) -> Option<&str> {
    // Only paired change findings use the axis label for a grouping field.
    (chart.kind == ChartKind::Paired)
        .then_some(chart.x_label.as_deref())
        .flatten()
}

fn filter_mark_label(mark: &ChartMark) -> String {
    match mark.section.as_deref() {
        Some(section) if !section.is_empty() => format!("{section} · {}", mark.label),
        _ => mark.label.clone(),
    }
}

#[allow(clippy::too_many_arguments)]
fn finding_visual(
    snapshot: &AnalysisExploration,
    phase: Phase,
    candidates: &[(usize, &Finding)],
    step: usize,
    index: usize,
    finding: &Finding,
    width: f32,
    docked_inspector: bool,
    sidebar: bool,
    view: &StudioView,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let chart = finding.chart.as_ref();
    let graph = match &finding.data {
        Some(FindingData::Graph { nodes, edges }) => Some((nodes.as_slice(), edges.as_slice())),
        _ => None,
    };
    let mark = chart.and_then(|chart| {
        view.selected_mark
            .or(view.filter)
            .or_else(|| (!chart.marks.is_empty()).then_some(0))
    });
    let separate = !docked_inspector && !view.focus;
    let mut controls = rune::row().gap(6.0).center_y().flex_wrap();
    if let Some(chart) = chart {
        if phase == Phase::Explore {
            let group = paired_group(chart).or_else(|| {
                (chart.kind == ChartKind::Paired && step == 0)
                    .then_some(snapshot.run.scope.group_field.as_deref())
                    .flatten()
            });
            if let Some(group) = group {
                let choices = candidates
                    .iter()
                    .enumerate()
                    .filter_map(|(position, (_, other))| {
                        if position == step {
                            return None;
                        }
                        let label = paired_group(other.chart.as_ref()?)?;
                        if label == group {
                            return None;
                        }
                        let label = format!("Group by {label}");
                        Some(
                            ActionButton::new(&label)
                                .key(format!("analysis-studio-group-{position}"))
                                .truncate_label()
                                .on_press_tx(select_step(phase, position, sidebar))
                                .build(kit, preferences, None)
                                .max_w(FIELD_ACTION_MAX_WIDTH)
                                .help(label),
                        )
                    });
                controls = controls
                    .child(
                        quiet(format!("Grouped by {group}"), kit)
                            .min_w(0.0)
                            .shrink()
                            .wrap_anywhere(),
                    )
                    .children(choices);
            }
            if chart.marks.len() > 1 {
                let label = view
                    .filter
                    .and_then(|index| chart.marks.get(index))
                    .map_or("Filter · All".to_owned(), |mark| {
                        format!("Filter · {}", filter_mark_label(mark))
                    });
                controls = controls.child(
                    ActionButton::new(&label)
                        .key(FILTER_KEY)
                        .icon(&icons::CHEVRON_DOWN)
                        .truncate_label()
                        .on_press(|state: &mut State| {
                            if let Some(exploration) = &mut state.analysis.exploration {
                                exploration.studio.show_filters = !exploration.studio.show_filters;
                            }
                        })
                        .build(kit, preferences, None)
                        .max_w(FIELD_ACTION_MAX_WIDTH)
                        .help(label)
                        .expanded(view.show_filters),
                );
            }
        }
    }
    if chart.is_some() || graph.is_some() {
        controls = controls.child(rune::spacer());
        for (is_table, label, key) in [
            (
                false,
                if graph.is_some() { "Graph" } else { "Chart" },
                "analysis-studio-chart",
            ),
            (true, "Table", "analysis-studio-table"),
        ] {
            controls = controls.child(
                ActionButton::new(label)
                    .key(key)
                    .finish(if view.table == is_table {
                        MetalFinish::Gunmetal
                    } else {
                        MetalFinish::ObsidianPill
                    })
                    .on_press(move |state: &mut State| {
                        if let Some(exploration) = &mut state.analysis.exploration {
                            exploration.studio.table = is_table;
                        }
                    })
                    .build(kit, preferences, None)
                    .checked(view.table == is_table),
            );
        }
    }
    let mut content = rune::col().w_full().min_w(0.0).gap(7.0).child(controls);
    if view.show_filters && phase == Phase::Explore {
        if let Some(chart) = chart {
            let mut filters = rune::row().gap(4.0).flex_wrap();
            for (choice, label) in std::iter::once((None, "All".to_owned())).chain(
                chart
                    .marks
                    .iter()
                    .take(32)
                    .enumerate()
                    .map(|(index, mark)| (Some(index), filter_mark_label(mark))),
            ) {
                filters = filters.child(
                    ActionButton::new(&label)
                        .key(format!(
                            "analysis-studio-filter-{}",
                            choice.map_or("all".into(), |index| index.to_string())
                        ))
                        .truncate_label()
                        .on_press_tx(move |state: &mut State, tx| {
                            if let Some(exploration) = &mut state.analysis.exploration {
                                exploration.studio.filter = choice;
                                exploration.studio.selected_mark = choice;
                                exploration.studio.show_filters = false;
                                focus_control(tx, FILTER_KEY);
                            }
                        })
                        .build(kit, preferences, None)
                        .max_w(FIELD_ACTION_MAX_WIDTH)
                        .help(label),
                );
            }
            content = content
                .child(filters)
                .child(quiet("Filter applies to this view.", kit));
        }
    }
    let graphic = if view.table {
        None
    } else if let Some(chart) = chart {
        visuals::studio_chart(chart, index, width, mark, view.filter, separate, kit)
    } else if let Some((nodes, edges)) = graph {
        visuals::studio_graph(
            nodes,
            edges,
            index,
            width,
            view.selected_mark.or(Some(0)),
            separate,
            kit,
        )
    } else {
        None
    };
    content
        .child(graphic.unwrap_or_else(|| finding_table(finding, index, view, width, separate, kit)))
}

fn finding_table(
    finding: &Finding,
    index: usize,
    view: &StudioView,
    width: f32,
    separate: bool,
    kit: &Kit,
) -> El {
    let chart = finding.chart.as_ref();
    let mut table = rune::col().gap(5.0).w_full().min_w(0.0);
    if let Some(chart) = chart {
        for (mark_index, mark) in chart.marks.iter().enumerate() {
            if view.filter.is_some_and(|filter| filter != mark_index) {
                continue;
            }
            let selected = view.selected_mark == Some(mark_index);
            table = table.child(studio_table_item(
                index,
                mark_index,
                visuals::mark_description(mark, chart),
                selected,
                separate,
                kit,
            ));
        }
        if let Some(FindingData::Table { columns, rows }) = &finding.data {
            let table_row = view
                .filter
                .or(view.selected_mark)
                .and_then(|mark| chart.marks.get(mark)?.table_row);
            if let Some(row) = view.filter.and(table_row).and_then(|row| rows.get(row)) {
                return table.child(super::value_table(
                    columns,
                    std::slice::from_ref(row),
                    width < 550.0,
                    Some(0),
                    kit,
                ));
            }
            return table.child(super::value_table(
                columns,
                rows,
                width < 550.0,
                table_row,
                kit,
            ));
        }
        return table;
    }
    match &finding.data {
        Some(FindingData::Table { columns, rows }) => {
            for (row, values) in rows.iter().take(32).enumerate() {
                let label = columns
                    .iter()
                    .zip(values)
                    .map(|(name, value)| format!("{name}: {value}"))
                    .collect::<Vec<_>>()
                    .join(" · ");
                table = table.child(studio_table_item(
                    index,
                    row,
                    label,
                    view.selected_mark == Some(row),
                    separate,
                    kit,
                ));
            }
        }
        Some(FindingData::Graph { nodes, edges }) => {
            for (row, edge) in edges.iter().enumerate() {
                table = table.child(studio_table_item(
                    index,
                    row,
                    graph_edge_label(nodes, edge),
                    view.selected_mark == Some(row),
                    separate,
                    kit,
                ));
            }
        }
        _ => (),
    }
    table
}

fn studio_table_item(
    finding: usize,
    index: usize,
    label: String,
    selected: bool,
    separate: bool,
    kit: &Kit,
) -> El {
    let key = format!("analysis-studio-table-row-{index}");
    rune::row()
        .key(key.clone())
        .role("button")
        .label(&label)
        .checked(selected)
        .focusable(true)
        .focus_ring(2.0, -1.0, kit.c.border_focus)
        .radius(5.0)
        .padding(7.0)
        .w_full()
        .min_w(0.0)
        .fill(if selected {
            kit.c.layer_02
        } else {
            kit.c.layer_01
        })
        .hover(kit.c.hover)
        .on_press_tx(move |state: &mut State, tx| {
            state.select_studio_mark(finding, index, separate.then_some(key.as_str()), tx)
        })
        .child(
            line(label, kit)
                .min_w(0.0)
                .shrink()
                .wrap_anywhere()
                .a11y_hidden(),
        )
}

fn graph_edge_label(nodes: &[GraphNode], edge: &GraphEdge) -> String {
    let from = nodes
        .iter()
        .find(|node| node.id == edge.from)
        .map_or(edge.from.as_str(), |node| node.label.as_str());
    let to = nodes
        .iter()
        .find(|node| node.id == edge.to)
        .map_or(edge.to.as_str(), |node| node.label.as_str());
    visuals::relationship_label(edge.kind, from, to)
}

fn source_inspector(snapshot: &AnalysisExploration, preferences: ViewPreferences, kit: &Kit) -> El {
    super::panel(
        rune::col()
            .key("analysis-studio-source-inspector")
            .min_w(0.0)
            .gap(9.0)
            .child(section_name("Source", kit))
            .child(heading(&snapshot.context.source_title, kit))
            .child(quiet(
                format!(
                    "{} profiled",
                    count_label(snapshot.context.rows_profiled, "row")
                ),
                kit,
            ))
            .child(quiet(
                format!(
                    "{} observed",
                    count_label(snapshot.context.observed_fields.len() as u64, "field")
                ),
                kit,
            ))
            .child(quiet(format!("Revision {}", snapshot.run.scope.revision), kit).wrap_anywhere()),
        preferences,
    )
}

fn evidence_inspector(
    snapshot: &AnalysisExploration,
    index: usize,
    finding: &Finding,
    view: &StudioView,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let mut content = rune::col()
        .key("analysis-studio-evidence-inspector")
        .min_w(0.0)
        .gap(8.0)
        .child(section_name("Evidence", kit));
    let selected = view.selected_mark.or(view.filter).or(Some(0));
    let mut source_mark = None;
    if let Some(chart) = &finding.chart {
        if let Some(mark) = selected.and_then(|index| chart.marks.get(index)) {
            source_mark = selected;
            content = content.child(heading(&mark.label, kit).wrap_anywhere());
            if let (Some(current), Some(earlier)) = (
                mark.value.as_f64(),
                mark.comparison
                    .as_ref()
                    .and_then(serde_json::Number::as_f64),
            ) {
                let difference = current - earlier;
                if difference.is_finite() {
                    let delta = format!("{difference:+.2}");
                    let displayed = delta.trim_end_matches('0').trim_end_matches('.');
                    content = content.child(
                        rune::text(format!("{displayed} {}", chart.unit))
                            .font(rune::TextStyle {
                                size: 25.0,
                                line_height: 30.0,
                                ..kit.ty.body_medium
                            })
                            .color(crate::theme::StatusTone::Cyan.fg())
                            .wrap(),
                    );
                }
                if let Some([before, after]) = &chart.comparison_labels {
                    content = content
                        .child(
                            quiet(format!("{before} · {earlier} {}", chart.unit), kit)
                                .wrap_anywhere(),
                        )
                        .child(
                            quiet(format!("{after} · {current} {}", chart.unit), kit)
                                .wrap_anywhere(),
                        );
                }
            }
            content =
                content.child(line(visuals::mark_description(mark, chart), kit).wrap_anywhere());
        }
    } else if let Some(FindingData::Graph { nodes, edges }) = &finding.data {
        if let Some(edge) = selected.and_then(|index| edges.get(index)) {
            source_mark = selected;
            content = content.child(heading(graph_edge_label(nodes, edge), kit).wrap_anywhere());
        }
    } else if let Some(FindingData::Table { columns, rows }) = &finding.data {
        if let Some(row) = selected.and_then(|index| rows.get(index)) {
            source_mark = selected;
            content = content.children(
                columns
                    .iter()
                    .zip(row)
                    .map(|(name, value)| quiet(format!("{name} · {value}"), kit).wrap_anywhere()),
            );
        }
    }
    content = content
        .child(heading("Calculation", kit))
        .child(quiet(&finding.method, kit).wrap_anywhere())
        .children(
            finding
                .limitations
                .iter()
                .map(|limit| quiet(limit, kit).wrap_anywhere()),
        );
    if snapshot.publication.is_some() {
        content = content.child(
            ActionButton::new("Open saved evidence")
                .key(SOURCE_EXAMPLES_KEY)
                .icon(&icons::SOURCES)
                .on_press_tx(move |state: &mut State, tx| {
                    state.open_studio_source_examples(index, source_mark, tx)
                })
                .build(kit, preferences, None),
        );
    }
    super::panel(content, preferences)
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
        let context = &snapshot.context;
        view = view
            .child(quiet(format!("Policy {}", context.policy_version), kit).wrap_anywhere())
            .children((!context.selection_reason.trim().is_empty()).then(|| {
                line(counts::reason(&context.selection_reason), kit)
                    .key("analysis-exploration-selection-reason")
                    .wrap_anywhere()
            }))
            .child(quiet(format!("Profile {}", context.profile_job_id), kit).wrap_anywhere())
            .children(context.previous_job_id.as_ref().map(|id| {
                quiet(format!("Previous job {id}"), kit)
                    .key("analysis-exploration-previous-job")
                    .wrap_anywhere()
            }))
            .child(quiet(format!("Job {}", snapshot.run.job_id), kit).wrap_anywhere());
    }
    view
}
