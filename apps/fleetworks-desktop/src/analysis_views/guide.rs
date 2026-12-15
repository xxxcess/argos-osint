//! Session-local reading steps over an accepted dataset profile.
use fleetworks_contracts::analysis::DatasetKey;
use fleetworks_contracts::analysis::DatasetProfile;
use fleetworks_contracts::analysis::DatasetRef;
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
    dataset: &DatasetRef,
    profile: &DatasetProfile,
    state_preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let meaning = match &dataset.key {
        DatasetKey::Actors => {
            "These records describe the actor catalog. A shared name alone cannot establish identity."
        }
        DatasetKey::Bbk { .. } => {
            "These records come from BBK play. Multiple records can belong to the same game."
        }
        _ => {
            "Each row is one record. Several records may describe the same person, object or event."
        }
    };
    let rows = profile.rows_profiled;
    let mut body = rune::col()
        .w_full()
        .gap(7.0)
        .child(line(meaning, kit).wrap());
    if rows == 0 {
        return body.child(
            quiet(
                "No rows were examined. Check the source before drawing conclusions.",
                kit,
            )
            .wrap(),
        );
    }
    if !profile.columns.is_empty() {
        let mut strip = rune::row()
            .key("analysis-guide-fields")
            .w_full()
            .flex_wrap()
            .gap(8.0);
        for (index, field) in profile.columns.iter().take(4).enumerate() {
            let mut column = rune::col()
                .key(format!("analysis-guide-field-preview-{index}"))
                .w(132.0)
                .grow(1.0)
                .min_w(0.0)
                .gap(5.0)
                .child(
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
                        .w_full(),
                );
            if let Some(present) = rows.checked_sub(field.missing) {
                column = column
                    .child(
                        coverage(
                            &format!("analysis-guide-share-{index}"),
                            &field.name,
                            present,
                            field.missing,
                            kit,
                        )
                        .h(5.0),
                    )
                    .child(quiet(format!("{present} of {rows} present"), kit).wrap());
            } else {
                column = column.child(quiet("Coverage unavailable", kit).wrap());
            }
            strip = strip.child(column);
        }
        body = body
            .child(quiet("Choose a field to inspect its values and gaps.", kit).wrap())
            .child(strip);
    }
    if let Some(total) = profile.total_rows.filter(|total| *total >= rows) {
        body = body.child(
            quiet(
                format!(
                    "{rows} of {total} rows examined  ·  {} outside this profile",
                    total - rows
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
    dataset: &DatasetRef,
    profile: &DatasetProfile,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let rows = profile.rows_profiled;
    let count = profile.columns.len();
    let last = if rows == 0 || count == 0 { 0 } else { 2 };
    let step = state.analysis.guide_step.min(last);
    let titles = [
        "What does a row represent?",
        "How complete is this field?",
        "What can we ask next?",
    ];
    let Some(chapter) = crate::presentation::Chapter::at(&titles[..=last], step) else {
        return rune::col();
    };
    let mut progress = rune::row()
        .key("analysis-guide-progress")
        .center_y()
        .gap(5.0)
        .child(
            rune::text(format!("DATASET GUIDE   /   {}", chapter.progress()))
                .font(kit.ty.small_medium)
                .color(theme::hex(visual_primitives::CYAN))
                .role("status")
                .wrap(),
        );
    for index in 0..chapter.count {
        let color = match index.cmp(&step) {
            std::cmp::Ordering::Less => theme::hex(visual_primitives::CYAN),
            std::cmp::Ordering::Equal => theme::hex(visual_primitives::GOLD),
            std::cmp::Ordering::Greater => kit.c.layer_02,
        };
        progress = progress.child(
            rune::el()
                .size(24.0, 4.0)
                .radius(2.0)
                .fill(color)
                .a11y_hidden(),
        );
    }
    let title = rune::col()
        .min_w(230.0)
        .grow(1.0)
        .gap(6.0)
        .child(progress)
        .child(
            rune::text(*chapter.selected)
                .font(rune::TextStyle {
                    size: 20.0,
                    line_height: 25.0,
                    ..kit.ty.body_medium
                })
                .color(kit.c.text_base)
                .role("heading")
                .wrap(),
        );
    let mut card = rune::col().min_w(0.0).w_full().gap(10.0);
    let mut controls = rune::row().center_y().gap(7.0).flex_wrap();
    if let Some(previous) = chapter.previous() {
        controls = controls.child(
            ActionButton::new("Back")
                .key("analysis-guide-back")
                .finish(MetalFinish::Gunmetal)
                .on_press(move |state: &mut State| {
                    state.analysis.guide_step = previous;
                    state.reveal_control("analysis-guide-next");
                })
                .build(kit, preferences, None),
        );
    }
    if step == 0 {
        card = card.child(source(dataset, profile, preferences, kit));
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
                .child(coverage(
                    "analysis-guide-present",
                    &field.name,
                    present,
                    field.missing,
                    kit,
                ))
                .child(
                    quiet(
                        format!(
                            "{present} present · {} missing · at least {} distinct values",
                            field.missing, field.distinct_at_least
                        ),
                        kit,
                    )
                    .wrap(),
                );
            let cue = if present == 0 {
                "This field has no values in the examined rows."
            } else if field.missing > 0 {
                "A comparison using this field may leave out records with missing values."
            } else if field.temporal == present {
                "These values look like dates. Check which event the date refers to before ordering records."
            } else if field.numeric == present {
                "These values look numeric. Check whether they are measurements or identifiers before averaging."
            } else {
                "A value appears in every examined row. Check its meaning before grouping records."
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
    } else if let Some(product) = profile
        .products
        .iter()
        .find(|product| product.status == ProductStatus::Recommended)
    {
        card = card
            .child(
                heading(question(product.lens), kit)
                    .color(theme::hex(visual_primitives::GOLD))
                    .wrap(),
            )
            .child(
                quiet(
                    format!(
                        "{} · {}",
                        product.title,
                        super::counts::reason(&product.reason)
                    ),
                    kit,
                )
                .wrap(),
            )
            .child(
                quiet(
                    "This is a suggested analysis. Review the fields before starting it.",
                    kit,
                )
                .wrap(),
            );
    } else {
        card = card.child(line("No analysis was recommended. Open Columns below to review which fields could answer your question.",kit).wrap());
    }
    if let Some(next) = chapter.next() {
        controls = controls.child(
            ActionButton::new(if step == 0 {
                "Explore a field"
            } else {
                "See next question"
            })
            .key("analysis-guide-next")
            .icon(&icons::CHEVRON_RIGHT)
            .finish(MetalFinish::GoldCta)
            .on_press(move |state: &mut State| {
                state.analysis.guide_step = next;
                state.reveal_control(if next == last {
                    "analysis-guide-back"
                } else {
                    "analysis-guide-next"
                });
            })
            .build(kit, preferences, None),
        );
        if step == 0 {
            controls = controls.child(
                ActionButton::new("Skip to question")
                    .key("analysis-guide-skip")
                    .finish(MetalFinish::Gunmetal)
                    .on_press(move |state: &mut State| {
                        state.analysis.guide_step = last;
                        state.reveal_control("analysis-guide-back");
                    })
                    .build(kit, preferences, None),
            );
        }
    }
    let header = rune::row()
        .w_full()
        .center_y()
        .flex_wrap()
        .gap(8.0)
        .child(title)
        .children((last > 0).then_some(controls));
    super::panel(
        rune::col()
            .key("analysis-guide")
            .w_full()
            .min_w(0.0)
            .gap(10.0)
            .child(header)
            .child(card),
        preferences,
    )
}
