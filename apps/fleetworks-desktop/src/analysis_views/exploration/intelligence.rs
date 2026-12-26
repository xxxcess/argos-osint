//! Roadmap and bounded field comparisons from the current companion snapshot.

use std::collections::BTreeSet;
use std::rc::Rc;

use fleetworks_contracts::analysis::AnalysisExploration;
use fleetworks_contracts::analysis::ExplorationCandidate;
use fleetworks_contracts::analysis::ExplorationRoadmap;
use fleetworks_contracts::analysis::FieldRelationship;
use fleetworks_contracts::analysis::FieldRelationshipSupport;
use fleetworks_contracts::analysis::GraphEdge;
use fleetworks_contracts::analysis::GraphEdgeKind;
use fleetworks_contracts::analysis::GraphNode;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::Stage;
use fleetworks_contracts::analysis::VerificationReceipt;
use rune::El;
use rune::Tx;
use rune_kit::Kit;

use super::super::panel;
use super::can_choose_next_lens;
use super::focus_control;
use super::lessons;
use super::profile;
use super::visuals;
use super::ActionButton;
use super::Exploration;
use super::MetalFinish;
use super::Phase;
use super::State;
use super::StudioLesson;
use super::ViewPreferences;
use crate::analysis::exploration::ExplorationPanel;
use crate::analysis::exploration::RelationshipSelection;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;

const ROADMAP: &str = "analysis-roadmap";
const RELATIONSHIPS: &str = "analysis-field-relationships";
const OPEN_ROADMAP: &str = "analysis-open-roadmap";
const OPEN_RELATIONSHIPS: &str = "analysis-open-field-relationships";
const REVIEW: &str = "analysis-roadmap-review-next";
const DETAIL: &str = "analysis-field-relationship-detail";
const WIDE_CONTENT_WIDTH: f32 = 980.0;

pub(super) fn toolbar(
    selected: Option<ExplorationPanel>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let choices = [
        (
            "Exploration roadmap",
            OPEN_ROADMAP,
            ROADMAP,
            ExplorationPanel::Roadmap,
        ),
        (
            "Field relationships",
            OPEN_RELATIONSHIPS,
            RELATIONSHIPS,
            ExplorationPanel::Relationships,
        ),
    ];
    rune::row()
        .key("analysis-intelligence-navigation")
        .label("Dataset review")
        .role("group")
        .flex_wrap()
        .gap(6.0)
        .children(choices.into_iter().map(|(label, key, target, panel)| {
            let active = selected == Some(panel);
            ActionButton::new(label)
                .key(key)
                .finish(if active {
                    MetalFinish::GoldCta
                } else {
                    MetalFinish::Gunmetal
                })
                .on_press_tx(move |state: &mut State, tx| {
                    let Some(exploration) = &mut state.analysis.exploration else {
                        return;
                    };
                    exploration.studio.intelligence_panel = Some(panel);
                    exploration.studio.lesson = StudioLesson::Result;
                    focus_control(tx, target);
                })
                .build(kit, preferences, None)
                .checked(active)
        }))
}

pub(super) fn view(
    selected: ExplorationPanel,
    state: &State,
    exploration: &Exploration,
    snapshot: &AnalysisExploration,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let (title, key, opener) = match selected {
        ExplorationPanel::Roadmap => ("Exploration roadmap", ROADMAP, OPEN_ROADMAP),
        ExplorationPanel::Relationships => {
            ("Field relationships", RELATIONSHIPS, OPEN_RELATIONSHIPS)
        }
    };
    let close = move |state: &mut State, tx: &mut Tx| {
        if let Some(exploration) = &mut state.analysis.exploration {
            exploration.studio.intelligence_panel = None;
            focus_control(tx, opener);
        }
    };
    let mut body = rune::col()
        .w_full()
        .min_w(0.0)
        .gap(12.0)
        .child(
            rune::row()
                .center_y()
                .flex_wrap()
                .gap(8.0)
                .child(
                    heading(title, kit)
                        .key(key)
                        .role("heading")
                        .focusable(true)
                        .focus_ring(2.0, 2.0, kit.c.border_focus),
                )
                .child(
                    ActionButton::new("Back to analysis")
                        .key("analysis-intelligence-back")
                        .on_press_tx(close)
                        .build(kit, preferences, None),
                ),
        )
        .child(
            quiet(
                format!(
                    "{} · Revision {} · {} rows profiled",
                    snapshot.context.source_title,
                    snapshot.run.scope.revision,
                    profile::number(snapshot.context.rows_profiled)
                ),
                kit,
            )
            .wrap_anywhere(),
        );
    let Some(roadmap) = &snapshot.context.roadmap else {
        let reason = if exploration.reading() {
            "Loading the saved details…"
        } else {
            "This run has no saved roadmap or relationship provenance."
        };
        return body.child(line(reason, kit).role("status").wrap());
    };
    match selected {
        ExplorationPanel::Roadmap => {
            body = body.child(roadmap_view(
                state,
                exploration,
                snapshot,
                roadmap,
                width,
                preferences,
                kit,
            ));
        }
        ExplorationPanel::Relationships => {
            body = body.child(relationships(
                state,
                exploration,
                snapshot,
                roadmap,
                width,
                preferences,
                kit,
            ));
        }
    }
    body
}

