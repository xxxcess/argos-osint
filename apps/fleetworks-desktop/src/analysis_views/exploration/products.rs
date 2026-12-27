//! Product families over one fenced publication. Changing family never submits a job
//! or changes the finding that owns the chart, filters and evidence inspector.
use super::*;
use crate::analysis::exploration::ProductFamily;
use fleetworks_contracts::adaptive::{self, Cue, Domain};
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::visual_discovery::Family;

pub(super) const REVIEW: &str = "analysis-frontier-review";

mod atlas;
mod overview;
mod pulse;

use crate::theme::{hex, ACCENT, MOLTEN_ACCENT, SURFACE_RAISED};

const TABS: [(ProductFamily, &str, &str); 4] = [
    (ProductFamily::Atlas, "Atlas", "analysis-products-atlas"),
    (ProductFamily::Pulse, "Pulse", "analysis-products-pulse"),
    (
        ProductFamily::Frontier,
        "Frontier",
        "analysis-products-frontier",
    ),
    (
        ProductFamily::Synthesis,
        "Synthesis",
        "analysis-products-synthesis",
    ),
];

fn switch(
    family: Option<ProductFamily>,
    active: bool,
    key: &'static str,
) -> impl Fn(&mut State, &mut Tx) + Copy {
    move |state, tx| {
        if let Some(e) = &mut state.analysis.exploration {
            let view = &mut e.studio;
            view.product_family = family.filter(|_| !active);
            view.product_overview = family.is_none() && !active;
            view.product_chapter = 0;
            view.product_cursor = 0;
            view.product_expanded = false;
            focus_control(tx, key);
        }
    }
}

fn finish(active: bool) -> MetalFinish {
    if active {
        MetalFinish::GoldCta
    } else {
        MetalFinish::ObsidianPill
    }
}

pub(super) fn selector(view: &StudioView, preferences: ViewPreferences, kit: &Kit) -> El {
    let mut row = rune::row()
        .key("analysis-products")
        .role("group")
        .label("Published evidence views")
        .focus_group()
        .w_full()
        .flex_wrap()
        .center_y()
        .gap(5.0);
    for (family, title, key) in std::iter::once((None, "Overview", "analysis-products-overview"))
        .chain(TABS.map(|(f, t, k)| (Some(f), t, k)))
    {
        let active = family.map_or(view.product_overview, |f| view.product_family == Some(f));
        row = row.child(
            finding_button(
                ActionButton::new(title).key(key).finish(finish(active)),
                switch(family, active, key),
                true,
                preferences,
                kit,
            )
            .checked(active),
        );
    }
    row
}

fn pick(index: usize) -> impl Fn(&mut State, &mut Tx) + Copy {
    move |state, _| {
        if let Some(e) = &mut state.analysis.exploration {
            e.studio.product_cursor = index;
        }
    }
}

fn links(family: Family) -> bool {
    matches!(family, Family::Relationship | Family::Association)
}

fn chapters(
    product: ProductFamily,
    snapshot: &AnalysisExploration,
    candidates: &[(usize, &Finding)],
    step: usize,
) -> Vec<(usize, Family)> {
    discovery::ranked(&snapshot.run, candidates, step, |family| match product {
        ProductFamily::Atlas => links(family),
        ProductFamily::Pulse => {
            matches!(family, Family::Time | Family::Comparison | Family::Sequence)
        }
        ProductFamily::Synthesis => true,
        ProductFamily::Frontier => false,
    })
}

fn pager(cursor: usize, total: usize, unit: &str, preferences: ViewPreferences, kit: &Kit) -> El {
    let mut row = rune::row()
        .center_y()
        .flex_wrap()
        .gap(8.0)
        .child(quiet(format!("{unit} {} / {total}", cursor + 1), kit).role("status"));
    for (label, key, index, enabled) in [
        (
            "Previous",
            "analysis-product-prev",
            cursor.saturating_sub(1),
            cursor > 0,
        ),
        (
            "Next",
            "analysis-product-next",
            cursor + 1,
            cursor + 1 < total,
        ),
    ] {
        row = row.child(finding_button(
            ActionButton::new(label).key(key).disabled(!enabled),
            pick(index),
            enabled,
            preferences,
            kit,
        ));
    }
    row
}

fn split(main: El, side: El, wide: bool) -> El {
    let row = if wide {
        rune::row()
            .items_start()
            .child(main.w(0.0).grow(1.0))
            .child(side.w(260.0))
    } else {
        rune::col().child(main.w_full()).child(side.w_full())
    };
    row.w_full().min_w(0.0).gap(12.0)
}

fn well() -> El {
    rune::col()
        .min_w(0.0)
        .gap(8.0)
        .padding(12.0)
        .radius(9.0)
        .fill(hex(SURFACE_RAISED))
}

