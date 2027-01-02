//! Visual stages and evidence for a pinned dataset revision.

mod combined;
mod guided;
mod intelligence;
mod lessons;
mod neighborhoods;
mod products;
mod profile;

use std::collections::BTreeSet;
use std::rc::Rc;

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
use crate::analysis::exploration::published_snapshot;
use crate::analysis::exploration::stage_findings;
use crate::analysis::exploration::Exploration;
use crate::analysis::exploration::Phase;
use crate::analysis::exploration::StudioLesson;
use crate::analysis::exploration::StudioView;
use crate::analysis::exploration::BACK_KEY;
use crate::analysis::exploration::ENTRY_KEY;
use crate::analysis::exploration::EVIDENCE_KEY;
use crate::analysis::exploration::PRODUCT_KEY;
use crate::analysis::exploration::SOURCE_EXAMPLES_KEY;
use crate::app::State;
use crate::evidence_inspector;
use crate::icons;
use crate::material::MetalFinish;
use crate::presentation::comparison;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::views::count_label;
use crate::views::count_with_total;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;
use crate::workspace_navigation::{WorkspacePanes, WINDOW_PADDING};

use super::counts;
use super::discovery;
use super::visuals;

// Group names and values come from the dataset and can be wider than the compact stage.
const FIELD_ACTION_MAX_WIDTH: f32 = 208.0;
const FINDINGS_KEY: &str = "analysis-studio-findings";
const FILTER_KEY: &str = "analysis-studio-filter";
const EXPLORE_SCROLL: &str = "analysis-exploration-scroll";
const GUIDED_HISTORY: &str = "analysis-guided-previous-results";
const GUIDED_CURRENT: &str = "analysis-guided-current-lens";
const GUIDED_NEXT: &str = "analysis-guided-next-lens";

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
                ActionButton::new("Open guided analysis")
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
        .layout_size("analysis-studio-shell")
        .or_else(|| cx.layout_size("page-content"))
        .map_or(550.0, |size| size[0]);
    let snapshot = exploration.displayed_snapshot();
    let roadmap_supported = state.analysis_exploration_roadmap_supported();
    let intelligence_panel = exploration
        .studio
        .intelligence_panel
        .filter(|_| roadmap_supported);
    let has_snapshot = snapshot.is_some();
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
        .children(
            exploration
                .read_error
                .as_ref()
                .filter(|_| !exploration.viewing_guided_history())
                .map(|error| {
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
                }),
        )
        .children(
            exploration
                .action_error
                .as_ref()
                .filter(|_| !exploration.viewing_guided_history())
                .map(|error| line(error, kit).role("alert").wrap_anywhere()),
        );
    let body = body.children(
        exploration
            .bookmark_error
            .as_ref()
            .filter(|_| !exploration.viewing_guided_history())
            .map(|error| quiet(error, kit).role("alert").wrap()),
    );
    let window = cx.layout_size("app-shell").map_or(640.0, |size| size[0]);
    let layout = WorkspacePanes::measure(window, width, false);
    let show_navigator = !exploration.studio.focus
        && matches!(
            layout,
            WorkspacePanes::NavigatorAndResult | WorkspacePanes::All
        );
    let body = if let Some(snapshot) = snapshot {
        let body = body.children(
            roadmap_supported.then(|| intelligence::toolbar(intelligence_panel, preferences, kit)),
        );
        let guided = guided::active(exploration, snapshot);
        let inset = if guided { 8.0 } else { WINDOW_PADDING };
        let body = if guided {
            body.children(neighborhoods::panel(state, width - inset, preferences, kit))
        } else {
            body
        };
        if let Some(panel) = intelligence_panel {
            body.child(intelligence::view(
                panel,
                state,
                exploration,
                snapshot,
                width - inset,
                preferences,
                kit,
            ))
        } else {
            body.child(progress(
                state,
                exploration,
                snapshot,
                show_navigator,
                width - inset,
                preferences,
                kit,
            ))
        }
    } else if !exploration.checked && exploration.read_error.is_none() {
        body.child(quiet("Looking for a saved exploration…", kit).role("status"))
    } else {
        body.child(super::guide::lens_overview(
            state,
            exploration,
            preferences,
            kit,
        ))
        .children(start_action(state, exploration, preferences, kit))
        .children(automatic_action(state, exploration, preferences, kit))
    };
    let scroll_y = exploration.scroll_y.clone();
    let scroll = if intelligence_panel.is_none()
        && snapshot.is_some_and(|s| guided::active(exploration, s))
    {
        rune::col()
            .key(EXPLORE_SCROLL)
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(rune::ScrollSpec {
                stick_bottom: false,
            })
            .scroll_anchor()
            .child(body.px(4.0).py(if width < 600.0 { 4.0 } else { 20.0 }))
    } else {
        crate::views::scroll(body, EXPLORE_SCROLL)
    };
    Some(
        rune::col()
            .key("analysis-studio-shell")
            .w_full()
            .grow(1.0)
            .min_w(0.0)
            .min_h(0.0)
            .gap(4.0)
            .children(
                snapshot
                    .filter(|s| intelligence_panel.is_none() && !guided::active(exploration, s))
                    .map(|snapshot| {
                        guided_lens_progress(state, exploration, snapshot, preferences, kit)
                    }),
            )
            .children(
                snapshot
                    .filter(|_| intelligence_panel.is_none() && exploration.show_guided_history)
                    .map(|snapshot| guided_history(exploration, snapshot, preferences, kit)),
            )
            .child(
                scroll
                    .on_scroll_offset(move |position| scroll_y.set(position.offset[1]))
                    .min_w(0.0),
            ),
    )
}

fn can_choose_next_lens(state: &State, exploration: &Exploration) -> bool {
    !exploration.viewing_guided_history()
        && state.analysis_can_run()
        && state.analysis_exploration_next_supported()
        && exploration.checked
        && exploration.bookmark_live.is_none()
        && exploration.next_job().is_some()
}

fn toggle_guided_history(state: &mut State) {
    let Some(exploration) = &mut state.analysis.exploration else {
        return;
    };
    exploration.show_guided_history = !exploration.show_guided_history;
    if exploration.show_guided_history {
        state.refresh_guided_history();
    }
}

