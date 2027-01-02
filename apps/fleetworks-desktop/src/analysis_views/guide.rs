//! Session-local reading steps over an accepted dataset profile.
use fleetworks_contracts::analysis::DatasetProfile;
use fleetworks_contracts::analysis::Lens;
use fleetworks_contracts::analysis::ProductStatus;
use rune::El;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::app::State;
use crate::icons;
use crate::material::MetalFinish;
use crate::theme;
use crate::ui_components::ActionButton;
use crate::views::count_label;
use crate::views::heading;
use crate::views::line;
use crate::views::quiet;
use crate::visual_primitives::{self, Segment};

use super::counts::grouped_count;

fn coverage(key: &str, label: &str, observed: u64, remaining: u64, kit: &Kit) -> El {
    visual_primitives::proportional_bar(
        key,
        label,
        &[
            Segment {
                key: "observed",
                label: "observed",
                count: observed,
                color: theme::hex(visual_primitives::CYAN),
                activate: None,
            },
            Segment {
                key: "remaining",
                label: "remaining",
                count: remaining,
                color: theme::hex(visual_primitives::GOLD),
                activate: None,
            },
        ],
        kit,
    )
}

fn source(
    profile: &DatasetProfile,
    compact: bool,
    in_patterns: bool,
    state_preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let rows = profile.rows_profiled;
    let mut body = rune::col().w_full().gap(10.0);
    if rows == 0 {
        return body.child(
            quiet(
                "No rows were examined. Check the source before drawing conclusions.",
                kit,
            )
            .wrap(),
        );
    }
    if !in_patterns && !profile.columns.is_empty() {
        let per_row = if compact { 1 } else { 2 };
        let mut cards = rune::col().key("analysis-guide-fields").w_full().gap(8.0);
        for (row, fields) in profile.columns[..profile.columns.len().min(4)]
            .chunks(per_row)
            .enumerate()
        {
            let mut tiles = rune::row().w_full().gap(10.0);
            for (offset, field) in fields.iter().enumerate() {
                let index = row * per_row + offset;
                let column = rune::col()
                    .key(format!("analysis-guide-field-preview-{index}"))
                    .grow(1.0)
                    .min_w(0.0)
                    .padding(8.0)
                    .gap(3.0)
                    .radius(8.0)
                    .fill(kit.c.layer_01);
                let mut title = rune::row().w_full().gap(6.0).center_y().child(
                    ActionButton::new(field.name.clone())
                        .key(format!("analysis-guide-column-{index}"))
                        .finish(MetalFinish::Gunmetal)
                        .truncate_label()
                        .on_press(move |state: &mut State| {
                            state.analysis.guide_field = index;
                            state.analysis.guide_step = 1;
                            state.reveal_control("analysis-guide-next");
                        })
                        .build(kit, state_preferences, None)
                        .grow(1.0),
                );
                let column = if let Some(present) = rows.checked_sub(field.missing) {
                    let share = (u128::from(present) * 100) / u128::from(rows);
                    let percent = if share == 0 && present != 0 {
                        "<1%".to_owned()
                    } else {
                        format!("{share}%")
                    };
                    title = title
                        .child(heading(percent, kit).color(theme::hex(visual_primitives::CYAN)));
                    column
                        .child(title)
                        .child(
                            coverage(
                                &format!("analysis-guide-share-{index}"),
                                &field.name,
                                present,
                                field.missing,
                                kit,
                            )
                            .h(8.0),
                        )
                        .child(
                            quiet(
                                if field.missing == 0 {
                                    format!("{} present", grouped_count(present))
                                } else {
                                    format!(
                                        "{} present · {} missing",
                                        grouped_count(present),
                                        grouped_count(field.missing),
                                    )
                                },
                                kit,
                            )
                            .wrap(),
                        )
                } else {
                    column
                        .child(title)
                        .child(quiet("Coverage unavailable", kit).wrap())
                };
                tiles = tiles.child(column);
            }
            if fields.len() < per_row {
                tiles = tiles.child(rune::el().grow(1.0));
            }
            cards = cards.child(tiles);
        }
        body = body
            .child(line("Choose a field to inspect its values and gaps.", kit).wrap())
            .child(cards);
    }
    if let Some(total) = profile.total_rows.filter(|total| *total >= rows) {
        body = body.child(
            quiet(
                format!(
                    "{} of {} rows examined · {} outside this profile",
                    grouped_count(rows),
                    grouped_count(total),
                    grouped_count(total - rows)
                ),
                kit,
            )
            .key("analysis-guide-coverage")
            .wrap(),
        );
    } else {
        body = body.child(
            quiet(
                format!(
                    "{} examined. Full coverage is unknown.",
                    count_label(rows, "row")
                ),
                kit,
            )
            .wrap(),
        );
    }
    body
}