fn side_by_side(left: El, right: El, width: f32) -> El {
    if width >= WIDE_CONTENT_WIDTH {
        rune::row()
            .w_full()
            .min_w(0.0)
            .gap(12.0)
            .items_start()
            .child(left.w(width * 0.58))
            .child(right.grow(1.0).min_w(0.0))
    } else {
        rune::col()
            .w_full()
            .min_w(0.0)
            .gap(10.0)
            .child(left)
            .child(right)
    }
}

fn candidate(candidate: &ExplorationCandidate, snapshot: &AnalysisExploration, kit: &Kit) -> El {
    let field = |index| {
        snapshot
            .context
            .observed_fields
            .get(index)
            .map(|field: &fleetworks_contracts::analysis::ProfileColumn| field.name.as_str())
    };
    let roles = [
        ("Group", candidate.roles.group),
        ("Order", candidate.roles.order),
        ("Target", candidate.roles.target),
    ];
    let coverage = &candidate.coverage;
    let scan = if coverage.full_source {
        format!(
            "Full source scan · {} rows",
            profile::number(coverage.source_rows)
        )
    } else if let Some(limit) = coverage.max_input_rows {
        format!(
            "Bounded analysis · up to {} rows",
            profile::number(limit.min(coverage.source_rows))
        )
    } else {
        "Bounded analysis".to_owned()
    };
    rune::col()
        .min_w(0.0)
        .gap(3.0)
        .child(line(candidate.lens.label(), kit).wrap())
        .child(quiet(&candidate.reason, kit).wrap_anywhere())
        .child(quiet(format!("{} lens slot · {scan}", candidate.lens_cost), kit).wrap())
        .child(
            quiet(
                format!(
                    "Role coverage · {} of {} evaluated rows",
                    profile::number(coverage.eligible_rows),
                    profile::number(coverage.evaluated_rows)
                ),
                kit,
            )
            .wrap(),
        )
        .children(roles.into_iter().filter_map(|(role, index)| {
            Some(quiet(format!("{role} · {}", field(index?)?), kit).wrap_anywhere())
        }))
        .children((!candidate.roles.fields.is_empty()).then(|| {
            let fields = candidate
                .roles
                .fields
                .iter()
                .take(8)
                .filter_map(|&index| field(index))
                .collect::<Vec<_>>();
            quiet(format!("Selected fields · {}", fields.join(", ")), kit).wrap_anywhere()
        }))
}

