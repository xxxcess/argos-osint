//! Guided actor CSV seeding on the Data page.

use fleetworks_contracts::readiness::DatasetKind;
use fleetworks_contracts::readiness::MaintenanceOperation;
use fleetworks_contracts::DatasetUpload;
use rune::Cx;
use rune::El;
use rune::ScrollSpec;
use rune::Transition;
use rune_kit::IconButton;
use rune_kit::IconButtonVariant;
use rune_kit::Kit;

use crate::accessibility::ViewPreferences;
use crate::app::Load;
use crate::app::Page;
use crate::app::State;
use crate::backend_views;
use crate::icons;
use crate::maintenance;
use crate::material;
use crate::material::GlassSurface;
use crate::material::MetalFinish;
use crate::theme;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::ui_components::ActionButton;
use crate::views::heading;
use crate::views::quiet;

pub(crate) const TRIGGER: &str = "actors-seed";
pub(crate) const CANCEL: &str = "maintenance-cancel";
const SEED: MaintenanceOperation = MaintenanceOperation::SeedActors;

pub(crate) fn view(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    preferences: ViewPreferences,
    layers: &mut Vec<El>,
) {
    if state.page != Page::Brain || !state.maintenance.actor_seed_wizard_open() {
        return;
    }
    let [width, height] = cx.layout_size("kit-root").unwrap_or([640.0, 480.0]);
    let submitted = state.maintenance.actor_seed_wizard_submitted();
    let validating = matches!(state.maintenance.upload, Load::Loading);
    let reviewed = matches!(state.maintenance.upload, Load::Ready(_));
    let blocked = reviewed.then(|| confirmation_blocked(state)).flatten();
    let content = if submitted {
        submission_status(state, kit, preferences)
    } else {
        match &state.maintenance.upload {
            Load::Ready(upload) => review(state, upload, blocked.as_deref(), kit, preferences),
            Load::Loading => ui_components::async_status_strip(
                "maintenance-upload-loading",
                "Validating actor CSV",
                if state.maintenance.github_downloading {
                    "Downloading the selected CSV from GitHub…"
                } else {
                    "Checking the CSV with the backend…"
                },
                true,
                StatusTone::Accent,
                preferences,
                kit,
            ),
            _ => sources(state, kit, preferences),
        }
    };
    let can_go_back = if submitted {
        matches!(state.maintenance.receipt, Load::Failed(_))
    } else {
        validating || reviewed
    };
    let footer = rune::row()
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(8.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::hex(theme::BORDER_SUBTLE))
        .children(can_go_back.then(|| {
            ActionButton::new("Back")
                .key("actor-seed-wizard-back")
                .icon(&icons::CHEVRON_LEFT)
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(State::back_to_actor_seed_source)
                .build(kit, preferences, None)
        }))
        .child(rune::spacer())
        .child(
            ActionButton::new(if submitted { "Close" } else { "Cancel" })
                .key(CANCEL)
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(State::dismiss_actor_seed_wizard)
                .build(kit, preferences, None),
        )
        .children((reviewed && !submitted).then(|| {
            ActionButton::new("Seed actors")
                .key("maintenance-confirm")
                .icon(&icons::SHIELD_CHECK)
                .finish(MetalFinish::FracturedConfirm)
                .disabled(blocked.is_some() || state.maintenance.busy())
                .on_press_tx(State::confirm_actor_seed_wizard)
                .build(kit, preferences, None)
        }));
    let panel = rune::col()
        .key("actor-seed-wizard-dialog")
        .instant_changes()
        .role("dialog")
        .label("Seed actors")
        .w_full()
        .max_w((width - 32.0).clamp(320.0, 520.0))
        .radius(12.0)
        .modal_tx(false, State::dismiss_actor_seed_wizard)
        .focus_return(TRIGGER)
        .child(
            rune::row()
                .w_full()
                .px(16.0)
                .py(10.0)
                .gap(8.0)
                .center_y()
                .child(heading("Seed actors", kit).role("heading").grow(1.0))
                .child(
                    IconButton::new(kit.glyph.close)
                        .variant(IconButtonVariant::Ghost)
                        .label("Close seed wizard")
                        .on_press_tx(State::dismiss_actor_seed_wizard)
                        .build(kit)
                        .key("actor-seed-wizard-close"),
                ),
        )
        .children((!submitted).then(|| {
            rune::col()
                .w_full()
                .px(16.0)
                .child(ui_components::stage_stepper(
                    "actor-seed-wizard-steps",
                    &["Choose CSV", "Review & seed"],
                    usize::from(reviewed),
                    preferences,
                    kit,
                ))
        }))
        .child(
            rune::col()
                .key("actor-seed-wizard-scroll")
                .w_full()
                .min_h(0.0)
                .max_h((height - 176.0).max(96.0))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(rune::col().w_full().padding(16.0).child(content)),
        )
        .child(footer);
    let panel = material::glass(panel, GlassSurface::Overlay, preferences);
    let scrim = rune::el()
        .key("actor-seed-wizard-scrim")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(theme::hex(theme::BACKGROUND).alpha(0.86))
        .a11y_hidden();
    let (scrim, panel) = if preferences.reduced_motion {
        (scrim, panel)
    } else {
        (
            scrim.transition(Transition::opacity()),
            panel.transition(Transition::opacity()),
        )
    };
    layers.push(scrim);
    layers.push(
        rune::el()
            .key("actor-seed-wizard-layer")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .padding(16.0)
            .center()
            .child(panel),
    );
}

