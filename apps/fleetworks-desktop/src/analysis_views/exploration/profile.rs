//! A field selection always refers to the current saved profile, never a new scan.
mod plots;

use crate::icons;
use crate::presentation::{dots, lesson_heading};
use std::rc::Rc;

use fleetworks_contracts::analysis::{AnalysisExploration, GraphEdge, GraphEdgeKind, GraphNode};
use rune::{El, Tx};
use rune_kit::Kit;

use super::{
    line, next_stage_action, quiet, section_name, title_label, visuals, ActionButton, MetalFinish,
    Phase, State, StudioView, ViewPreferences,
};
use crate::theme::{hex, SURFACE_RAISED};
use crate::visual_primitives::{self, Segment, CYAN, GOLD};

const PAGE: usize = 6;

pub(in crate::analysis_views) use crate::analysis_views::counts::grouped_count as number;

pub(super) fn comparison_grid(
    source: &fleetworks_contracts::analysis::ExplorationContext,
    fields: [usize; 2],
    width: f32,
    kit: &Kit,
) -> Option<El> {
    let pair = source.scatter.iter().find(|pair| {
        ([pair.x, pair.y] == fields || [pair.y, pair.x] == fields)
            && plots::valid_pair(source, pair)
    })?;
    Some(plots::scatter(source, pair, width, kit))
}

fn readout(value: String, label: &str, accent: &str, kit: &Kit) -> El {
    rune::col()
        .min_w(0.0)
        .grow(1.0)
        .gap(3.0)
        .child(title_label(value, kit).color(hex(accent)))
        .child(quiet(label, kit).wrap())
}

pub(super) fn metrics(snapshot: &AnalysisExploration, kit: &Kit) -> El {
    let source = &snapshot.context;
    rune::row()
        .key("studio-profile-metrics")
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .padding(12.0)
        .gap(14.0)
        .radius(9.0)
        .child(readout(
            number(source.rows_profiled),
            "Rows profiled",
            CYAN,
            kit,
        ))
        .child(readout(
            source.observed_fields.len().to_string(),
            "Fields",
            CYAN,
            kit,
        ))
        .child(readout(
            snapshot.run.lens.label().to_owned(),
            "Analysis lens",
            GOLD,
            kit,
        ))
}

fn choose(index: usize) -> impl Fn(&mut State, &mut Tx) {
    move |state, tx| {
        if let Some(exploration) = state.analysis.exploration.as_mut() {
            if exploration
                .snapshot
                .as_ref()
                .is_some_and(|s| index < s.context.observed_fields.len())
            {
                exploration.studio.profile_field = index;
                exploration.studio.profile_slide = Some(0);
                exploration.studio.profile_bin = None;
                let key = format!("studio-profile-field-{index}");
                tx.scroll_into_view(key.as_str());
                tx.focus(key, tx.focus_visible());
            }
        }
    }
}