fn selection(finding: &Finding, cursor: usize, family: Family) -> Option<String> {
    if links(family) {
        if let Some(FindingData::Graph { nodes, edges }) = &finding.data {
            let edge = edges.get(cursor)?;
            let endpoint = |id: &str| nodes.iter().find(|n| n.id == id).map(|n| n.label.as_str());
            return Some(format!(
                "{}  ↔  {}",
                endpoint(&edge.from)?,
                endpoint(&edge.to)?
            ));
        }
    } else if let Some(chart) = &finding.chart {
        let mark = chart.marks.get(cursor)?;
        if let (ChartKind::Paired, Some(before)) = (chart.kind, &mark.comparison) {
            return Some(format!(
                "{} · {} → {} {}",
                mark.label, before, mark.value, chart.unit
            ));
        }
        if let (Some(count), Some(total)) = (mark.count, mark.denominator) {
            return Some(format!(
                "{} · {}",
                mark.label,
                count_with_total(count, Some(total), "record")
            ));
        }
        return Some(visuals::mark_description(mark, chart));
    }
    let Some(FindingData::Table { rows, columns }) = &finding.data else {
        return None;
    };
    Some(format!(
        "{} · {}",
        columns.first()?,
        rows.get(cursor)?.first()?
    ))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn view(
    state: &State,
    exploration: &Exploration,
    snapshot: &AnalysisExploration,
    candidates: &[(usize, &Finding)],
    step: usize,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let view = &exploration.studio;
    let mut body = rune::col()
        .key("analysis-product-workspace")
        .w_full()
        .min_w(0.0)
        .gap(10.0);
    let wide = width >= 730.0;
    let inner = (width
        - if wide && !view.product_expanded {
            272.0
        } else {
            0.0
        }
        - 42.0)
        .max(220.0);
    let product = view.product_family;
    let workspace = match product {
        None => overview::cards(snapshot, candidates, step, width, preferences, kit),
        Some(ProductFamily::Frontier) => split(
            overview::fields(snapshot, view.product_cursor, inner, preferences, kit),
            well().child(frontier(
                state,
                exploration,
                snapshot,
                260.0,
                preferences,
                kit,
            )),
            wide,
        ),
        Some(product) => {
            let ranked = chapters(product, snapshot, candidates, step);
            let chapter = view.product_chapter.min(ranked.len().saturating_sub(1));
            let Some(&(position, family)) = ranked.get(chapter) else {
                let message = match product {
                    ProductFamily::Atlas => "No observed relationships in this publication.",
                    ProductFamily::Pulse => {
                        "No supported comparison or ordered series in this publication."
                    }
                    _ => "No observed or verified views with sufficient support.",
                };
                return body.child(quiet(message, kit).role("status").wrap());
            };
            let (index, finding) = candidates[position];
            let story = product == ProductFamily::Synthesis;
            if ranked.len() > 1 || story {
                let mut rail = rune::row()
                    .gap(5.0)
                    .center_y()
                    .flex_wrap()
                    .child(section_name(if story { "Chapters" } else { "Views" }, kit));
                for (i, &(_, kind)) in ranked.iter().enumerate() {
                    let label = format!("{:02}  {}", i + 1, discovery::label(kind));
                    rail = rail.child(
                        finding_button(
                            ActionButton::new(label)
                                .key(format!("analysis-product-chapter-{i}"))
                                .finish(finish(i == chapter)),
                            move |state, _| {
                                if let Some(e) = &mut state.analysis.exploration {
                                    e.studio.product_chapter = i;
                                    e.studio.product_cursor = 0;
                                }
                            },
                            true,
                            preferences,
                            kit,
                        )
                        .checked(i == chapter),
                    );
                }
                body = body.child(rail);
            }
            let (total, unit) = if links(family) {
                (
                    atlas::len(finding),
                    if matches!(finding.data, Some(FindingData::Graph { .. })) {
                        "Link"
                    } else {
                        "Row"
                    },
                )
            } else {
                (
                    pulse::len(finding),
                    if finding.chart.is_some() {
                        "Mark"
                    } else {
                        "Row"
                    },
                )
            };
            let cursor = view.product_cursor.min(total.saturating_sub(1));
            let plot = if links(family) {
                atlas::canvas(finding, cursor, inner, preferences, kit)
            } else {
                pulse::canvas(finding, cursor, inner, preferences, kit)
            };
            let mut main = well()
                .key("analysis-product-canvas")
                .child(title_label(&finding.title, kit).wrap_anywhere())
                .child(plot);
            if total > 1 {
                main = main.child(pager(cursor, total, unit, preferences, kit));
            }
            let mut side = well()
                .key("analysis-product-evidence")
                .child(
                    section_name(if story { "Evidence brief" } else { "Evidence" }, kit)
                        .color(hex(ACCENT)),
                )
                .child(
                    line(
                        format!("{} · Finding {}", finding.verification.label(), index + 1),
                        kit,
                    )
                    .wrap(),
                );
            if let Some(value) = selection(finding, cursor, family) {
                side = side.child(
                    title_label(value, kit)
                        .color(hex(MOLTEN_ACCENT))
                        .key("analysis-product-selection")
                        .role("status")
                        .wrap_anywhere(),
                );
            }
            if story {
                side = side
                    .child(section_name("Whole finding", kit))
                    .child(line(counts::detail(finding, snapshot.run.lens), kit).wrap_anywhere());
            }
            if let Some(n) = finding.denominator {
                side = side.child(
                    quiet(format!("Denominator · {}", counts::grouped_count(n)), kit).wrap(),
                );
            }
            side = side
                .child(quiet(&finding.method, kit).wrap_anywhere())
                .children(
                    finding
                        .limitations
                        .iter()
                        .map(|s| quiet(s, kit).color(hex(MOLTEN_ACCENT)).wrap_anywhere()),
                )
                .child(finding_button(
                    ActionButton::new("Open finding").key(format!("analysis-product-open-{index}")),
                    move |state, tx| {
                        if let Some(e) = &mut state.analysis.exploration {
                            e.studio.product_family = None;
                            e.studio.product_expanded = false;
                        }
                        state.select_studio_finding(Phase::Publish, position, tx);
                        focus_control(tx, "analysis-products-overview");
                    },
                    true,
                    preferences,
                    kit,
                ));
            if let Some(value) = selection(finding, cursor, family) {
                side = side.child(
                    title_label(value, kit)
                        .color(hex(MOLTEN_ACCENT))
                        .key("analysis-product-selection")
                        .role("status")
                        .wrap_anywhere(),
                );
            }
            if story {
                side = side.child(section_name("Whole finding", kit)).children(
                    lessons::follow_up_lenses(snapshot).next().map(|lens| {
                        quiet(
                            format!("Next question · {}", super::super::guide::lens_scope(lens)),
                            kit,
                        )
                        .wrap()
                    }),
                );
            }
            let expanded = view.product_expanded;
            body = body.child(
                rune::row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .flex_wrap()
                    .child(
                        quiet(
                            format!(
                                "{}  /  {}  ·  Revision {}",
                                discovery::label(family),
                                snapshot.run.lens.label(),
                                snapshot.run.scope.revision
                            ),
                            kit,
                        )
                        .min_w(0.0)
                        .grow(1.0)
                        .wrap_anywhere(),
                    )
                    .child(
                        finding_button(
                            ActionButton::new(if expanded {
                                "Show evidence"
                            } else {
                                "Expand canvas"
                            })
                            .key("analysis-product-expand"),
                            move |state, _| {
                                if let Some(e) = &mut state.analysis.exploration {
                                    e.studio.product_expanded = !expanded;
                                }
                            },
                            true,
                            preferences,
                            kit,
                        )
                        .checked(expanded),
                    ),
            );
            if expanded {
                main.w_full()
            } else {
                split(main, side, wide)
            }
        }
    };
    let workspace = workspace.key(format!(
        "analysis-product-panel-{product:?}-{}",
        view.product_chapter
    ));
    body.child(if preferences.reduced_motion {
        workspace.instant_changes()
    } else {
        workspace.transition(rune::Transition::offset(0.0, 6.0))
    })
}

fn frontier(
    state: &State,
    exploration: &Exploration,
    snapshot: &AnalysisExploration,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let context = &snapshot.context;
    let run = &snapshot.run;
    let mut body = rune::col()
        .key("analysis-frontier")
        .w_full()
        .min_w(0.0)
        .gap(6.0)
        .child(heading("Next useful question", kit).role("heading"))
        .child(
            quiet(
                format!(
                    "Checked · {} · {} rows profiled",
                    run.lens.label(),
                    context.rows_profiled
                ),
                kit,
            )
            .wrap(),
        );
    if exploration.viewing_guided_history()
        || exploration.bookmark_live.is_some()
        || exploration.read_error.is_some()
    {
        return body.child(
            quiet(
                "Saved view only. Return to the current run and refresh its status to review next checks.",
                kit,
            ).role("status").wrap()
        );
    }
    let lenses: Vec<_> = lessons::follow_up_lenses(snapshot).collect();
    let cues: Vec<_> = lenses
        .iter()
        .map(|&lens| {
            let temporal = matches!(lens, Lens::Pulse | Lens::ChangeInvestigation);
            let relationship = matches!(lens, Lens::Nexus | Lens::Resolve | Lens::EntityLinkReview);
            let support = context
                .observed_fields
                .iter()
                .filter(|f| {
                    if temporal {
                        f.temporal > 0
                    } else if relationship {
                        f.distinct_at_least > 1
                    } else {
                        f.missing < context.rows_profiled
                    }
                })
                .count();
            Cue {
                key: lens.id().to_owned(),
                support: u32::try_from(support).unwrap_or(u32::MAX),
                cost: 1,
                attempted: false,
                relationship,
                temporal,
            }
        })
        .collect();
    // Compare up to three alternatives for one manual continuation. This
    // display limit grants no job budget or authority to execute a plan.
    let order = adaptive::rank(Domain::Workstation, &cues, 3);
    let Some(&first) = order.first() else {
        return body.child(
            quiet("No eligible next check with recorded support.", kit)
                .role("status")
                .wrap(),
        );
    };
    let view = &exploration.studio;
    let choice = order
        .iter()
        .copied()
        .find(|&i| Some(lenses[i]) == view.frontier_choice)
        .unwrap_or(first);
    let mut actions = rune::col()
        .min_w(0.0)
        .gap(4.0)
        .role("group")
        .label("Proposed checks");
    for (position, &i) in order.iter().enumerate() {
        let lens = lenses[i];
        actions = actions.child(
            finding_button(
                ActionButton::new(format!("{}   {}", position + 1, lens.label()))
                    .key(format!("analysis-frontier-{}", lens.id()))
                    .finish(if choice == i {
                        MetalFinish::GoldCta
                    } else {
                        MetalFinish::ObsidianPill
                    }),
                move |state, _| {
                    if let Some(e) = &mut state.analysis.exploration {
                        e.studio.frontier_choice = Some(lens);
                    }
                },
                true,
                preferences,
                kit,
            )
            .checked(choice == i),
        );
    }
    let picked = &cues[choice];
    let lens = lenses[choice];
    let cue = if picked.temporal {
        "fields with time values"
    } else if picked.relationship {
        "fields with multiple values"
    } else {
        "populated fields"
    };
    let mut detail = rune::col()
        .gap(5.0)
        .min_w(0.0)
        .child(line(super::super::guide::lens_scope(lens), kit).wrap())
        .child(
            quiet(
                format!("{} {cue} · 1 lens job · Outcome unknown", picked.support),
                kit,
            )
            .wrap(),
        )
        .child(
            quiet(
                format!(
                    "Automatic jobs remaining · {}",
                    exploration.automatic_remaining
                ),
                kit,
            )
            .wrap(),
        );
    if exploration.automatic_remaining > 0 {
        detail = detail.child(
            ActionButton::new("Stop exploration")
                .key("analysis-frontier-stop")
                .on_press(State::stop_automatic_analysis_exploration)
                .build(kit, preferences, None),
        );
    } else if can_choose_next_lens(state, exploration)
        && state.analysis_exploration_lens_choice_supported()
    {
        detail = detail.child(
            ActionButton::new("Review next check")
                .key(REVIEW)
                .disabled(
                    exploration.reading() || exploration.changing() || exploration.retrying_start(),
                )
                .on_press_tx(move |state: &mut State, tx| {
                    if let Some(e) = &mut state.analysis.exploration {
                        e.studio.frontier_choice = Some(lens);
                        e.studio.return_to_roadmap = false;
                        e.studio.reviewing_frontier = true;
                        e.studio.lesson = StudioLesson::NextLens;
                        focus_control(tx, &lessons::lens_key(lens));
                    }
                })
                .build(kit, preferences, None),
        );
    } else {
        detail = detail.child(quiet("This session cannot choose a follow-up lens.", kit).wrap());
    }
    let panels = if width >= 690.0 {
        rune::row()
            .w_full()
            .gap(10.0)
            .items_start()
            .child(actions.w(0.0).grow(1.8))
            .child(detail.w(0.0).grow(1.0))
    } else {
        rune::col().w_full().gap(6.0).child(actions).child(detail)
    };
    body = body.child(panels).child(
        quiet(
            "Rule-based ranking · Reviewing a proposal starts no job.",
            kit,
        )
        .wrap(),
    );
    if adaptive::shadow_available() {
        body = body.child(
            ActionButton::new("Compare experimental scores")
                .key("analysis-frontier-shadow")
                .on_press(|state: &mut State| {
                    if let Some(e) = &mut state.analysis.exploration {
                        e.studio.frontier_shadow = !e.studio.frontier_shadow;
                    }
                })
                .build(kit, preferences, None)
                .checked(view.frontier_shadow),
        );
        if view.frontier_shadow {
            body = body.child(quiet(adaptive::workstation_shadow(snapshot), kit).wrap_anywhere());
        }
    }
    body
}
