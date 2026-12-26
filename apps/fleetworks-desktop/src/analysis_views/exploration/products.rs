//! Product families over one fenced publication. Changing family never submits a job
//! or changes the finding that owns the chart, filters and evidence inspector.
use super::*;
use crate::analysis::exploration::ProductFamily;
use fleetworks_contracts::adaptive::{self, Cue, Domain};
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::visual_discovery::Family;

pub(super) const REVIEW: &str = "analysis-frontier-review";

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
    for (family, title, key) in [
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
    ] {
        let selected = view.product_family == Some(family);
        row = row.child(
            finding_button(
                ActionButton::new(title).key(key).finish(if selected {
                    MetalFinish::GoldCta
                } else {
                    MetalFinish::ObsidianPill
                }),
                move |state, tx| {
                    if let Some(e) = &mut state.analysis.exploration {
                        e.studio.product_family = (!selected).then_some(family);
                        focus_control(tx, key);
                    }
                },
                true,
                preferences,
                kit,
            )
            .checked(selected),
        );
    }
    row
}

#[allow(clippy::too_many_arguments)]
pub(super) fn view(
    product: ProductFamily,
    state: &State,
    exploration: &Exploration,
    snapshot: &AnalysisExploration,
    candidates: &[(usize, &Finding)],
    step: usize,
    sidebar: bool,
    width: f32,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let run = &snapshot.run;
    let mut body = rune::col().w_full().min_w(0.0).gap(6.0);
    if product == ProductFamily::Frontier {
        body = body.child(frontier(
            state,
            exploration,
            snapshot,
            width,
            preferences,
            kit,
        ));
    } else {
        let (title, empty) = match product {
            ProductFamily::Atlas => (
                "Relationship atlas",
                "No observed relationships in this publication.",
            ),
            ProductFamily::Pulse => (
                "Change & behavior",
                "No supported comparison or ordered series in this publication.",
            ),
            ProductFamily::Synthesis => (
                "Evidence brief",
                "No observed or verified views with sufficient support.",
            ),
            ProductFamily::Frontier => unreachable!(),
        };
        body = body.child(heading(title, kit).role("heading"));
        let selected = discovery::ranked(run, candidates, step, |family| match product {
            ProductFamily::Atlas => matches!(family, Family::Relationship | Family::Association),
            ProductFamily::Pulse => {
                matches!(family, Family::Time | Family::Comparison | Family::Sequence)
            }
            ProductFamily::Synthesis => true,
            ProductFamily::Frontier => false,
        });
        if selected.is_empty() {
            body = body.child(quiet(empty, kit).role("status").wrap());
        }
        let wide = width >= 780.0;
        let mut cards = if wide {
            rune::row().items_start()
        } else {
            rune::col()
        }
        .w_full()
        .min_w(0.0)
        .gap(8.0);
        for (position, family) in selected {
            let (index, finding) = candidates[position];
            let mut card = rune::col().gap(4.0).min_w(0.0).w_full().child(
                quiet(
                    format!(
                        "{} · {} · Finding {}",
                        discovery::label(family),
                        finding.verification.label(),
                        index + 1
                    ),
                    kit,
                )
                .wrap(),
            );
            if product == ProductFamily::Synthesis {
                card = card
                    .child(line(&finding.title, kit).wrap_anywhere())
                    .child(quiet(counts::detail(finding, run.lens), kit).wrap_anywhere())
                    .child(quiet(&finding.method, kit).wrap_anywhere())
                    .children(
                        finding
                            .limitations
                            .iter()
                            .map(|s| quiet(s, kit).wrap_anywhere()),
                    );
            }
            if position != step {
                card = card.child(
                    finding_button(
                        ActionButton::new(if product == ProductFamily::Synthesis {
                            "Inspect finding".to_owned()
                        } else {
                            finding.title.clone()
                        })
                        .key(format!("analysis-product-open-{index}"))
                        .truncate_label(),
                        select_step(Phase::Publish, position, sidebar),
                        true,
                        preferences,
                        kit,
                    )
                    .help(finding.title.clone()),
                );
            }
            if let Some(n) = finding.denominator {
                card = card.child(quiet(format!("Denominator · {n}"), kit).wrap());
            }
            if product == ProductFamily::Synthesis {
                card = super::super::panel(card, preferences);
            }
            cards = cards.child(if wide {
                card.w(0.0).grow(1.0).min_w(0.0)
            } else {
                card
            });
        }
        body = body.child(cards);
        if product == ProductFamily::Synthesis {
            body = body
                .child(
                    quiet(
                        format!(
                            "Revision {} · Job {} · {} rows profiled",
                            run.scope.revision, run.job_id, snapshot.context.rows_profiled
                        ),
                        kit,
                    )
                    .wrap_anywhere(),
                )
                .children(lessons::follow_up_lenses(snapshot).next().map(|lens| {
                    quiet(
                        format!("Next question · {}", super::super::guide::lens_scope(lens)),
                        kit,
                    )
                    .wrap()
                }));
        }
        body = body.child(quiet("Saved evidence · Rule-based selection", kit).wrap());
    }
    body.children((!candidates.is_empty()).then(|| section_name("Selected finding", kit)))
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