pub(super) fn view(
    snapshot: &AnalysisExploration,
    phase: Phase,
    view: &StudioView,
    next_phase: Option<Phase>,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let source = &snapshot.context;
    let fields = &source.observed_fields;
    let mut body = rune::col().gap(12.0).w_full().min_w(0.0);
    if fields.is_empty() {
        return body
            .child(line("No field measurements were recorded for this profile.", kit).wrap());
    }
    let explore = phase == Phase::Explore && view.profile_slide.is_none();
    let initial = source.scatter.iter().find(|p| plots::valid_pair(source, p));
    let selected = if explore {
        initial.map_or(view.profile_field, |pair| pair.x)
    } else {
        view.profile_field
    }
    .min(fields.len() - 1);
    let histogram = plots::histogram_for(source, selected);
    let pairs: Vec<_> = source
        .scatter
        .iter()
        .filter(|pair| {
            (pair.x == selected || pair.y == selected) && plots::valid_pair(source, pair)
        })
        .take(6)
        .collect();
    let first_pair = 1 + usize::from(histogram.is_some());
    let map = first_pair + pairs.len();
    let default_slide = if explore && !pairs.is_empty() {
        first_pair
    } else {
        0
    };
    let slide = view.profile_slide.unwrap_or(default_slide).min(map);
    let pair = slide
        .checked_sub(first_pair)
        .and_then(|i| pairs.get(i).copied());
    let other = pair.map(|p| if p.x == selected { p.y } else { p.x });
    let start = selected / PAGE * PAGE;
    let end = (start + PAGE).min(fields.len());
    let wide = width >= 660.0;
    let mut options = if wide {
        rune::col().w(184.0)
    } else {
        rune::row().w_full().flex_wrap()
    };
    options = options
        .key("studio-profile-fields")
        .role("group")
        .label("Choose a field")
        .gap(6.0);
    let root = "source".to_owned();
    let mut nodes = vec![GraphNode::new(root.clone(), source.source_title.clone())];
    let mut edges = Vec::new();
    for (offset, field) in fields[start..end].iter().enumerate() {
        let index = start + offset;
        let id = format!("field-{index}");
        nodes.push(GraphNode::new(id.clone(), field.name.clone()));
        edges.push(GraphEdge::new(root.clone(), id, GraphEdgeKind::Recorded));
        let active = selected == index || other == Some(index);
        let button = ActionButton::new(&field.name)
            .key(format!("studio-profile-field-{index}"))
            .truncate_label()
            .finish(if active {
                MetalFinish::GoldCta
            } else {
                MetalFinish::Gunmetal
            })
            .on_press_tx(choose(index))
            .build(kit, preferences, None)
            .checked(active)
            .min_w(0.0);
        options = options.child(if wide {
            button.w_full()
        } else {
            button.max_w(155.0)
        });
    }
    if fields.len() > PAGE {
        options = options.child(
            rune::row()
                .gap(6.0)
                .center_y()
                .child(
                    ActionButton::icon_only("Previous fields", &icons::CHEVRON_LEFT)
                        .key("studio-profile-prev")
                        .disabled(start == 0)
                        .on_press_tx(choose(start.saturating_sub(PAGE)))
                        .build(kit, preferences, None),
                )
                .child(quiet(
                    format!("{}–{} / {}", start + 1, end, fields.len()),
                    kit,
                ))
                .child(
                    ActionButton::icon_only("Next fields", &icons::CHEVRON_RIGHT)
                        .key("studio-profile-next")
                        .disabled(end == fields.len())
                        .on_press_tx(choose(end))
                        .build(kit, preferences, None),
                ),
        );
    }
    let field = &fields[selected];
    let graph_width = (width - if wide { 246.0 } else { 48.0 }).max(220.0);
    let source_map = ActionButton::new("Source map")
        .key("studio-profile-map")
        .on_press_tx(go_to(selected, map, "studio-lesson-back"))
        .build(kit, preferences, None);
    let navigation = navigation(slide, map + 1, selected, next_phase, preferences, kit);
    let (leading, trailing) = if wide {
        options = options.child(source_map);
        (None, Some(navigation))
    } else {
        // Keep the lesson controls reachable while a long chart or map scrolls under them.
        let header = navigation
            .child(source_map)
            .sticky_top(4.0)
            .padding(4.0)
            .radius(8.0)
            .fill(hex(SURFACE_RAISED));
        (Some(header), None)
    };
    let mut detail = rune::col()
        .key("studio-profile-detail")
        .min_w(0.0)
        .gap(if wide { 18.0 } else { 10.0 })
        .children(leading);
    if slide == map {
        let question = "Which fields belong to this source?";
        detail = detail.child(if wide {
            lesson_heading(question, kit)
        } else {
            title_label(question, kit)
        });
        if let Some(graph) = visuals::graph_with_selection(
            &nodes,
            &edges,
            0,
            graph_width,
            Some(visuals::GraphSelection::Edge(selected - start)),
            Rc::new(move |state, selection, _, tx| match selection {
                visuals::GraphSelection::Node(0) => state.select_analysis_stage(Phase::Ingest, tx),
                visuals::GraphSelection::Node(node) => choose(start + node - 1)(state, tx),
                visuals::GraphSelection::Edge(edge) => choose(start + edge)(state, tx),
            }),
            kit,
        ) {
            detail = detail.child(graph);
        }
    } else if let Some(pair) = pair {
        detail = detail.child(plots::scatter(source, pair, graph_width, kit));
    } else if let Some(hist) = histogram.filter(|_| slide == 1) {
        detail = detail.child(plots::distribution(
            hist,
            &field.name,
            graph_width,
            view.profile_bin,
            kit,
        ));
    } else {
        detail = detail.child(coverage(
            &field.name,
            source.rows_profiled,
            field.missing,
            kit,
        ));
    }
    detail = detail.children(trailing);
    let fields_panel = rune::col()
        .gap(8.0)
        .min_w(0.0)
        .child(section_name("Fields", kit))
        .child(options);
    if wide {
        body = body.child(
            rune::row()
                .w_full()
                .min_w(0.0)
                .gap(18.0)
                .items_start()
                .child(fields_panel.w(184.0))
                .child(detail.grow(1.0)),
        );
    } else {
        body = body.child(fields_panel.w_full()).child(detail.w_full());
    }
    body
}

