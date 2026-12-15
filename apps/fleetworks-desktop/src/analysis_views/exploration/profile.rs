//! A field selection always refers to the current saved profile, never a new scan.
use crate::icons;
use std::rc::Rc;

use fleetworks_contracts::analysis::{AnalysisExploration, GraphEdge, GraphEdgeKind, GraphNode};
use rune::{El, Tx};
use rune_kit::Kit;

use super::{
    line, quiet, section_name, title_label, visuals, ActionButton, MetalFinish, Phase, State,
    StudioView, ViewPreferences,
};
use crate::theme::hex;
use crate::visual_primitives::{self, Segment, CYAN, GOLD};

const PAGE: usize = 6;

fn number(count: u64) -> String {
    let digits = count.to_string();
    let mut result = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            result.push(',');
        }
        result.push(digit);
    }
    result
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
        .fill(kit.c.bg_deep)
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
                let key = format!("studio-profile-field-{index}");
                tx.scroll_into_view(key.as_str());
                tx.focus(key, tx.focus_visible());
            }
        }
    }
}

pub(super) fn view(
    snapshot: &AnalysisExploration,
    view: &StudioView,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let source = &snapshot.context;
    let fields = &source.observed_fields;
    let mut body = rune::col()
        .gap(12.0)
        .w_full()
        .min_w(0.0)
        .child(metrics(snapshot, kit));
    if fields.is_empty() {
        return body
            .child(line("No field measurements were recorded for this profile.", kit).wrap());
    }
    let selected = view.profile_field.min(fields.len() - 1);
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
        let button = ActionButton::new(&field.name)
            .key(format!("studio-profile-field-{index}"))
            .truncate_label()
            .finish(if selected == index {
                MetalFinish::GoldCta
            } else {
                MetalFinish::Gunmetal
            })
            .on_press_tx(choose(index))
            .build(kit, preferences, None)
            .checked(selected == index)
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
    let total = source.rows_profiled;
    let mut detail = rune::col()
        .key("studio-profile-detail")
        .min_w(0.0)
        .gap(8.0)
        .child(title_label(&field.name, kit).key("studio-profile-name"));
    if total > 0 && field.missing <= total {
        let present = total - field.missing;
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
                    .child(line("populated", kit)),
            )
            .child(visual_primitives::proportional_bar(
                "studio-profile-coverage",
                &field.name,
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
                        count: field.missing,
                        color: hex(GOLD),
                        activate: None,
                    },
                ],
                kit,
            ))
            .child(
                rune::row()
                    .w_full()
                    .flex_wrap()
                    .gap(8.0)
                    .child(quiet(format!("{} populated", number(present)), kit).grow(1.0))
                    .child(
                        quiet(format!("{} missing", number(field.missing)), kit).color(hex(GOLD)),
                    ),
            );
    } else {
        detail = detail.child(quiet("Coverage unavailable for this profile.", kit));
    }
    let graph_width = (width - if wide { 228.0 } else { 40.0 }).max(180.0);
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
    let fields_panel = rune::col()
        .gap(8.0)
        .min_w(0.0)
        .child(section_name("Select a field", kit))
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