pub(super) fn lens_scope(lens: Lens) -> &'static str {
    match lens {
        Lens::Spectrum => "Count common values and see how they vary across fields.",
        Lens::Sentinel => "Check gaps, repeats and unusual combinations of values.",
        Lens::Resolve => "Review shared values and possible links between records.",
        Lens::Nexus => "Trace direct links and paths between connected records.",
        Lens::Ensemble => "Compare a measure across values of a grouping field.",
        Lens::Pulse => "Track changes and forecast one step when the series supports it.",
        Lens::Oracle => "Test predictions against known values of the target field.",
        Lens::ChangeInvestigation => {
            "Compare two periods and see how each group contributed to the change."
        }
        Lens::EntityLinkReview => "Inspect the shared attributes behind each proposed record link.",
        Lens::ModelReadiness => {
            "Check the target, training split and baseline before fitting a model."
        }
        _ => "Review the evidence available for the selected fields.",
    }
}

fn question(lens: Lens) -> &'static str {
    match lens {
        Lens::Spectrum => "Which values are common in each field?",
        Lens::Sentinel => "Where are values missing or repeated?",
        Lens::Pulse => "What patterns appear when the records are put in order?",
        Lens::ChangeInvestigation => "Which groups contributed to a change over time?",
        Lens::Ensemble => "How do the groups compare?",
        Lens::Nexus => "Which records have documented connections?",
        Lens::Resolve | Lens::EntityLinkReview => {
            "Which records share attributes that deserve a closer look?"
        }
        Lens::Oracle | Lens::ModelReadiness => "Can these records support a fair prediction test?",
        _ => "What evidence can this analysis provide?",
    }
}