fn coverage(name: &str, total: u64, missing: u64, kit: &Kit) -> El {
    let mut detail = rune::col()
        .gap(16.0)
        .min_w(0.0)
        .w_full()
        .child(lesson_heading("How complete is this field?", kit))
        .child(title_label(name, kit).key("studio-profile-name"));
    if total > 0 && missing <= total {
        let present = total - missing;
        let rate = if present == total {
            "100%".to_owned()
        } else {
            let tenths = u128::from(present) * 1000 / u128::from(total);
            if present > 0 && tenths == 0 {
                "<0.1%".to_owned()
            } else {
                format!("{}.{}%", tenths / 10, tenths % 10)
            }
        };
        detail = detail
            .child(
                rune::row()
                    .gap(8.0)
                    .center_y()
                    .flex_wrap()
                    .child(
                        rune::text(rate)
                            .font(rune::TextStyle {
                                size: 28.0,
                                line_height: 34.0,
                                ..kit.ty.body_medium
                            })
                            .color(hex(CYAN)),
                    )
                    .child(line("present", kit)),
            )
            .child(
                visual_primitives::proportional_bar(
                    "studio-profile-coverage",
                    name,
                    &[
                        Segment {
                            key: "present",
                            label: "populated",
                            count: present,
                            color: hex(CYAN),
                            activate: None,
                        },
                        Segment {
                            key: "missing",
                            label: "missing",
                            count: missing,
                            color: hex(GOLD),
                            activate: None,
                        },
                    ],
                    kit,
                )
                .h(56.0),
            )
            .child(
                rune::row()
                    .w_full()
                    .flex_wrap()
                    .gap(8.0)
                    .child(line(format!("{} present", number(present)), kit).grow(1.0))
                    .child(line(format!("{} missing", number(missing)), kit).color(hex(GOLD))),
            );
    } else {
        detail = detail.child(quiet("Coverage unavailable for this profile.", kit));
    }

    if total > 0 && missing <= total {
        detail = detail.child(
            line(
                format!(
                    "{} of {} rows have a value in this field.",
                    number(total - missing),
                    number(total)
                ),
                kit,
            )
            .wrap(),
        );
    }
    detail
}

fn go_to(field: usize, page: usize, focus: &'static str) -> impl Fn(&mut State, &mut Tx) {
    move |state, tx| {
        if let Some(exploration) = state.analysis.exploration.as_mut() {
            exploration.studio.profile_field = field;
            exploration.studio.profile_slide = Some(page);
            exploration.studio.profile_bin = None;
            tx.focus(focus, tx.focus_visible());
            tx.scroll_into_view(focus);
        }
    }
}

fn navigation(
    slide: usize,
    count: usize,
    selected: usize,
    next_phase: Option<Phase>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    const BACK: &str = "studio-lesson-back";
    const NEXT: &str = "studio-lesson-next";
    let last = slide + 1 == count;
    let next = if let Some(phase) = next_phase.filter(|_| last) {
        next_stage_action(phase, preferences, kit)
    } else {
        ActionButton::new("Next")
            .key(NEXT)
            .disabled(last)
            .finish(MetalFinish::GoldCta)
            .on_press_tx(go_to(
                selected,
                slide + 1,
                if slide + 2 >= count {
                    next_phase.map_or(BACK, |_| "analysis-studio-next-stage")
                } else {
                    NEXT
                },
            ))
            .build(kit, preferences, None)
    };
    rune::row()
        .key("studio-lesson-navigation")
        .w_full()
        .center_y()
        .flex_wrap()
        .gap(6.0)
        .child(
            ActionButton::new("Back")
                .key(BACK)
                .disabled(slide == 0)
                .on_press_tx(go_to(
                    selected,
                    slide.saturating_sub(1),
                    if slide <= 1 { NEXT } else { BACK },
                ))
                .build(kit, preferences, None),
        )
        .child(rune::spacer())
        .child(dots(slide, count, kit))
        .child(rune::spacer())
        .child(next)
}
