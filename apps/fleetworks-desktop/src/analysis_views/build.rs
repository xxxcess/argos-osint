//! Confirmation and per-action status for dataset products.

use fleetworks_contracts::analysis::DatasetRef;
use fleetworks_contracts::analysis::Lens;
use fleetworks_workstation::native::ProductBuildAction;
use rune::Cx;
use rune::El;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::analysis::product_build::action_key;
use crate::analysis::product_build::coverage_text;
use crate::analysis::product_build::BuildStatus;
use crate::analysis::product_build::ProductBuildDraft;
use crate::analysis::FieldRole;
use crate::app::Load;
use crate::app::State;
use crate::icons;
use crate::material::MetalFinish;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::views::count_label;
use crate::views::heading;
use crate::views::quiet;

pub(super) fn recommendation(
    state: &State,
    combined: Option<Lens>,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let builds = &state.analysis.builds;
    let action = ProductBuildAction::Recommended;
    let attempt = builds.attempt(state.analysis.scope.as_ref(), action);
    let base = rune::col()
        .key("analysis-recommendation")
        .role("listitem")
        .w_full()
        .min_w(0.0)
        .gap(6.0);
    if !state.analysis.profile_completed() {
        return super::panel(
            base.child(quiet("Preparing recommendation…", kit).role("status")),
            preferences,
        );
    }
    if !state.product_build_supported() {
        return super::panel(
            base.child(
                quiet(
                    "Recommended builds require an updated Embedded backend.",
                    kit,
                )
                .wrap(),
            ),
            preferences,
        );
    }
    if let Some(error) = &builds.history_error {
        return super::panel(
            base.child(super::status_retry(
                "analysis-build-history-error",
                error,
                "Retry build history",
                State::retry_product_history,
                preferences,
                kit,
            )),
            preferences,
        );
    }
    let (title, detail, lens) = if let Some(attempt) = attempt {
        let lens = attempt.saved.config.lens;
        let title = state
            .analysis
            .product(lens)
            .map_or_else(|| lens.label().to_owned(), |product| product.title.clone());
        let detail = selected_summary(&attempt.saved.config.scope, lens);
        (title, detail, lens)
    } else {
        match &builds.recommendation {
            Load::Ready(Some(plan)) => (
                plan.title.clone(),
                format!(
                    "{} · {}",
                    super::counts::reason(&plan.reason),
                    coverage_text(plan)
                ),
                plan.config.lens,
            ),
            Load::Ready(None) => {
                return super::panel(base.child(quiet("The profile could not recommend a supported product. You can still choose a lens below.", kit).wrap()), preferences);
            }
            Load::Failed(error) => {
                return super::panel(
                    base.child(super::status_retry(
                        "analysis-recommendation-error",
                        error,
                        "Retry recommendation",
                        State::retry_product_recommendation,
                        preferences,
                        kit,
                    )),
                    preferences,
                );
            }
            _ => {
                return super::panel(
                    base.child(quiet("Preparing recommendation…", kit).role("status")),
                    preferences,
                )
            }
        }
    };
    let mut card = base.child(
        rune::row()
            .gap(8.0)
            .center_y()
            .flex_wrap()
            .w_full()
            .min_w(0.0)
            .child(super::avatar(super::identity(lens).0, kit))
            .child(
                rune::col()
                    .min_w(0.0)
                    .grow(1.0)
                    .gap(3.0)
                    .child(
                        heading(format!("Recommended product — {title}"), kit)
                            .role("heading")
                            .wrap(),
                    )
                    .child(quiet(detail, kit).wrap()),
            )
            .child(button(
                state,
                action,
                "Build recommended product".to_owned(),
                preferences,
                kit,
            )),
    );
    if let Some(target) = combined {
        card = rune::col()
            .key(format!("analysis-product-{}", target.id()))
            .min_w(0.0)
            .w_full()
            .child(
                card.child(
                    ActionButton::new("Open analysis setup")
                        .key(format!("analysis-product-{}-open", target.id()))
                        .finish(MetalFinish::Gunmetal)
                        .on_press_tx(move |state: &mut State, tx| {
                            state.open_analysis_product(target, true, tx)
                        })
                        .build(kit, preferences, None),
                ),
            );
    }
    super::panel(card, preferences)
}