fn roadmap_view(
    state: &State,
    exploration: &Exploration,
    snapshot: &AnalysisExploration,
    roadmap: &ExplorationRoadmap,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let verification = snapshot
        .run
        .receipts
        .iter()
        .find(|receipt| receipt.stage == Stage::Verify);
    let verified = verification.and_then(|receipt| receipt.verification);
    let published = snapshot.publication.is_some() && crate::analysis::published(&snapshot.run);
    let path = rune::col()
        .min_w(0.0)
        .gap(9.0)
        .child(heading("Investigation", kit).role("heading"))
        .child(super::super::run_status(snapshot.run.status, kit))
        .child(candidate(&roadmap.selected, snapshot, kit))
        .children(roadmap.previous_verification.as_ref().map(|prior| {
            let result = match prior.receipt.verification {
                Some(VerificationReceipt::Passed { .. }) => "Recomputation passed",
                Some(VerificationReceipt::Failed) => "Recomputation failed",
                Some(VerificationReceipt::NotRun) => "Verification did not run",
                _ => "Verification provenance unavailable",
            };
            quiet(
                format!("Previous lens · {} · {result}", prior.lens.label()),
                kit,
            )
            .wrap()
        }));
    let remaining = roadmap.remaining_lenses;
    let alternatives = rune::col()
        .min_w(0.0)
        .gap(10.0)
        .child(heading("Eligible follow-ups", kit).role("heading"))
        .child(
            quiet(
                format!(
                    "{} remaining in this journey",
                    profile::number(remaining.into())
                ),
                kit,
            )
            .wrap(),
        )
        .children(
            roadmap
                .alternatives
                .iter()
                .map(|step| candidate(step, snapshot, kit)),
        )
        .children(
            roadmap
                .alternatives
                .is_empty()
                .then(|| quiet("No further lens was admitted for this revision.", kit).wrap()),
        )
        .children(can_choose_next_lens(state, exploration).then(|| {
            ActionButton::new("Review next lens")
                .key(REVIEW)
                .finish(MetalFinish::GoldCta)
                .on_press_tx(review_next)
                .build(kit, preferences, None)
        }));
    let summary = match verified {
        Some(VerificationReceipt::Passed { cited_rows }) => format!(
            "Recomputation passed · {} source references",
            profile::number(cited_rows as u64)
        ),
        Some(VerificationReceipt::Failed) => "Recomputation failed".to_owned(),
        Some(VerificationReceipt::NotRun) => "Verification did not run".to_owned(),
        _ => verification.map_or_else(
            || "No saved verification receipt".to_owned(),
            |receipt| receipt.status.label().to_owned(),
        ),
    };
    let evidence = rune::col()
        .min_w(0.0)
        .gap(5.0)
        .child(heading("Source verification", kit).role("heading"))
        .child(line(summary, kit).wrap())
        .children(
            verification
                .and_then(|receipt| receipt.detail.as_deref())
                .map(|detail| quiet(detail, kit).wrap_anywhere()),
        )
        .children(published.then(|| {
            ActionButton::new("Open product and evidence")
                .key("analysis-roadmap-product")
                .on_press_tx(|state: &mut State, tx| {
                    state.show_exploration_product("analysis-roadmap-product", tx)
                })
                .build(kit, preferences, None)
        }));
    rune::col()
        .w_full()
        .gap(12.0)
        .min_w(0.0)
        .child(side_by_side(
            panel(path, preferences),
            panel(alternatives, preferences),
            width,
        ))
        .child(panel(evidence, preferences))
}

fn review_next(state: &mut State, tx: &mut Tx) {
    if !state
        .analysis
        .exploration
        .as_ref()
        .is_some_and(|exploration| can_choose_next_lens(state, exploration))
    {
        return;
    }
    let return_to_roadmap = state
        .analysis
        .exploration
        .as_ref()
        .is_some_and(|exploration| {
            exploration.studio.intelligence_panel == Some(ExplorationPanel::Roadmap)
        });
    state.select_analysis_stage(Phase::Publish, tx);
    let focus = state.analysis.exploration.as_ref().and_then(|exploration| {
        Some(lessons::lens_focus(
            state,
            exploration,
            exploration.displayed_snapshot()?,
            true,
        ))
    });
    if let Some(exploration) = &mut state.analysis.exploration {
        exploration.studio.reviewing_frontier = false;
        exploration.studio.return_to_roadmap = return_to_roadmap;
        exploration.studio.intelligence_panel = None;
        exploration.studio.lesson = StudioLesson::NextLens;
    }
    if let Some(focus) = focus {
        focus_control(tx, &focus);
    }
}

fn field_name(snapshot: &AnalysisExploration, field: usize) -> Option<&str> {
    snapshot
        .context
        .observed_fields
        .get(field)
        .map(|column| column.name.as_str())
}

fn relationship_label(snapshot: &AnalysisExploration, edge: &FieldRelationship) -> Option<String> {
    let [left, right] = edge.fields;
    Some(format!(
        "{} and {}",
        field_name(snapshot, left)?,
        field_name(snapshot, right)?
    ))
}

fn select_relationship(
    state: &mut State,
    selected: RelationshipSelection,
    opener: &str,
    tx: &mut Tx,
) {
    if let Some(exploration) = &mut state.analysis.exploration {
        exploration.studio.relationship_selection = Some(selected);
        exploration.studio.relationship_opener = Some(opener.to_owned());
        focus_control(tx, DETAIL);
    }
}

fn relationship_detail_title(text: impl Into<String>, kit: &Kit) -> El {
    heading(text, kit)
        .key(DETAIL)
        .role("heading")
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
}