pub(super) fn view(
    state: &State,
    profile: &DatasetProfile,
    compact: bool,
    in_patterns: bool,
    status: El,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let rows = profile.rows_profiled;
    let count = profile.columns.len();
    const CHOICES_PER_SLIDE: usize = 3;
    let mut choices = profile
        .products
        .iter()
        .filter(|p| {
            matches!(
                p.status,
                ProductStatus::Recommended | ProductStatus::Available
            )
        })
        .collect::<Vec<_>>();
    choices.sort_by_key(|p| p.status != ProductStatus::Recommended);
    let mut titles = vec![if in_patterns {
        "Profile coverage"
    } else {
        "Which fields have values?"
    }];
    if rows != 0 && count != 0 {
        titles.push("How complete is this field?");
        titles.resize(
            2 + choices.len().div_ceil(CHOICES_PER_SLIDE).max(1),
            "What can we ask next?",
        );
    }
    let last = titles.len() - 1;
    let step = state.analysis.guide_step.min(last);
    let Some(chapter) = crate::presentation::Chapter::at(&titles, step) else {
        return rune::col();
    };
    let progress =
        crate::presentation::dots(step, chapter.count, kit).key("analysis-guide-progress");
    let mut card = rune::col().min_w(0.0).w_full().gap(10.0);
    let mut controls = rune::row().w_full().center_y().gap(8.0).flex_wrap();
    if let Some(previous) = chapter.previous() {
        controls = controls.child(
            ActionButton::new("Back")
                .key("analysis-guide-back")
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(move |state: &mut State, tx| {
                    state.analysis.guide_step = previous;
                    if previous == 0 {
                        if let Some(opener) = state.analysis.field_opener.take() {
                            tx.focus(opener, tx.focus_visible());
                            tx.scroll_into_view(opener);
                            return;
                        }
                    }
                    state.reveal_control(if previous >= 2 {
                        "analysis-guide-more"
                    } else {
                        "analysis-guide-next"
                    });
                })
                .build(kit, preferences, None),
        );
    }
    if step == 0 {
        card = card.child(source(profile, compact, in_patterns, preferences, kit));
    } else if step == 1 {
        let index = state.analysis.guide_field.min(count - 1);
        let field = &profile.columns[index];
        card = card.child(
            line(
                format!("{}  ·  Field {} of {count}", field.name, index + 1),
                kit,
            )
            .wrap_anywhere(),
        );
        if let Some(present) = rows.checked_sub(field.missing) {
            card = card
                .child(
                    rune::row()
                        .w_full()
                        .center_y()
                        .flex_wrap()
                        .gap(8.0)
                        .child(
                            heading(format!("{present} present"), kit)
                                .color(theme::hex(visual_primitives::CYAN))
                                .grow(1.0),
                        )
                        .child(
                            heading(format!("{} missing", field.missing), kit)
                                .color(theme::hex(visual_primitives::GOLD)),
                        ),
                )
                .child(
                    coverage(
                        "analysis-guide-present",
                        &field.name,
                        present,
                        field.missing,
                        kit,
                    )
                    .h(26.0),
                )
                .child(
                    quiet(
                        format!("At least {} distinct values", field.distinct_at_least),
                        kit,
                    )
                    .wrap(),
                );
            let cue = if present == 0 {
                "This field has no values in the examined rows."
            } else if field.missing > 0 {
                "A comparison using this field may leave out records with missing values."
            } else if field.temporal == present {
                "These values can be ordered by date."
            } else if field.numeric == present {
                "All values are numeric. Check that averaging them makes sense."
            } else {
                "Every examined row has a value."
            };
            card = card.child(line(cue, kit).wrap());
        } else {
            card = card.child(quiet("The missing count exceeds the number of examined rows. Coverage is unavailable.", kit).wrap());
        }
        if count > 1 {
            controls = controls.child(
                ActionButton::new("Another field")
                    .key("analysis-guide-field")
                    .finish(MetalFinish::Gunmetal)
                    .on_press(move |state: &mut State| {
                        state.analysis.guide_field = (index + 1) % count
                    })
                    .build(kit, preferences, None),
            );
        }
    } else {
        let mut shown = false;
        for product in choices
            .into_iter()
            .skip((step - 2) * CHOICES_PER_SLIDE)
            .take(CHOICES_PER_SLIDE)
        {
            let lens = product.lens;
            let (icon, _, scope) = super::identity(lens);
            let resume = state.analysis.current_run(lens).is_some();
            card = card.child(
                rune::row()
                    .w_full()
                    .min_w(0.0)
                    .center_y()
                    .gap(10.0)
                    .child(super::avatar(icon, kit))
                    .child(
                        rune::col()
                            .min_w(0.0)
                            .grow(1.0)
                            .gap(3.0)
                            .child(line(question(lens), kit).wrap())
                            .child(
                                quiet(format!("{} · {scope}", lens.label()), kit)
                                    .key(format!("analysis-guide-scope-{}", lens.id()))
                                    .wrap(),
                            ),
                    )
                    .child(
                        ActionButton::new("Review")
                            .key(format!("analysis-guide-review-{}", lens.id()))
                            .icon(&icons::CHEVRON_RIGHT)
                            .on_press_tx(move |state: &mut State, tx| {
                                state.open_analysis_product(lens, !resume, tx)
                            })
                            .build(kit, preferences, None)
                            .label(format!("Review {}", product.title)),
                    ),
            );
            shown = true;
        }
        if !shown {
            card =
                card.child(line("Open Columns below to review the available fields.", kit).wrap());
        }
    }
    if step == 0 && last > 0 {
        controls = controls.child(
            ActionButton::new("Skip to question")
                .key("analysis-guide-skip")
                .finish(MetalFinish::Gunmetal)
                .on_press(move |state: &mut State| {
                    state.analysis.guide_step = 2;
                    state.reveal_control("analysis-guide-back");
                })
                .build(kit, preferences, None),
        );
    }
    controls = controls
        .child(rune::el().grow(1.0))
        .child(progress)
        .child(rune::el().grow(1.0));
    if let Some(next) = chapter.next() {
        controls = controls.child(
            ActionButton::new(if step >= 2 { "More lenses" } else { "Next" })
                .key(if step >= 2 {
                    "analysis-guide-more"
                } else {
                    "analysis-guide-next"
                })
                .icon(&icons::CHEVRON_RIGHT)
                .finish(MetalFinish::GoldCta)
                .on_press(move |state: &mut State| {
                    if in_patterns && next == 1 {
                        if let Some(index) = super::field_patterns::selected_field(state) {
                            state.analysis.guide_field = index;
                        }
                    }
                    state.analysis.guide_step = next;
                    state.reveal_control(if next >= 2 {
                        "analysis-guide-back"
                    } else {
                        "analysis-guide-next"
                    });
                })
                .build(kit, preferences, None),
        );
    }
    super::panel(
        rune::col()
            .key("analysis-guide")
            .w_full()
            .min_w(0.0)
            .gap(16.0)
            .padding(8.0)
            .child(status)
            .child(crate::presentation::lesson_heading(*chapter.selected, kit))
            .child(card)
            .children((last > 0).then_some(controls)),
        preferences,
    )
}