pub(super) fn button(
    state: &State,
    action: ProductBuildAction,
    initial_label: String,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let attempt = state
        .analysis
        .builds
        .attempt(state.analysis.scope.as_ref(), action);
    let (label, detail, disabled, tone, glyph) = match attempt.map(|attempt| &attempt.status) {
        Some(BuildStatus::Submitting) => (
            "Pending · Submitting…".to_owned(),
            None,
            true,
            StatusTone::Accent,
            &icons::BOLT,
        ),
        Some(BuildStatus::Checking) => (
            "Pending · Checking status…".to_owned(),
            None,
            attempt
                .is_none_or(|attempt| attempt.status_error.is_none() && attempt.job_id().is_none()),
            StatusTone::Accent,
            &icons::BOLT,
        ),
        Some(BuildStatus::Queued(phase)) => (
            format!("Pending · {phase}"),
            None,
            attempt.is_none_or(|attempt| attempt.job_id().is_none()),
            StatusTone::Neutral,
            &icons::STOPWATCH,
        ),
        Some(BuildStatus::Running(label)) => {
            (label.clone(), None, false, StatusTone::Accent, &icons::BOLT)
        }
        Some(BuildStatus::Finalizing) => (
            "Finalizing…".to_owned(),
            None,
            false,
            StatusTone::Accent,
            &icons::BOLT,
        ),
        Some(BuildStatus::Ready { coverage, .. }) => (
            "Ready · View product".to_owned(),
            Some(coverage.as_str()),
            false,
            StatusTone::Ok,
            &icons::CHECK,
        ),
        Some(BuildStatus::Failed(detail)) => (
            "Error · Review and retry".to_owned(),
            Some(detail.as_str()),
            !state.analysis_can_run(),
            StatusTone::Err,
            &icons::ALERT,
        ),
        Some(BuildStatus::Cancelled) => (
            "Cancelled · Configure".to_owned(),
            None,
            !state.analysis_can_run(),
            StatusTone::Neutral,
            &icons::CHEVRON_RIGHT,
        ),
        None => (
            initial_label,
            None,
            !state.analysis_can_run() || !state.analysis.builds.history_ready(),
            StatusTone::Accent,
            &icons::OBSERVE,
        ),
    };
    let key = action_key(action);
    let status_error = attempt.and_then(|attempt| attempt.status_error.as_deref());
    let mut control = rune::col().gap(4.0).min_w(0.0).max_w(285.0).child(
        ActionButton::new(label)
            .key(key.clone())
            .icon(glyph)
            .finish(if attempt.is_none() {
                MetalFinish::GoldCta
            } else {
                MetalFinish::Gunmetal
            })
            .disabled(disabled)
            .on_press_tx(move |state: &mut State, tx| state.activate_product_build(action, tx))
            .build(kit, preferences, None),
    );
    if let Some(detail) = detail {
        control = control.child(
            quiet(detail, kit)
                .key(format!("{key}-detail"))
                .color(tone.fg())
                .wrap(),
        );
    }
    if let Some(error) = status_error {
        control = control.child(
            quiet(format!("Status unavailable · {error}"), kit)
                .key(format!("{key}-status-error"))
                .role("status")
                .wrap(),
        );
    }
    control
}

fn selected_summary(scope: &fleetworks_contracts::analysis::AnalysisScope, lens: Lens) -> String {
    let roles = roles_for(lens)
        .iter()
        .filter_map(|&role| {
            selection(scope, role).map(|selected| format!("{}: {selected}", role_label(lens, role)))
        })
        .collect::<Vec<_>>();
    if roles.is_empty() {
        field_summary(scope.fields.len())
    } else {
        roles.join(" · ")
    }
}

fn roles_for(lens: Lens) -> &'static [FieldRole] {
    use FieldRole::{Group, Order, Target};
    match lens {
        Lens::Pulse | Lens::ChangeInvestigation => &[Order, Target, Group],
        Lens::Ensemble => &[Group, Target],
        Lens::Nexus | Lens::EntityLinkReview => &[Group],
        Lens::Oracle | Lens::ModelReadiness => &[Target],
        _ => &[],
    }
}