fn relationships(
    state: &State,
    exploration: &Exploration,
    snapshot: &AnalysisExploration,
    roadmap: &ExplorationRoadmap,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let eligible: Vec<_> = roadmap
        .relationships
        .iter()
        .enumerate()
        .filter_map(|(index, edge)| Some((index, edge, relationship_label(snapshot, edge)?)))
        .collect();
    if eligible.is_empty() {
        return rune::col().gap(8.0).min_w(0.0)
            .child(line("The saved profile has no eligible field comparisons with sufficient joint support.", kit).wrap())
            .child(ActionButton::new("Inspect profile fields").key("analysis-relationships-open-profile")
                .on_press_tx(|state: &mut State, tx| {
                    if let Some(exploration) = &mut state.analysis.exploration {
                        exploration.studio.intelligence_panel = None;
                    }
                    state.select_analysis_stage(Phase::Initialize, tx);
                }).build(kit, preferences, None));
    }
    let selected = exploration
        .studio
        .relationship_selection
        .unwrap_or(RelationshipSelection::Edge(eligible[0].0));
    let fields: Vec<_> = eligible
        .iter()
        .flat_map(|(_, edge, _)| edge.fields)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let node_id = |field| format!("field-{field}");
    let nodes: Vec<_> = fields
        .iter()
        .filter_map(|&field| {
            Some(GraphNode::new(
                node_id(field),
                field_name(snapshot, field)?.to_owned(),
            ))
        })
        .collect();
    let edges: Vec<_> = eligible
        .iter()
        .map(|(_, edge, _)| {
            let [left, right] = edge.fields;
            GraphEdge::new(node_id(left), node_id(right), GraphEdgeKind::Candidate)
        })
        .collect();
    let map_selection = match selected {
        RelationshipSelection::Field(field) => fields
            .iter()
            .position(|&candidate| candidate == field)
            .map(visuals::GraphSelection::Node),
        RelationshipSelection::Edge(edge) => eligible
            .iter()
            .position(|(index, _, _)| *index == edge)
            .map(visuals::GraphSelection::Edge),
    };
    let edge_indices: Vec<_> = eligible.iter().map(|(index, _, _)| *index).collect();
    let map_width = if width >= WIDE_CONTENT_WIDTH {
        width * 0.58
    } else {
        width
    };
    let graph = visuals::graph_with_selection(
        &nodes,
        &edges,
        usize::MAX,
        (map_width - 36.0).min(1024.0),
        map_selection,
        Rc::new(move |state, choice, opener, tx| {
            let selection = match choice {
                visuals::GraphSelection::Edge(index) => edge_indices
                    .get(index)
                    .copied()
                    .map(RelationshipSelection::Edge),
                visuals::GraphSelection::Node(index) => {
                    fields.get(index).copied().map(RelationshipSelection::Field)
                }
            };
            if let Some(selection) = selection {
                select_relationship(state, selection, opener, tx);
            }
        }),
        kit,
    );
    let map = rune::col()
        .min_w(0.0)
        .gap(9.0)
        .child(heading("Field relationship map", kit).role("heading"))
        .children(graph)
        .children(eligible.iter().map(|(index, _, label)| {
            let edge = *index;
            let key = format!("analysis-field-relationship-{edge}");
            let opener = key.clone();
            ActionButton::new(label)
                .key(key)
                .truncate_label()
                .on_press_tx(move |state: &mut State, tx| {
                    select_relationship(state, RelationshipSelection::Edge(edge), &opener, tx)
                })
                .build(kit, preferences, None)
                .checked(selected == RelationshipSelection::Edge(edge))
                .w_full()
                .min_w(0.0)
        }));
    let detail = match selected {
        RelationshipSelection::Field(field) => {
            let column = &snapshot.context.observed_fields[field];
            let present = snapshot
                .context
                .rows_profiled
                .saturating_sub(column.missing);
            rune::col()
                .gap(6.0)
                .min_w(0.0)
                .child(relationship_detail_title(&column.name, kit))
                .child(
                    line(
                        format!(
                            "{} populated · {} numeric · {} distinct values or more",
                            profile::number(present),
                            profile::number(column.numeric),
                            profile::number(column.distinct_at_least)
                        ),
                        kit,
                    )
                    .wrap(),
                )
                .child(
                    quiet(
                        "Select a connected pair to inspect how its fields were compared.",
                        kit,
                    )
                    .wrap(),
                )
        }
        RelationshipSelection::Edge(edge) => {
            let (_, relationship, title) = eligible
                .iter()
                .find(|(index, _, _)| *index == edge)
                .unwrap_or(&eligible[0]);
            edge_detail(
                state,
                exploration,
                snapshot,
                relationship,
                title,
                preferences,
                kit,
            )
        }
    };
    let detail = detail.children(exploration.studio.relationship_opener.as_ref().map(|_| {
        ActionButton::new("Back to map selection")
            .key("analysis-field-relationship-map-back")
            .on_press_tx(|state: &mut State, tx| {
                if let Some(exploration) = &mut state.analysis.exploration {
                    if let Some(opener) = exploration.studio.relationship_opener.take() {
                        focus_control(tx, &opener);
                    }
                }
            })
            .build(kit, preferences, None)
    }));
    let comparison = if let RelationshipSelection::Edge(edge) = selected {
        roadmap.relationships.get(edge).and_then(|edge| {
            profile::comparison_grid(
                &snapshot.context,
                edge.fields,
                (width - 48.0).min(940.0),
                kit,
            )
        })
    } else {
        None
    };
    rune::col()
        .w_full()
        .min_w(0.0)
        .gap(12.0)
        .child(side_by_side(
            panel(map, preferences),
            panel(detail, preferences),
            width,
        ))
        .children(comparison.map(|grid| panel(grid, preferences)))
}