/// Show the completed profile's options before the first run. Once the run
/// exists its own context determines which continuations are available.
pub(super) fn lens_overview(
    state: &State,
    exploration: &crate::analysis::exploration::Exploration,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    use crate::app::Load;
    use fleetworks_contracts::analysis::RunStatus;
    let mut overview = rune::col()
        .key("analysis-lens-overview")
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .child(
            heading("Which lenses fit this revision?", kit)
                .role("heading")
                .wrap(),
        );
    let mut lenses = Vec::new();
    if let (Load::Ready(dataset), Load::Ready(profile)) =
        (&state.analysis.profile, &state.analysis.workspace)
    {
        if dataset.key == exploration.scope.dataset
            && dataset.revision == exploration.scope.revision
            && profile.status == RunStatus::Completed
        {
            for product in &profile.products {
                if matches!(
                    product.status,
                    ProductStatus::Recommended | ProductStatus::Available
                ) && !lenses.contains(&product.lens)
                {
                    lenses.push(product.lens);
                }
            }
        }
    }
    let note = if lenses.is_empty() {
        "The first run checks the fields and shows which lenses can follow."
    } else {
        "These lenses fit the profile. Start with one run, review its evidence, then choose the next lens."
    };
    overview = overview.child(quiet(note, kit).wrap());
    for lens in lenses {
        overview = overview.child(
            rune::row()
                .key(format!("analysis-overview-{}", lens.id()))
                .w_full()
                .min_w(0.0)
                .gap(10.0)
                .center_y()
                .child(super::avatar(super::identity(lens).0, kit))
                .child(
                    rune::col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(line(lens.label(), kit).wrap())
                        .child(quiet(lens_scope(lens), kit).wrap()),
                ),
        );
    }
    crate::material::lesson_panel(overview.padding(12.0), preferences)
}