fn role_label(lens: Lens, role: FieldRole) -> &'static str {
    match role {
        FieldRole::Order => "Time or order field",
        FieldRole::Group if matches!(lens, Lens::Nexus | Lens::EntityLinkReview) => {
            "Relationship field"
        }
        FieldRole::Group => "Group field",
        FieldRole::Target if lens.requires_target() => "Prediction target",
        FieldRole::Target => "Measure field",
    }
}

fn selection(
    scope: &fleetworks_contracts::analysis::AnalysisScope,
    role: FieldRole,
) -> Option<&str> {
    match role {
        FieldRole::Group => scope.group_field.as_deref(),
        FieldRole::Order => scope.order_field.as_deref(),
        FieldRole::Target => scope.target_field.as_deref(),
    }
}

fn field_summary(count: usize) -> String {
    if count == 0 {
        "All profile fields".to_owned()
    } else {
        count_label(count as u64, "selected field")
    }
}

pub(crate) fn dialog(
    state: &State,
    cx: &Cx<State>,
    preferences: ViewPreferences,
    kit: &Kit,
    layers: &mut Vec<El>,
) {
    if !state.product_build_supported() {
        return;
    }
    let (Some(draft), Load::Ready(dataset)) =
        (&state.analysis.builds.draft, &state.analysis.profile)
    else {
        return;
    };
    let title = match draft.action {
        ProductBuildAction::Recommended => "Build recommended product".to_owned(),
        _ => format!("Build {}", draft.title.to_lowercase()),
    };
    let viewport = cx.layout_size("app-shell").unwrap_or([640.0, 480.0]);
    let width = (viewport[0] - 36.0).clamp(260.0, 608.0);
    let body_height = (viewport[1] - 146.0).clamp(120.0, 514.0);
    let lens = draft.config.lens;
    let mut content = rune::col()
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .px(16.0)
        .py(12.0)
        .child(
            heading(&draft.title, kit)
                .key("product-build-title")
                .role("heading")
                .wrap(),
        )
        .child(
            quiet(
                format!(
                    "{} · Revision {}",
                    dataset.title, draft.config.scope.revision
                ),
                kit,
            )
            .wrap(),
        );
    if draft.customized {
        content = content.child(ui_components::status_pill(
            "Customized",
            None,
            StatusTone::Accent,
            kit,
        ));
    }
    match &draft.validation {
        Load::Ready(plan) => {
            content = content
                .child(quiet(super::counts::reason(&plan.reason), kit).wrap())
                .child(
                    quiet(coverage_text(plan), kit)
                        .key("product-build-coverage")
                        .w_full()
                        .px(8.0)
                        .py(5.0)
                        .radius(5.0)
                        .fill(kit.c.layer_02)
                        .wrap(),
                )
                .child(quiet(&plan.method, kit).key("product-build-method").wrap());
            for limitation in &plan.limitations {
                content = content.child(quiet(limitation, kit).wrap());
            }
            for alternative in &plan.alternatives {
                content = content.child(quiet(alternative, kit).wrap());
            }
        }
        Load::Failed(error) => {
            content = content.child(
                quiet(error, kit)
                    .key("product-build-validation-error")
                    .role("alert")
                    .color(StatusTone::Err.fg())
                    .wrap(),
            );
        }
        _ => content = content.child(quiet("Checking configuration…", kit).role("status").wrap()),
    }
    let roles = roles_for(lens);
    if roles.len() > 1 && viewport[0] >= 800.0 {
        let mut row = rune::row().w_full().min_w(0.0).gap(8.0);
        let control_width = (width - 32.0 - (roles.len() - 1) as f32 * 8.0) / roles.len() as f32;
        for &role in roles {
            row = row.child(role_control(draft, dataset, role, preferences, kit).w(control_width));
        }
        content = content.child(row);
    } else {
        for &role in roles {
            content = content.child(role_control(draft, dataset, role, preferences, kit));
        }
    }
    content = content.child(field_control(draft, dataset, preferences, kit));

    let invalid = !matches!(draft.validation, Load::Ready(_)) || !state.analysis_can_run();
    let footer = rune::row()
        .key("product-build-actions")
        .w_full()
        .gap(8.0)
        .flex_wrap()
        .center_y()
        .px(16.0)
        .py(9.0)
        .child(rune::spacer())
        .child(
            ActionButton::new("Cancel")
                .key("product-build-cancel")
                .on_press_tx(State::dismiss_product_build)
                .build(kit, preferences, None),
        )
        .child(
            ActionButton::new("Confirm and build")
                .key("product-build-confirm")
                .icon(&icons::CHECK)
                .finish(MetalFinish::GoldCta)
                .disabled(invalid)
                .on_press_tx(State::confirm_product_build)
                .build(kit, preferences, None),
        );
    let body = rune::col()
        .w_full()
        .min_w(0.0)
        .child(
            rune::col()
                .key("product-build-scroll")
                .w_full()
                .max_h(body_height)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .child(content),
        )
        .child(footer);
    layers.extend(ui_components::glass_dialog(
        "product-build",
        &title,
        width,
        body,
        false,
        State::dismiss_product_build,
        preferences,
        kit,
    ));
}