fn guided_lens_progress(
    state: &State,
    exploration: &Exploration,
    shown: &AnalysisExploration,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let current = exploration.snapshot.as_deref().unwrap_or(shown);
    let historical = exploration.viewing_guided_history();
    let has_history =
        current.context.previous_job_id.is_some() || exploration.guided_history().next().is_some();
    let preview_next = !historical && lessons::follow_up_lenses(current).next().is_some();
    let status = rune::col()
        .grow(1.0)
        .min_w(130.0)
        .gap(3.0)
        .child(line(format!("Current lens · {}", current.run.lens.label()), kit).wrap_anywhere())
        .children(historical.then(|| {
            quiet(
                format!("Viewing previous result · {}", shown.run.lens.label()),
                kit,
            )
            .wrap_anywhere()
        }));
    rune::row()
        .key("analysis-guided-lens-progress")
        .role("group")
        .label("Lens progress")
        .center_y()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .px(20.0)
        .pt(4.0)
        .gap(6.0)
        .child(status)
        .children(has_history.then(|| {
            ActionButton::new("Previous results")
                .key(GUIDED_HISTORY)
                .icon(&icons::CHEVRON_DOWN)
                .on_press(toggle_guided_history)
                .build(kit, preferences, None)
                .expanded(exploration.show_guided_history)
        }))
        .children(historical.then(|| {
            ActionButton::new("Return to current lens")
                .key(GUIDED_CURRENT)
                .icon(&icons::CHEVRON_RIGHT)
                .on_press_tx(State::return_to_analysis_live)
                .build(kit, preferences, None)
        }))
        .children(preview_next.then(|| {
            let focus = lessons::lens_focus(
                state,
                exploration,
                current,
                can_choose_next_lens(state, exploration),
            );
            lessons::open_lenses(GUIDED_NEXT, &focus, preferences, kit)
        }))
}