fn sources(state: &State, kit: &Kit, preferences: ViewPreferences) -> El {
    let blocked = state.maintenance_disabled_reason(SEED);
    let mut actions = rune::row()
        .w_full()
        .flex_wrap()
        .center_y()
        .gap(8.0)
        .child(
            ActionButton::new("Choose CSV…")
                .key(maintenance::SEED_ACTION_KEY)
                .icon(&rune_kit::glyphs::FOLDER_OPEN)
                .finish(MetalFinish::GoldCta)
                .disabled(blocked.is_some())
                .on_press_tx(|state: &mut State, tx| {
                    state.choose_dataset(DatasetKind::ActorCatalog, tx)
                })
                .build(kit, preferences, None)
                .autofocus(),
        )
        .child(
            ActionButton::new("Enter file path")
                .key("actor-seed-wizard-path")
                .finish(MetalFinish::Gunmetal)
                .disabled(blocked.is_some())
                .on_press_tx(State::enter_actor_seed_csv_path)
                .build(kit, preferences, None),
        )
        .child(
            ActionButton::new("Bundled CSV")
                .key(maintenance::BUNDLED_CSV_KEY)
                .finish(MetalFinish::Gunmetal)
                .disabled(blocked.is_some())
                .on_press(State::stage_bundled_actor_csv)
                .build(kit, preferences, None),
        );
    if cfg!(any(test, feature = "native-github-dataset")) {
        actions = actions.child(
            ActionButton::new("GitHub CSV")
                .key(maintenance::GITHUB_CSV_KEY)
                .finish(MetalFinish::Gunmetal)
                .disabled(blocked.is_some())
                .on_press_tx(State::open_github_actor_csv)
                .build(kit, preferences, None),
        );
    }
    let error = if let Load::Failed(error) = &state.maintenance.upload {
        Some(error.as_str())
    } else {
        state.maintenance.message.as_deref()
    };
    rune::col()
        .w_full()
        .gap(10.0)
        .child(
            quiet(
                "Choose an actor CSV to validate with the connected backend.",
                kit,
            )
            .wrap(),
        )
        .child(actions)
        .children(
            state
                .maintenance
                .csv_path_prompt
                .as_ref()
                .map(|prompt| backend_views::csv_path_prompt(prompt, preferences, kit, None)),
        )
        .children(backend_views::github_actor_csv_form(
            state,
            blocked.is_some(),
            preferences,
            kit,
        ))
        .children(error.map(|error| message(error, "alert", kit)))
        .children(
            blocked
                .as_deref()
                .map(|reason| message(reason, "status", kit)),
        )
        .children(
            blocked
                .is_some()
                .then(|| refresh_checks(state, preferences, kit)),
        )
}

fn confirmation_blocked(state: &State) -> Option<String> {
    match &state.maintenance.confirmation {
        Some(confirmation)
            if confirmation.operation == SEED
                && state.maintenance_confirmation_matches(confirmation) =>
        {
            state.maintenance_confirmation_preflight(SEED)
        }
        Some(_) => Some("The backend context changed. Refresh checks to review again.".into()),
        None => state.maintenance_confirmation_preflight(SEED).or_else(|| {
            Some("Review the validated dataset against the current backend checks.".into())
        }),
    }
}

fn review(
    state: &State,
    upload: &DatasetUpload,
    blocked: Option<&str>,
    kit: &Kit,
    preferences: ViewPreferences,
) -> El {
    let validated = state.maintenance.dataset_validation_label(upload);
    rune::col()
        .w_full()
        .gap(10.0)
        .key("maintenance-confirmation")
        .child(
            rune::text(validated.clone())
                .key("maintenance-dataset-validated")
                .role("status")
                .label(validated)
                .font(kit.ty.body_medium)
                .color(StatusTone::Ok.fg())
                .wrap_anywhere(),
        )
        .child(quiet(format!("Backend {}", state.connection.origin.text), kit).wrap_anywhere())
        .child(
            quiet(
                "Adds or updates actors from this CSV. Actors outside the CSV stay in the catalog.",
                kit,
            )
            .wrap(),
        )
        .children(
            state
                .maintenance
                .message
                .as_deref()
                .map(|error| message(error, "alert", kit)),
        )
        .children(blocked.map(|reason| message(reason, "status", kit)))
        .children(
            blocked
                .is_some()
                .then(|| refresh_checks(state, preferences, kit)),
        )
}

fn submission_status(state: &State, kit: &Kit, preferences: ViewPreferences) -> El {
    match &state.maintenance.receipt {
        Load::Ready(receipt) if receipt.already_completed => {
            message("This actor dataset is already seeded.", "status", kit)
        }
        Load::Ready(_) => message(
            "Actor seed queued. Follow its progress in Jobs.",
            "status",
            kit,
        ),
        Load::Failed(error) => message(error, "alert", kit),
        _ => ui_components::async_status_strip(
            "actor-seed-wizard-submitting",
            "Submitting actor seed",
            "Waiting for the backend to accept the job…",
            true,
            StatusTone::Accent,
            preferences,
            kit,
        ),
    }
}

fn refresh_checks(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let refreshing = state.readiness_pending() || state.configuration_read_pending();
    ActionButton::new("Refresh checks")
        .key("maintenance-confirm-refresh")
        .icon(&icons::REFRESH)
        .finish(MetalFinish::Gunmetal)
        .busy(refreshing)
        .disabled(!state.connected() || refreshing)
        .on_press(State::refresh_actor_seed_checks)
        .build(kit, preferences, None)
}

fn message(text: &str, role: &'static str, kit: &Kit) -> El {
    quiet(text, kit).role(role).wrap_anywhere()
}