fn role_control(
    draft: &ProductBuildDraft,
    dataset: &DatasetRef,
    role: FieldRole,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let id = match role {
        FieldRole::Group => "group",
        FieldRole::Order => "order",
        FieldRole::Target => "measure",
    };
    let label = role_label(draft.config.lens, role);
    let selected = selection(&draft.config.scope, role);
    let mut control = rune::col()
        .gap(4.0)
        .w_full()
        .min_w(0.0)
        .child(quiet(label, kit).wrap())
        .child(
            ActionButton::new(selected.unwrap_or("Choose field"))
                .key(format!("product-build-role-{id}"))
                .icon(&icons::CHEVRON_RIGHT)
                .on_press(move |state: &mut State| {
                    if let Some(draft) = &mut state.analysis.builds.draft {
                        draft.choosing_role = (draft.choosing_role != Some(role)).then_some(role);
                    }
                })
                .build(kit, preferences, None),
        );
    if draft.choosing_role == Some(role) {
        let mut options = rune::col()
            .gap(3.0)
            .w_full()
            .min_w(0.0)
            .role("group")
            .label(label)
            .child(
                ActionButton::new("Clear field")
                    .key(format!("product-build-{id}-clear"))
                    .on_press(move |state: &mut State| state.edit_build_role(role, None))
                    .build(kit, preferences, None),
            );
        for (index, field) in dataset.fields.iter().cloned().enumerate() {
            options = options.child(
                ActionButton::new(field.clone())
                    .key(format!("product-build-{id}-option-{index}"))
                    .on_press(move |state: &mut State| {
                        state.edit_build_role(role, Some(field.clone()))
                    })
                    .build(kit, preferences, None),
            );
        }
        control = control.child(
            rune::col()
                .key(format!("product-build-{id}-choices"))
                .w_full()
                .max_h(154.0)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .child(options),
        );
    }
    control
}

fn field_control(
    draft: &ProductBuildDraft,
    dataset: &DatasetRef,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let chosen = &draft.config.scope.fields;
    let mut control = rune::col().w_full().min_w(0.0).gap(4.0).child(
        ActionButton::new(field_summary(chosen.len()))
            .key("product-build-fields")
            .icon(&icons::MODELS)
            .on_press(|state: &mut State| {
                if let Some(draft) = &mut state.analysis.builds.draft {
                    draft.field_list = !draft.field_list;
                    draft.choosing_role = None;
                }
            })
            .build(kit, preferences, None),
    );
    if !chosen.is_empty() {
        control = control.child(super::field_chips(chosen, kit));
    }
    if draft.field_list {
        let mut options = rune::col().w_full().min_w(0.0).gap(3.0).child(
            ActionButton::new("Use all profile fields")
                .key("product-build-fields-all")
                .on_press(|state: &mut State| state.edit_build_fields(None))
                .build(kit, preferences, None),
        );
        for (index, field) in dataset.fields.iter().cloned().enumerate() {
            let selected = chosen.is_empty() || chosen.contains(&field);
            options = options.child(ui_components::inline_toggle_row(
                format!("product-build-field-{index}"),
                selected,
                field.clone(),
                None,
                (chosen.len() == 1 || dataset.fields.len() == 1) && selected,
                kit,
                move |state: &mut State| state.edit_build_fields(Some(&field)),
            ));
        }
        control = control.child(
            rune::col()
                .key("product-build-field-list")
                .w_full()
                .max_h(154.0)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .child(options),
        );
    }
    control
}