fn guided_history(
    exploration: &Exploration,
    shown: &AnalysisExploration,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    rune::row()
        .key("analysis-guided-history")
        .role("group")
        .label("Previous results")
        .center_y()
        .flex_wrap()
        .px(20.0)
        .gap(6.0)
        .w_full()
        .min_w(0.0)
        .children(exploration.guided_history().map(|snapshot| {
            let job = snapshot.run.job_id.clone();
            let selected = job == shown.run.job_id;
            ActionButton::new(snapshot.run.lens.label())
                .key(format!("analysis-guided-history-{job}"))
                .icon(&icons::SOURCES)
                .on_press_tx(move |state: &mut State, tx| state.open_guided_history_job(&job, tx))
                .build(kit, preferences, None)
                .checked(selected)
        }))
        .children(
            exploration
                .guided_history_loading()
                .then(|| quiet("Loading previous results…", kit).role("status")),
        )
        .children(
            (!exploration.guided_history_loading()
                && exploration.guided_history_error().is_none()
                && exploration.guided_history().next().is_none())
            .then(|| quiet("Previous results are unavailable.", kit).role("status")),
        )
        .children(exploration.guided_history_error().map(|error| {
            rune::row()
                .gap(6.0)
                .min_w(0.0)
                .flex_wrap()
                .child(quiet(error, kit).role("status").wrap_anywhere())
                .child(
                    ActionButton::new("Retry previous results")
                        .key("analysis-guided-history-retry")
                        .icon(&icons::REFRESH)
                        .on_press(State::refresh_guided_history)
                        .build(kit, preferences, None),
                )
        }))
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

fn next_stage_action(phase: Phase, preferences: ViewPreferences, kit: &Kit) -> El {
    let label = match phase {
        Phase::Publish => "View product",
        Phase::Verify => "Verify the evidence",
        Phase::Explore => "Explore patterns",
        next => next.title(),
    };
    ActionButton::new(label)
        .key("analysis-studio-next-stage")
        .icon(&icons::CHEVRON_RIGHT)
        .finish(MetalFinish::Fractured)
        .on_press_tx(move |state: &mut State, tx| {
            state.select_analysis_stage(phase, tx);
            // The fixed current-lens control remains available in history;
            // the live-stage control remains available during current review.
            if state
                .analysis
                .exploration
                .as_ref()
                .is_some_and(Exploration::viewing_guided_history)
            {
                tx.focus(GUIDED_CURRENT, tx.focus_visible());
            } else {
                focus_control(tx, "analysis-exploration-live");
            }
        })
        .build(kit, preferences, None)
}

fn progress(
    state: &State,
    exploration: &Exploration,
    snapshot: &AnalysisExploration,
    sidebar: bool,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let activity = if exploration.viewing_guided_history()
        || exploration.read_error.is_some()
        || exploration.review_phase.is_some()
    {
        None
    } else {
        super::live::panel(
            state,
            &snapshot.run,
            snapshot.context.selection_receipt.as_ref(),
            preferences,
            kit,
        )
    };
    if guided::active(exploration, snapshot) {
        return guided::render(state, exploration, snapshot, width, preferences, kit)
            .children(activity);
    }
    let run = &snapshot.run;
    let historical = exploration.viewing_guided_history();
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
    let has_next_lens = can_choose_next_lens(state, exploration);
    let preview_next = !historical && lessons::follow_up_lenses(snapshot).next().is_some();
    let can_cancel = !historical && state.analysis_can_cancel(run.status);
    let verifying = !historical && selected == Phase::Verify && can_cancel && reviewing.is_none();
    let can_restart = !historical
        && !has_next_lens
        && !crate::analysis::active(run)
        && exploration.bookmark_live.is_none();
    let primary = if next_phase.is_none() && can_restart {
        start_action(state, exploration, preferences, kit)
    } else {
        None
    };
    let published = selected == Phase::Publish && published_snapshot(snapshot);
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
    if reviewing.is_some() && !historical {
        controls = controls.child(return_action(exploration, run, preferences, kit));
    }
    if can_cancel {
        controls = controls.child(cancel_action(exploration, preferences, kit));
    }
    controls = controls.children(
        (!historical)
            .then(|| automatic_action(state, exploration, preferences, kit))
            .flatten(),
    );
    let candidates = stage_findings(snapshot, selected);
    let step = exploration
        .review_step
        .min(candidates.len().saturating_sub(1));
    let chosen = candidates.get(step).copied();
    let compact_result = width < 690.0 && chosen.is_some();
    let sidebar = sidebar && !candidates.is_empty();
    let visual_width = (width - 12.0).clamp(220.0, 1024.0);
    let profile_view =
        matches!(selected, Phase::Initialize | Phase::Explore) && candidates.is_empty();
    let lens_focus = (selected == Phase::Publish && has_next_lens)
        .then(|| lessons::lens_focus(state, exploration, snapshot, true));
    let showing_next_lenses = preview_next && exploration.studio.lesson == StudioLesson::NextLens;
    let visual = if showing_next_lenses {
        lessons::next_lens(
            state,
            snapshot,
            exploration,
            selected == Phase::Publish && chosen.is_some() && has_next_lens,
            has_next_lens,
            preferences,
            kit,
        )
    } else {
        match selected {
            Phase::Ingest => ingest(snapshot, kit),
            _ if profile_view => profile::view(
                snapshot,
                selected,
                &exploration.studio,
                next_phase,
                visual_width,
                preferences,
                kit,
            ),
            _ => finding_step(
                state,
                snapshot,
                selected,
                &candidates,
                step,
                visual_width,
                (width - 12.0).clamp(220.0, 1400.0),
                sidebar,
                exploration,
                lens_focus.as_deref(),
                preferences,
                kit,
            ),
        }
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
            .children(
                (!showing_next_lenses
                    && chosen.is_none()
                    && !matches!(selected, Phase::Initialize | Phase::Explore))
                .then(|| {
                    let position = Phase::ALL
                        .iter()
                        .position(|phase| *phase == selected)
                        .unwrap_or_default()
                        + 1;
                    rune::col()
                        .gap(5.0)
                        .min_w(0.0)
                        .child(
                            section_name(
                                format!(
                                    "{position:02} / {:02}     {}",
                                    Phase::ALL.len(),
                                    selected.label().to_uppercase()
                                ),
                                kit,
                            )
                            .color(crate::theme::hex(crate::theme::ACCENT)),
                        )
                        .child(
                            title_label(selected.title(), kit)
                                .font(rune::TextStyle {
                                    size: if width >= 690.0 { 26.0 } else { 20.0 },
                                    line_height: 31.0,
                                    ..kit.ty.body_medium
                                })
                                .key("analysis-exploration-heading"),
                        )
                }),
            )
            .children(
                (published
                    && !showing_next_lenses
                    && exploration.studio.lesson == StudioLesson::Result
                    && exploration.studio.evidence_opener.is_none())
                .then(|| products::selector(&exploration.studio, preferences, kit)),
            )
            .child(visual)
            .children(
                next_phase
                    .filter(|_| {
                        !showing_next_lenses
                            && (!profile_view || snapshot.context.observed_fields.is_empty())
                    })
                    .map(|phase| {
                        rune::row().w_full().justify_end().child(next_stage_action(
                            phase,
                            preferences,
                            kit,
                        ))
                    }),
            )
            .children(
                (published && !sidebar)
                    .then(|| evidence_path(exploration, snapshot, preferences, kit)),
            )
            .children(
                (selected != Phase::Ingest
                    && (selected == Phase::Verify
                        || exploration.details
                        || (chosen.is_none()
                            && (selected == Phase::Publish || exploration.studio.show_menu))))
                    .then(|| stage_receipts(snapshot, selected, kit)),
            ),
        preferences,
    )
    .key(format!("analysis-studio-stage-{}-{step}", selected.key()))
    .animated_changes()
    .transition(transition);
    let workspace = rune::col()
        .key("analysis-studio-workspace")
        .w_full()
        .min_w(0.0)
        .child(stage)
        .children(verifying.then(|| {
            rune::row()
                .key("analysis-runbook-footer")
                .w_full()
                .py(8.0)
                .gap(8.0)
                .center_y()
                .flex_wrap()
                .child(
                    ActionButton::new("Explore")
                        .key("analysis-runbook-back")
                        .icon(&icons::CHEVRON_LEFT)
                        .on_press_tx(|state: &mut State, tx| {
                            state.select_analysis_stage(Phase::Explore, tx)
                        })
                        .build(kit, preferences, None),
                )
                .child(
                    quiet("Verification in progress", kit)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                )
                .child(
                    ActionButton::new("Products")
                        .key("analysis-runbook-products")
                        .disabled(true)
                        .build(kit, preferences, None),
                )
        }));
    let title = rune::col()
        .min_w(146.0)
        .grow(1.0)
        .gap(3.0)
        .child(if verifying {
            crate::views::task_heading("Analysis runbook", kit)
        } else {
            title_label(&exploration.source_title, kit)
        })
        .child(
            quiet(
                format!(
                    "{} · {} · Revision {}",
                    if verifying {
                        exploration.source_title.clone()
                    } else {
                        count_label(snapshot.context.rows_profiled, "row")
                    },
                    if verifying {
                        run.lens.label().to_owned()
                    } else {
                        count_label(snapshot.context.observed_fields.len() as u64, "field")
                    },
                    run.scope.revision
                ),
                kit,
            )
            .wrap_anywhere(),
        );
    let ask = chosen
        .filter(|(_, finding)| {
            selected == Phase::Publish
                && exploration.studio.lesson == StudioLesson::Result
                && state
                    .analysis_finding_assistant_source(run, finding)
                    .is_some()
        })
        .map(|_| {
            ActionButton::new("Ask Assistant")
                .key(crate::analysis::ASK_PRODUCT)
                .icon(&icons::ASSISTANT)
                .on_press_tx(State::open_studio_assistant)
                .build(kit, preferences, None)
        });
    let header_actions = rune::row()
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .children(
            (!historical && width >= 800.0)
                .then(|| save_action(state, exploration, preferences, kit)),
        )
        .children(
            (!historical && width >= 800.0 && exploration.bookmark.is_some())
                .then(|| resume_action(state, preferences, kit)),
        )
        .children((!compact_result).then_some(ask.clone()).flatten())
        .children((!published && width >= 690.0).then(|| view_job_action(preferences, kit)))
        .children(
            (!historical)
                .then(|| guided::entry_control(snapshot, selected, kit))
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
        || (!historical
            && (reviewing.is_some() || can_cancel || exploration.automatic_remaining > 0));
    let overflow = show_aux.then(|| {
        let menu = if exploration.studio.show_menu {
            controls
                .children(compact_result.then_some(ask).flatten())
                .children(
                    (next_phase.is_some() && can_restart)
                        .then(|| start_action(state, exploration, preferences, kit))
                        .flatten(),
                )
                .children((!historical).then(|| {
                    bookmark_controls(state, exploration, width < 800.0, preferences, kit)
                }))
                .children(
                    chosen
                        .is_none()
                        .then(|| details(exploration, snapshot, kit)),
                )
        } else {
            let mut live_actions = rune::row()
                .w_full()
                .gap(9.0)
                .flex_wrap()
                .center_y()
                .child(super::run_status(run.status, kit))
                .child(quiet(live.label(), kit))
                .child(
                    rune::el()
                        .h(1.0)
                        .grow(1.0)
                        .fill(crate::theme::hex(crate::theme::ACCENT_DEEP))
                        .a11y_hidden(),
                );
            if reviewing.is_some() {
                live_actions =
                    live_actions.child(return_action(exploration, run, preferences, kit));
            }
            if can_cancel {
                live_actions = live_actions.child(cancel_action(exploration, preferences, kit));
            }
            let actions =
                live_actions.children(automatic_action(state, exploration, preferences, kit));
            if verifying {
                let read_progress = run
                    .receipts
                    .iter()
                    .find(|receipt| {
                        receipt.stage == Stage::Verify && receipt.status == StageStatus::Running
                    })
                    .and_then(|receipt| receipt.rows_total.map(|total| (receipt.rows_read, total)))
                    .and_then(|(read, total)| {
                        fleetworks_contracts::progress_percentage(read, total)
                            .map(|percent| (read, total, percent))
                    });
                super::panel(
                    rune::col()
                        .w_full()
                        .gap(8.0)
                        .child(actions)
                        .children(read_progress.map(|(read, total, percent)| {
                            rune_kit::Progress::new(Some(read as f32 / total as f32))
                                .label(format!("{percent}% read for verification"))
                                .build(kit)
                                .key("analysis-runbook-read-progress")
                                .label(format!("{percent}% read for verification"))
                                .a11y_value(format!("{percent}%"))
                        })),
                    preferences,
                )
            } else {
                actions
            }
        };
        if exploration.studio.show_menu {
            super::panel(menu, preferences)
        } else {
            menu
        }
    });
    let show_run_navigation =
        !compact_result || exploration.studio.show_menu || exploration.retrying_start();
    let focus_action = ActionButton::new(if exploration.studio.focus {
        "Show findings"
    } else {
        "Focus"
    })
    .key("analysis-studio-focus")
    .on_press_tx(|state: &mut State, tx| {
        if let Some(exploration) = &mut state.analysis.exploration {
            exploration.studio.focus = !exploration.studio.focus;
        }
        if state.studio_inspector_open() {
            state.close_studio_inspector(tx);
        }
    })
    .build(kit, preferences, None);
    // Keep the run controls in reach even when the default Patterns view is tall.
    // Compact result views insert Patterns beside the findings controls instead.
    let patterns = if inline_patterns(&exploration.studio, sidebar) {
        None
    } else {
        neighborhoods::panel(state, width, preferences, kit)
    };
    let (in_flow, after) = if width < 800.0 || selected == Phase::Ingest {
        (None, activity)
    } else {
        (activity, None)
    };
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
                .children((!compact_result).then_some(title))
                .child(header_actions),
        )
        .children(show_run_navigation.then(|| {
            rune::row()
                .w_full()
                .center_y()
                .flex_wrap()
                .gap(6.0)
                .child(rail.grow(1.0).min_w(0.0))
                .children((width >= 700.0).then_some(focus_action))
        }))
        .children(overflow)
        .children(in_flow)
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
        .children(
            (!historical && exploration.automatic_remaining > 0).then(|| {
                quiet(
                    if showing_next_lenses {
                        "Automatic exploration is paused while you choose.".to_owned()
                    } else if reviewing.is_some() && !crate::analysis::active(run) {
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
            }),
        )
        .children(patterns)
        .child(workspace)
        .children(after)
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

fn ingest(snapshot: &AnalysisExploration, kit: &Kit) -> El {
    rune::col()
        .gap(6.0)
        .w_full()
        .child(profile::metrics(snapshot, kit))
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
        state.select_studio_finding(phase, step, tx);
        // The compact list closes on selection, while the wide controls stay visible.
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
    query: &str,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let layout = if sidebar {
        rune::row().flex_wrap().center_y()
    } else {
        rune::col()
    };
    let mut list = layout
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
        if !query.is_empty()
            && !title.to_lowercase().contains(query)
            && !finding.title.to_lowercase().contains(query)
        {
            continue;
        }
        // Bounded finding buttons otherwise clip every "Distribution of …" before the field name.
        let label = if sidebar && finding.stage == Stage::Extract {
            title
                .strip_prefix("Distribution of ")
                .filter(|field| !field.trim().is_empty())
                .unwrap_or(&title)
        } else {
            &title
        };
        let button = finding_button(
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
        .help(finding.title.clone());
        list = list.child(if sidebar {
            button.max_w(FIELD_ACTION_MAX_WIDTH)
        } else {
            button.w_full()
        });
    }
    list.children((query.is_empty() && findings.len() > 1).then(|| {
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
    view: &StudioView,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let mut rail = rune::col()
        .key("analysis-studio-step-rail")
        .w_full()
        .min_w(0.0)
        .gap(6.0);
    if findings.len() > 1 {
        let search = rune_kit::TextInput::new(&view.findings_query)
            .label("Search findings")
            .placeholder("Search findings")
            .width(None)
            .on_edit(|state: &mut State| {
                &mut state
                    .analysis
                    .exploration
                    .as_mut()
                    .expect("findings input belongs to an open exploration")
                    .studio
                    .findings_query
            })
            .build(kit)
            .key("analysis-studio-findings-search");
        let query = view.findings_query.text.trim().to_lowercase();
        rail = rail
            .child(
                rune::row()
                    .center_y()
                    .gap(8.0)
                    .child(section_name("Findings & sources", kit))
                    .child(search.grow(1.0).min_w(0.0)),
            )
            .child(step_links(
                phase,
                findings,
                selected,
                true,
                &query,
                preferences,
                kit,
            ));
    }
    let mut sources = rune::row()
        .flex_wrap()
        .center_y()
        .gap(6.0)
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
    if snapshot.publication.is_some() {
        sources = sources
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
    rail.child(sources)
}

fn evidence_block(label: &str, value: String, note: String, accent: bool, kit: &Kit) -> El {
    use crate::theme;
    let color = theme::hex(if accent {
        theme::MOLTEN_ACCENT
    } else {
        theme::ACCENT
    });
    rune::col()
        .min_w(0.0)
        .padding(10.0)
        .gap(5.0)
        .radius(8.0)
        .border(1.0, if accent { color } else { kit.c.border_base })
        .child(
            rune::text(label.to_owned())
                .font(kit.ty.small_medium)
                .color(color)
                .wrap_anywhere(),
        )
        .child(
            rune::text(value)
                .font(rune::TextStyle {
                    size: 18.0,
                    line_height: 23.0,
                    ..kit.ty.body_medium
                })
                .color(kit.c.text_base)
                .wrap_anywhere(),
        )
        .children((!note.is_empty()).then(|| quiet(note, kit).wrap_anywhere()))
}

fn evidence_sequence(width: f32, items: [El; 3]) -> El {
    let wide = width >= 540.0;
    let layout = if wide { rune::row() } else { rune::col() };
    layout
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .children(items.into_iter().map(|item| {
            if wide {
                item.w(120.0).grow(1.0)
            } else {
                item.w_full()
            }
        }))
}

// A line may span missing buckets or distinct series. Never present those
// gaps as a single period change, or subtract values with unknown units.
fn period_summary(chart: &ChartData, width: f32, kit: &Kit) -> Option<El> {
    let [first, last] = chart.marks.as_slice() else {
        return None;
    };
    if chart.kind != ChartKind::Line
        || first.section != last.section
        || first.position?.checked_add(1)? != last.position?
        || chart.unit.trim().is_empty()
        || first.label == last.label
        || first.denominator.is_some()
        || last.denominator.is_some()
        || chart.unit.contains('%')
        || chart.unit.to_ascii_lowercase().contains("percent")
    {
        return None;
    }
    let delta = last.value.as_f64()? - first.value.as_f64()?;
    if !delta.is_finite() || (delta != 0.0 && delta.abs() < 0.01) {
        return None;
    }
    let signed = format!("{delta:+.2}");
    let display = signed.trim_end_matches('0').trim_end_matches('.');
    let period = |mark: &ChartMark| {
        evidence_block(
            &mark.label,
            format!("{} {}", mark.value, chart.unit),
            mark.count
                .map(|n| count_label(n, "record"))
                .unwrap_or_default(),
            false,
            kit,
        )
    };
    Some(
        evidence_sequence(
            width,
            [
                period(first),
                period(last),
                evidence_block(
                    "Change",
                    format!("{display} {}", chart.unit),
                    "Later minus earlier".to_owned(),
                    true,
                    kit,
                ),
            ],
        )
        .key("analysis-studio-period-summary"),
    )
}

// The compact findings picker and its expanded choices form one keyboard group.
// Keep them ahead of the interactive cloud without hiding the investigation.
fn inline_patterns(view: &StudioView, sidebar: bool) -> bool {
    !sidebar && !view.product_overview && view.lesson == StudioLesson::Result
}

#[allow(clippy::too_many_arguments)]
fn finding_step(
    state: &State,
    snapshot: &AnalysisExploration,
    phase: Phase,
    candidates: &[(usize, &Finding)],
    step: usize,
    width: f32,
    product_width: f32,
    sidebar: bool,
    exploration: &Exploration,
    lens_focus: Option<&str>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let view = &exploration.studio;
    let run = &snapshot.run;
    let mut content = rune::col()
        .gap(if width < 540.0 { 6.0 } else { 10.0 })
        .w_full()
        .min_w(0.0);
    let showing_product = (view.product_overview || view.product_family.is_some())
        && phase == Phase::Publish
        && view.lesson == StudioLesson::Result
        && view.evidence_opener.is_none()
        && published_snapshot(snapshot);
    if showing_product {
        content = content.child(products::view(
            state,
            exploration,
            snapshot,
            candidates,
            step,
            product_width,
            preferences,
            kit,
        ));
        if view.focus || view.product_expanded {
            return content;
        }
        if let Some((index, _)) = candidates.get(step) {
            content = content.child(section_name(
                format!("Primary finding · {}", index + 1),
                kit,
            ));
        }
    }
    let Some(chapter) = crate::presentation::Chapter::at(candidates, step) else {
        let label = match run.status {
            RunStatus::Completed => "No supported finding",
            RunStatus::Failed => "Analysis failed",
            RunStatus::Cancelled => "Run cancelled",
            _ => "Waiting for saved findings…",
        };
        return content.child(line(label, kit).role("status")).children(
            lens_focus
                .map(|focus| lessons::open_lenses(lessons::NEXT_LENS, focus, preferences, kit)),
        );
    };
    let &(index, finding) = chapter.selected;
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
        .children(if finding.coverage.is_some() {
            super::finding_coverage(run.lens, finding)
                .map(|label| quiet(label, kit).wrap_anywhere())
        } else {
            super::published_coverage(run, kit)
        });
    if !sidebar && candidates.len() > 1 {
        topline = topline.child(
            finding_button(
                ActionButton::new(format!("Findings & sources · {}", chapter.progress()))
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
    if sidebar {
        content = content.child(step_rail(
            snapshot,
            phase,
            candidates,
            step,
            view,
            preferences,
            kit,
        ));
    }
    content = content.child(topline);
    if view.show_findings && !sidebar {
        content = content.child(step_links(
            phase,
            candidates,
            step,
            false,
            "",
            preferences,
            kit,
        ));
    }
    if phase == Phase::Publish && inline_patterns(view, sidebar) {
        content = content.children(neighborhoods::panel(state, width, preferences, kit));
    }
    if phase == Phase::Publish && view.lesson == StudioLesson::Questions {
        return content.child(lessons::questions(
            snapshot,
            index,
            finding,
            width,
            lens_focus,
            preferences,
            kit,
        ));
    }
    let source_identity = quiet(
        format!(
            "{} · Revision {} · Run {}",
            snapshot.context.source_title, run.scope.revision, run.job_id
        ),
        kit,
    )
    .wrap_anywhere();
    let review = || crate::studio_workspace::review_action(state, run, finding, preferences, kit);
    let method = || details(exploration, snapshot, kit);

    let mut product_visual = None;
    if phase != Phase::Verify {
        if width >= 540.0 && view.filter.is_none() && !view.compare_counts && !view.table {
            content = content.children(
                finding
                    .chart
                    .as_ref()
                    .and_then(|chart| period_summary(chart, width, kit)),
            );
        }
        let comparison = combined::view(candidates, step, phase, view, width, preferences, kit);
        let combined = view.combine_fields && comparison.is_some();
        if !combined {
            content = content
                .child(title_label(&finding.title, kit).key("analysis-exploration-heading"))
                .child(line(counts::detail(finding, run.lens), kit).wrap_anywhere());
        }
        content = content.children(comparison);
        if !combined {
            let wide = showing_product && width >= 780.0;
            let visual = finding_visual(
                snapshot,
                phase,
                candidates,
                step,
                index,
                finding,
                if wide { (width - 12.0) * 0.66 } else { width },
                sidebar,
                view,
                preferences,
                kit,
            );
            if wide {
                product_visual = Some(visual);
            } else {
                content = content.child(visual);
            }
        }
    }
    let expanded = state.studio_inspector_open() && state.analysis.product_modal.is_none();
    // A saved-evidence modal temporarily collapses the underlying inspector.
    // Keep related views out of that layout until the inspector itself closes.
    if matches!(phase, Phase::Explore | Phase::Publish)
        && !showing_product
        && !view.combine_fields
        && view.evidence_opener.is_none()
        && view.filter.is_none()
    {
        let related = discovery::related(run, candidates, step);
        if !related.is_empty() {
            let mut views = rune::col()
                .key("analysis-studio-related-views")
                .w_full()
                .min_w(0.0)
                .gap(5.0)
                .child(heading("Related evidence views", kit).role("heading"));
            for (position, family) in related {
                views = views.child(
                    finding_button(
                        ActionButton::new(format!(
                            "{}: {}",
                            discovery::label(family),
                            candidates[position].1.title
                        ))
                        .key(format!("analysis-studio-related-{position}"))
                        .truncate_label(),
                        select_step(phase, position, sidebar),
                        true,
                        preferences,
                        kit,
                    )
                    .help(candidates[position].1.title.clone()),
                );
            }
            content = content.child(super::panel(views, preferences));
        }
    }
    let mut support = rune::col().w_full().min_w(0.0).gap(6.0);
    if expanded {
        let (details, saved) = evidence_content(snapshot, index, finding, view, preferences, kit);
        support = support
            .key("evidence-inspector")
            .child(
                rune::row()
                    .center_y()
                    .flex_wrap()
                    .gap(8.0)
                    .child(
                        ActionButton::new("Back to analysis")
                            .key(evidence_inspector::RETURN_KEY)
                            .icon(&icons::CHEVRON_LEFT)
                            .on_press_tx(State::close_studio_inspector)
                            .build(kit, preferences, None),
                    )
                    .children(saved),
            )
            .child(source_identity.key("analysis-studio-evidence-source"))
            .child(details);
    } else {
        support = support
            .child(line(&finding.method, kit).wrap_anywhere())
            .children(
                finding
                    .limitations
                    .iter()
                    .map(|limit| quiet(limit, kit).wrap_anywhere()),
            )
            .children(exploration.details.then_some(source_identity));
    }
    let evidence = ActionButton::new("View records")
        .key(EVIDENCE_KEY)
        .icon(&icons::SOURCES)
        .on_press_tx(|state: &mut State, tx| {
            if let Some(exploration) = &mut state.analysis.exploration {
                exploration.studio.inspect_evidence(EVIDENCE_KEY, tx);
            }
        })
        .build(kit, preferences, None);
    if let Some(visual) = product_visual {
        let detail = rune::col()
            .gap(7.0)
            .min_w(0.0)
            .child(section_name("Selected evidence", kit))
            .child(crate::guided::evidence(support, kit).key("studio-inline-evidence"))
            .child(lessons::result_footer(
                evidence,
                width * 0.33,
                lens_focus.is_some(),
                preferences,
                kit,
            ))
            .child(method());
        return content
            .child(
                rune::row()
                    .w_full()
                    .gap(12.0)
                    .items_start()
                    .child(visual.w(0.0).grow(2.0).min_w(0.0))
                    .child(
                        super::panel(detail, preferences)
                            .w(0.0)
                            .grow(1.0)
                            .min_w(0.0),
                    ),
            )
            .child(review());
    }
    if phase == Phase::Verify {
        let side_by_side = width >= 740.0 && !expanded;
        let coverage_width = if side_by_side {
            (width - 20.0) * 0.64 - 20.0
        } else {
            width
        };
        let verification = lessons::verification(snapshot, finding, coverage_width, kit);
        if side_by_side {
            return content
                .child(
                    rune::row()
                        .w_full()
                        .gap(10.0)
                        .items_start()
                        .child(
                            super::panel(verification, preferences)
                                .grow(1.66)
                                .min_w(0.0),
                        )
                        .child(
                            super::panel(
                                rune::col()
                                    .key("analysis-runbook-evidence")
                                    .gap(8.0)
                                    .child(section_name("Evidence", kit))
                                    .child(heading(&finding.title, kit).wrap_anywhere())
                                    .child(support)
                                    .child(evidence),
                                preferences,
                            )
                            .grow(1.0)
                            .min_w(0.0),
                        ),
                )
                .child(review())
                .child(method());
        }
        content = content.child(verification);
    }
    content
        .child(if phase == Phase::Publish {
            lessons::result_footer(evidence, width, lens_focus.is_some(), preferences, kit)
        } else {
            evidence
        })
        .child(crate::guided::evidence(support, kit).key("studio-inline-evidence"))
        .child(review())
        .child(method())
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
    let mark = view.selected_mark;
    let separate = true;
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
                if graph.is_some() {
                    "Graph"
                } else if chart
                    .is_some_and(|data| data.kind == ChartKind::Line && data.x_label.is_some())
                    && snapshot.run.scope.order_field.is_some()
                {
                    "Timeline"
                } else {
                    "Chart"
                },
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
    let compact = width < 630.0;
    let mut content = rune::col().w_full().min_w(0.0).gap(7.0);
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
    if let Some((nodes, edges)) = graph.filter(|_| chart.is_none()) {
        return content.child(controls).child(studio_relationships(
            nodes,
            edges,
            index,
            width,
            view,
            preferences,
            kit,
        ));
    }
    let comparison = chart.and_then(comparison::comparison);
    let counts = if view.compare_counts {
        chart.and_then(comparison::count_chart)
    } else {
        None
    };
    let chart = counts.as_ref().or(chart);
    let graphic = if view.table {
        None
    } else {
        chart.and_then(|chart| {
            visuals::studio_chart(chart, index, width, mark, view.filter, separate, kit)
        })
    };
    let visual =
        graphic.unwrap_or_else(|| finding_table(finding, chart, index, view, width, separate, kit));
    let visual = if let Some(kind) = comparison {
        let (action, cue) = kind.guidance(counts.is_some());
        let show_counts = counts.is_none();
        rune::col()
            .gap(6.0)
            .w_full()
            .min_w(0.0)
            .child(
                rune::row()
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .flex_wrap()
                    .child(
                        quiet(cue, kit)
                            .role("status")
                            .min_w(0.0)
                            .grow(1.0)
                            .wrap_anywhere(),
                    )
                    .child(
                        ActionButton::new(action)
                            .key("analysis-studio-compare")
                            .on_press(move |state: &mut State| {
                                if let Some(exploration) = &mut state.analysis.exploration {
                                    exploration.studio.compare_counts = show_counts;
                                }
                            })
                            .build(kit, preferences, None),
                    ),
            )
            .child(visual)
    } else if chart.is_some_and(|data| comparison::percentage_bars(data) && data.marks.len() > 1) {
        rune::col().gap(6.0).w_full().min_w(0.0)
            .child(quiet("Count comparison unavailable. Each percentage needs a matching count and eligible total for the same series.", kit).wrap_anywhere())
            .child(visual)
    } else {
        visual
    };
    if compact && !view.show_filters {
        rune::col()
            .gap(7.0)
            .w_full()
            .min_w(0.0)
            .child(visual)
            .child(controls)
            .child(content)
    } else {
        rune::col()
            .gap(7.0)
            .w_full()
            .min_w(0.0)
            .child(controls)
            .child(content)
            .child(visual)
    }
}

fn studio_relationships(
    nodes: &[GraphNode],
    edges: &[GraphEdge],
    index: usize,
    width: f32,
    view: &StudioView,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let mut actions = rune::row().gap(6.0).flex_wrap();
    for (label, kind) in [
        ("All", None),
        ("Recorded", Some(GraphEdgeKind::Recorded)),
        ("Shared attribute", Some(GraphEdgeKind::SharedAttribute)),
        ("Candidate", Some(GraphEdgeKind::Candidate)),
    ] {
        actions = actions.child(
            ActionButton::new(label)
                .on_press(move |state: &mut State| {
                    if let Some(exploration) = &mut state.analysis.exploration {
                        exploration.studio.graph_kind = kind;
                    }
                })
                .build(kit, preferences, None)
                .checked(view.graph_kind == kind),
        );
    }
    if let Some(node) = view
        .graph_node
        .as_ref()
        .filter(|node| view.graph_origin.as_ref() != Some(node))
    {
        let origin = node.clone();
        actions = actions.child(
            ActionButton::new("Recenter")
                .on_press(move |state: &mut State| {
                    if let Some(exploration) = &mut state.analysis.exploration {
                        exploration.studio.graph_origin = Some(origin.clone());
                        exploration.studio.graph_extended = false;
                    }
                })
                .build(kit, preferences, None),
        );
    }
    let origin = view
        .graph_origin
        .as_deref()
        .and_then(|id| nodes.iter().find(|node| node.id == id))
        .or_else(|| nodes.first());
    let mut included = BTreeSet::new();
    let eligible = edges
        .iter()
        .enumerate()
        .filter(|(_, edge)| view.graph_kind.is_none_or(|kind| edge.kind == kind))
        .collect::<Vec<_>>();
    if let Some(origin) = origin {
        included.insert(origin.id.as_str());
        for _ in 0..if view.graph_extended { 2 } else { 1 } {
            let previous = included.clone();
            for (_, edge) in &eligible {
                if previous.contains(edge.from.as_str()) || previous.contains(edge.to.as_str()) {
                    included.insert(edge.from.as_str());
                    included.insert(edge.to.as_str());
                }
            }
        }
    }
    let scoped_nodes: Vec<_> = nodes
        .iter()
        .filter(|node| included.contains(node.id.as_str()))
        .cloned()
        .collect();
    let (edge_indices, scoped_edges): (Vec<_>, Vec<_>) = eligible
        .into_iter()
        .filter(|(_, edge)| {
            included.contains(edge.from.as_str()) && included.contains(edge.to.as_str())
        })
        .map(|(absolute, edge)| (absolute, edge.clone()))
        .unzip();
    if scoped_nodes.len() < nodes.len() || view.graph_extended {
        actions = actions.child(
            ActionButton::new(if view.graph_extended {
                "One hop"
            } else {
                "+1 hop"
            })
            .on_press(|state: &mut State| {
                if let Some(exploration) = &mut state.analysis.exploration {
                    exploration.studio.graph_extended = !exploration.studio.graph_extended;
                }
            })
            .build(kit, preferences, None),
        );
    }
    let selected_node = view
        .graph_node
        .as_ref()
        .and_then(|id| scoped_nodes.iter().position(|node| &node.id == id));
    let selected_edge = view
        .selected_mark
        .and_then(|index| edge_indices.iter().position(|&entry| entry == index));
    let selected = selected_node
        .map(visuals::GraphSelection::Node)
        .or_else(|| selected_edge.map(visuals::GraphSelection::Edge));
    let graphic = if view.table {
        None
    } else {
        let node_ids = scoped_nodes
            .iter()
            .map(|node| node.id.clone())
            .collect::<Vec<_>>();
        let mapped_edges = edge_indices.clone();
        visuals::graph_with_selection(
            &scoped_nodes,
            &scoped_edges,
            index,
            width,
            selected,
            Rc::new(move |state, selection, key, tx| match selection {
                visuals::GraphSelection::Node(node) => {
                    if let Some(id) = node_ids.get(node) {
                        state.select_studio_node(index, id, key, tx);
                    }
                }
                visuals::GraphSelection::Edge(edge) => {
                    if let Some(&absolute) = mapped_edges.get(edge) {
                        state.select_studio_mark(index, absolute, Some(key), tx);
                    }
                }
            }),
            kit,
        )
    };
    let fallback = || {
        rune::col()
            .gap(6.0)
            .w_full()
            .min_w(0.0)
            .children(scoped_nodes.iter().map(|node| {
                let id = node.id.clone();
                let key = format!("studio-node-{id}");
                ActionButton::new(&node.label)
                    .key(&key)
                    .on_press_tx(move |state: &mut State, tx| {
                        state.select_studio_node(index, &id, &key, tx)
                    })
                    .build(kit, preferences, None)
                    .checked(view.graph_node.as_ref() == Some(&node.id))
            }))
            .children(edge_indices.iter().map(|&edge| {
                studio_table_item(
                    index,
                    edge,
                    graph_edge_label(nodes, &edges[edge]),
                    view.selected_mark == Some(edge),
                    true,
                    kit,
                )
            }))
    };
    rune::col()
        .gap(8.0)
        .w_full()
        .min_w(0.0)
        .child(actions)
        .child(
            quiet(
                format!(
                    "{} of {} preview nodes · {} of {} preview edges",
                    scoped_nodes.len(),
                    nodes.len(),
                    scoped_edges.len(),
                    edges.len()
                ),
                kit,
            )
            .wrap_anywhere(),
        )
        .child(graphic.unwrap_or_else(fallback))
}

fn finding_table(
    finding: &Finding,
    chart: Option<&ChartData>,
    index: usize,
    view: &StudioView,
    width: f32,
    separate: bool,
    kit: &Kit,
) -> El {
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
    visuals::evidence_table_button(
        key.clone(),
        label,
        selected,
        move |state, tx| {
            state.select_studio_mark(finding, index, separate.then_some(key.as_str()), tx)
        },
        kit,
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

fn evidence_content(
    snapshot: &AnalysisExploration,
    index: usize,
    finding: &Finding,
    view: &StudioView,
    preferences: ViewPreferences,
    kit: &Kit,
) -> (El, Option<El>) {
    let mut content = rune::col()
        .key("analysis-studio-evidence-inspector")
        .min_w(0.0)
        .gap(8.0)
        .child(title_label(&finding.title, kit));
    let selected = view.selected_mark;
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
            content = content.children(super::comparison_totals(index, finding, Some(mark), kit));
        }
    } else if let Some(FindingData::Graph { nodes, edges }) = &finding.data {
        if let Some(node) = view
            .graph_node
            .as_ref()
            .and_then(|id| nodes.iter().find(|node| &node.id == id))
        {
            content = content.child(heading(&node.label, kit).wrap_anywhere());
        } else if let Some(edge) = selected.and_then(|index| edges.get(index)) {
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
        .children(finding.coverage.map(|coverage| {
            quiet(
                format!(
                    "{} examined",
                    count_with_total(coverage.rows_examined, coverage.total_rows, "row")
                ),
                kit,
            )
            .wrap()
        }))
        .child(evidence_block(
            "Calculation",
            finding.method.clone(),
            finding.verification.label().to_owned(),
            false,
            kit,
        ))
        .children(
            finding
                .limitations
                .iter()
                .map(|limit| quiet(limit, kit).wrap_anywhere()),
        );
    let saved = snapshot.publication.is_some().then(|| {
        ActionButton::new("Open saved evidence")
            .key(SOURCE_EXAMPLES_KEY)
            .icon(&icons::SOURCES)
            .on_press_tx(move |state: &mut State, tx| {
                state.open_studio_source_examples(index, source_mark, tx)
            })
            .build(kit, preferences, None)
    });
    (content, saved)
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

fn selection_details(receipt: &fleetworks_contracts::analysis::SelectionReceipt, kit: &Kit) -> El {
    use fleetworks_contracts::analysis::SelectionProducer;

    let producer = match receipt.producer {
        SelectionProducer::NeuralPolicy => "Neural policy",
        SelectionProducer::DeterministicRule => "Deterministic rule",
        SelectionProducer::FindingsContinuation => "Prior findings",
        _ => "Unknown policy",
    };
    let mut receipt_view = rune::col()
        .gap(3.0)
        .min_w(0.0)
        .child(quiet(format!("Lens selected by · {producer}"), kit).wrap());
    for (label, value) in [
        (
            "Requested model",
            receipt.model.as_ref().and_then(|a| a.requested.as_ref()),
        ),
        (
            "Loaded model",
            receipt.model.as_ref().and_then(|a| a.loaded.as_ref()),
        ),
        ("Scored with", receipt.used_model.as_ref()),
        ("Scoring SHA-256", receipt.used_model_digest.as_ref()),
    ] {
        if let Some(value) = value {
            receipt_view =
                receipt_view.child(quiet(format!("{label} · {value}"), kit).wrap_anywhere());
        }
    }
    receipt_view
}

fn details(exploration: &Exploration, snapshot: &AnalysisExploration, kit: &Kit) -> El {
    let mut view = rune::col()
        .gap(6.0)
        .w_full()
        .min_w(0.0)
        .child(super::disclosure_header(
            "analysis-exploration-details",
            &icons::SOURCES,
            "Method & receipts".to_owned(),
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
            .child(
                quiet(
                    counts::selection_coverage(
                        context.rows_profiled,
                        context.selection_receipt.as_ref(),
                    ),
                    kit,
                )
                .key("analysis-exploration-selection-coverage")
                .wrap_anywhere(),
            )
            .child(quiet(format!("Policy {}", context.policy_version), kit).wrap_anywhere())
            .children(
                context
                    .selection_receipt
                    .as_ref()
                    .filter(|receipt| receipt.schema_version == 1)
                    .map(|receipt| selection_details(receipt, kit)),
            )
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