fn edge_detail(
    state: &State,
    exploration: &Exploration,
    snapshot: &AnalysisExploration,
    relationship: &FieldRelationship,
    title: &str,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let metric = match relationship.support {
        FieldRelationshipSupport::NumericAssociation {
            binned_pearson_milli,
        } => format!(
            "Binned Pearson correlation · {:.3}",
            f64::from(binned_pearson_milli) / 1000.0
        ),
        FieldRelationshipSupport::RepeatedLinkCandidate {
            corroborated_rows,
            independent_blocks,
            conflicting_rows,
        } => format!(
            "{} corroborating rows · {} independent blocks · {} rows with conflicting mappings",
            profile::number(corroborated_rows),
            profile::number(independent_blocks),
            profile::number(conflicting_rows)
        ),
        _ => "Comparison statistic unavailable".to_owned(),
    };
    let nominated_link = matches!(
        relationship.support,
        FieldRelationshipSupport::RepeatedLinkCandidate { .. }
    );
    let field_names = relationship.fields.map(|field| field_name(snapshot, field));
    let published_link = nominated_link
        && snapshot.run.lens == Lens::EntityLinkReview
        && snapshot.publication.is_some()
        && crate::analysis::published(&snapshot.run)
        && field_names.iter().all(|name| {
            name.is_some_and(|name| snapshot.run.scope.fields.iter().any(|field| field == name))
        });
    let can_review_link = nominated_link
        && can_choose_next_lens(state, exploration)
        && lessons::follow_up_lenses(snapshot).any(|lens| lens == Lens::EntityLinkReview);
    rune::col()
        .gap(6.0)
        .min_w(0.0)
        .child(relationship_detail_title(title, kit))
        .child(line(metric, kit).wrap())
        .child(
            quiet(
                format!(
                    "{} jointly usable · {} examined · {} source rows",
                    profile::number(relationship.jointly_usable_rows),
                    profile::number(relationship.examined_rows),
                    profile::number(relationship.source_rows)
                ),
                kit,
            )
            .wrap(),
        )
        .child(
            quiet(
                if relationship.examined_rows < relationship.source_rows {
                    "Sampled profile comparison"
                } else {
                    "Full profile comparison"
                },
                kit,
            )
            .wrap(),
        )
        .child(
            quiet(
                "Independent verification of this comparison is pending.",
                kit,
            )
            .wrap(),
        )
        .children(published_link.then(|| {
            ActionButton::new("Open link review evidence")
                .key("analysis-relationship-product")
                .on_press_tx(|state: &mut State, tx| {
                    state.show_exploration_product("analysis-relationship-product", tx)
                })
                .build(kit, preferences, None)
        }))
        .children(can_review_link.then(|| {
            ActionButton::new("Review next lens")
                .key("analysis-relationship-review-next")
                .on_press_tx(review_next)
                .build(kit, preferences, None)
        }))
}

pub(super) fn return_from_review(state: &mut State, tx: &mut Tx) {
    if let Some(exploration) = &mut state.analysis.exploration {
        exploration.studio.return_to_roadmap = false;
        exploration.studio.reviewing_frontier = false;
        exploration.studio.lesson = StudioLesson::Result;
        exploration.studio.intelligence_panel = Some(ExplorationPanel::Roadmap);
        focus_control(tx, REVIEW);
    }
}
