//! Selected native workstation destinations. Topology presentation belongs to Intel Web.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use fleetworks_contracts::capabilities::Capabilities;
use fleetworks_contracts::context::Permission;
use fleetworks_contracts::readiness::MaintenanceOperation;
use fleetworks_contracts::readiness::ReadinessCheck;
use fleetworks_contracts::readiness::ReadinessCheckId;
use fleetworks_contracts::readiness::ReadinessState;
use fleetworks_contracts::search::IndexState;
use fleetworks_workstation::native::BackendKind;
use rune::Cx;
use rune::El;
use rune::Key;
use rune::Mods;
use rune::ScrollSpec;
use rune::Transition;
use rune::Tx;
use rune_kit::Collapsible;
use rune_kit::Dialog;
use rune_kit::Kit;
use rune_kit::TextInput;

use crate::accessibility::ViewPreferences;
use crate::app::Load;
use crate::app::Page;
use crate::app::State;
use crate::connection::ConnectionStatus;
use crate::icons;
use crate::local_backend::assess_local_capabilities;
use crate::local_backend::BinaryDiscoveryStatus;
use crate::material;
use crate::material::MetalFinish;
use crate::pairing::PairingFailure;
use crate::pairing::PairingStage;
use crate::theme;
use crate::theme::StatusTone;
use crate::ui_components;
use crate::ui_components::ActionButton;

/// Format a count for a noun whose plural adds an “s”.
pub(crate) fn count_label(count: u64, noun: &str) -> String {
    let suffix = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{suffix}")
}

/// With known coverage the unit belongs to the total, including “0 of 1 row”.
pub(crate) fn count_with_total(count: u64, total: Option<u64>, noun: &str) -> String {
    match total {
        Some(total) => format!("{count} of {}", count_label(total, noun)),
        None => count_label(count, noun),
    }
}

pub(crate) fn line(value: impl Into<String>, kit: &Kit) -> El {
    rune::text(value.into())
        .font(kit.ty.body)
        .color(kit.c.text_base)
        .wrap()
        .selectable(true)
}

pub(crate) fn quiet(value: impl Into<String>, kit: &Kit) -> El {
    rune::text(value.into())
        .font(kit.ty.small)
        .color(kit.c.text_muted)
        .wrap()
        .selectable(true)
}

/// A noninteractive illustration for empty work areas. The surrounding text
/// carries the meaning, so the ornament adds no stops to keyboard navigation.
pub(crate) fn empty_banner(icon: &'static rune::Icon, tone: StatusTone) -> El {
    let tint = tone.fg();
    let halo = |diameter: f32, opacity| {
        rune::row()
            .size(diameter, diameter)
            .radius(diameter / 2.0)
            .center()
            .fill(tint.alpha(opacity))
    };
    rune::row()
        .size(200.0, 114.0)
        .center()
        .inert()
        .a11y_hidden()
        .children(
            [
                (18., 67., 3.),
                (40., 26., 5.),
                (56., 91., 3.),
                (155., 16., 3.),
                (172., 75., 5.),
                (186., 41., 2.),
            ]
            .into_iter()
            .map(|(x, y, r)| halo(r, 0.56).absolute(x, y)),
        )
        .child(halo(112.0, 0.038).child(
            halo(88.0, 0.07).child(halo(66.0, 0.12).child(rune::icon(icon, 34.0).color(tint))),
        ))
}

pub(crate) fn empty_workspace(
    icon: &'static rune::Icon,
    title: &str,
    detail: &str,
    kit: &Kit,
) -> El {
    rune::col()
        .w_full()
        .items_center()
        .py(24.0)
        .gap(9.0)
        .child(empty_banner(icon, StatusTone::Cyan))
        .child(heading(title, kit))
        .children((!detail.is_empty()).then(|| quiet(detail, kit).wrap_anywhere()))
}

/// Task headings describe the current decision, including on compact layouts.
pub(crate) fn task_heading(label: impl Into<String>, kit: &Kit) -> El {
    rune::text(label.into())
        .role("heading")
        .font(rune::TextStyle {
            size: 28.0,
            line_height: 34.0,
            ..kit.ty.body_medium
        })
        .color(kit.c.text_base)
        .wrap_anywhere()
}

pub(crate) fn heading(value: impl Into<String>, kit: &Kit) -> El {
    rune::text(value.into())
        .font(kit.ty.body_medium)
        .color(kit.c.text_base)
        .wrap()
}

pub(crate) fn scroll(body: El, key: &str) -> El {
    scroll_contents(body, key).grow(1.0)
}

pub(crate) fn scroll_contents(body: El, key: &str) -> El {
    rune::col()
        .key(key.to_owned())
        .w_full()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        // Keep the row at the top of the view where it is when rows are inserted above it, so a
        // continuation, refresh or eviction never moves a reader who has scrolled down.
        .scroll_anchor()
        .child(body.w_full().padding(20.0).gap(14.0))
}

pub(crate) fn page(state: &State, cx: &mut Cx<State>, kit: &Kit, layers: &mut Vec<El>) -> El {
    if state.fixture_catalog {
        let preferences = state
            .accessibility
            .for_view(state.fixture, cx.is_reduced_motion());
        return crate::catalog::view(kit, preferences);
    }
    if state.showing_gateway_setup_page() {
        return setup_gateway(state, cx, kit);
    }
    use crate::workspace_navigation::WorkspaceRoute;
    let route = state.workspace_route();
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    if route == WorkspaceRoute::Inbox {
        return crate::inbox::triage_page(state, preferences, kit);
    }
    if route == WorkspaceRoute::Assistant {
        return crate::inbox::general_assistant_page(state, cx, preferences, kit);
    }
    if route == WorkspaceRoute::Studio
        && state.page == Page::Brain
        && (state.studio_app_data_open() || (!state.connected() && state.studio_bbk_supported()))
    {
        return crate::studio_workspace::view(state, cx, kit);
    }
    if !state.connected() && route != WorkspaceRoute::Today {
        return scroll(
            empty_workspace(
                route.icon(state),
                route.title(),
                match route {
                    WorkspaceRoute::Studio => {
                        "Connect a workstation to analyze datasets and investigate findings."
                    }
                    WorkspaceRoute::Actors => {
                        "Connect a workstation to search actor records and relationships."
                    }
                    _ => "Connect a workstation to access this area.",
                },
                kit,
            )
            .child(
                rune_kit::Button::new("Workstation setup")
                    .variant(rune_kit::ButtonVariant::Ghost)
                    .on_press_tx(State::open_workstation_setup)
                    .build(kit),
            ),
            "workspace-unavailable",
        );
    }
    match state.page {
        Page::Workstation | Page::Workspaces | Page::Profile => workstation(state, cx, kit, layers),
        Page::Brain if state.actor_catalog_open => actors_view(
            state,
            cx,
            kit,
            state.workspace_destination != Some(WorkspaceRoute::Actors),
        ),
        Page::Brain if route == WorkspaceRoute::Studio => {
            if let Some(result) =
                crate::analysis_views::pinned_product_workspace(state, cx, kit, layers)
            {
                return result;
            }
            if state.analysis_supported() && state.analysis.data.is_some() {
                crate::analysis_views::data_page(state, cx, kit, layers)
            } else {
                crate::studio_workspace::view(state, cx, kit)
            }
        }
        Page::Brain if route == WorkspaceRoute::Actors => actors_view(state, cx, kit, false),
        Page::Brain => crate::studio_workspace::view(state, cx, kit),
        Page::Seed | Page::Jobs | Page::Tools | Page::Vault | Page::Models => {
            let log_width = cx
                .layout_size("scoped-logs-table")
                .map(|size| size[0])
                .or_else(|| {
                    cx.layout_size("page-content")
                        .map(|size| (size[0] - 80.0).max(0.0))
                })
                .unwrap_or(340.0);
            crate::backend_views::page(state, cx, kit, layers, log_width)
        }
    }
}

fn backend_mode_card(
    state: &State,
    compact: bool,
    busy: bool,
    preferences: crate::accessibility::ViewPreferences,
    kit: &Kit,
) -> El {
    let mut options = rune::row().key("backend-mode").w_full().gap(8.0);
    for (kind, key, title, description, glyph) in [
        (
            BackendKind::Local,
            "backend-mode-local",
            "Embedded",
            "Run the bundled companion on this workstation.",
            &icons::WORKSTATION,
        ),
        (
            BackendKind::Remote,
            "backend-mode-remote",
            "Distributed",
            "Connect to a gateway over HTTPS or loopback HTTP.",
            &icons::SERVER,
        ),
    ] {
        if kind == BackendKind::Local && state.nightly_without_embedded() {
            continue;
        }
        let selected = (kind == BackendKind::Local) == state.is_local_backend();
        let mut option = rune::col()
            .key(key)
            .role("button")
            .label(title)
            .description(if selected {
                format!("Selected. {description}")
            } else {
                description.to_owned()
            })
            .focusable(!busy)
            .disabled(busy)
            .focus_ring(2.0, 2.0, kit.c.border_focus)
            .grow(1.0)
            .min_w(0.0)
            .min_h(if compact { 0.0 } else { 102.0 })
            .padding(if compact { 9.0 } else { 16.0 })
            .gap(if compact { 4.0 } else { 8.0 })
            .child(
                rune::row()
                    .w_full()
                    .center_y()
                    .gap(8.0)
                    .a11y_hidden()
                    .child(rune::icon(glyph, 18.0).color(if selected {
                        StatusTone::Cyan.fg()
                    } else {
                        kit.c.icon_muted
                    }))
                    .child(
                        heading(title, kit)
                            .font(rune::TextStyle {
                                size: if compact { 14.0 } else { 18.0 },
                                line_height: if compact { 18.0 } else { 23.0 },
                                ..kit.ty.body_medium
                            })
                            .min_w(0.0)
                            .grow(1.0),
                    )
                    .child(
                        rune::el()
                            .size(9.0, 9.0)
                            .radius(4.5)
                            .fill(if selected {
                                StatusTone::Cyan.fg()
                            } else {
                                rune::Color::TRANSPARENT
                            })
                            .border(1.0, StatusTone::Neutral.border()),
                    ),
            )
            .child(
                quiet(description, kit)
                    .wrap_anywhere()
                    .selectable(false)
                    .a11y_hidden(),
            );
        if !busy {
            option = option
                .hover(kit.c.layer_03)
                .on_press(move |state: &mut State| state.set_backend_kind(kind));
        }
        options = options.child(material::choice_tile(option, selected, preferences));
    }
    options.role("group").label("Backend type")
}

fn local_capabilities_summary(
    capabilities: &Capabilities,
    preferences: crate::accessibility::ViewPreferences,
    kit: &Kit,
) -> El {
    let assessment = assess_local_capabilities(capabilities);
    let features_label = advertised_features(capabilities);
    let build_label = backend_build_label(capabilities);
    let mut section = rune::col()
        .key("local-capabilities-card")
        .gap(8.0)
        .child(heading("Advertised Capabilities", kit))
        .child(quiet(
            format!(
                "API v{} · Build {} · Features: {}",
                capabilities.api_version, build_label, features_label
            ),
            kit,
        ))
        .child(
            rune::row()
                .w_full()
                .gap(6.0)
                .child(ui_components::status_pill(
                    if assessment.nlp_available {
                        "NLP ready"
                    } else {
                        "NLP absent"
                    },
                    None,
                    if assessment.nlp_available {
                        StatusTone::Ok
                    } else {
                        StatusTone::Warn
                    },
                    kit,
                ))
                .child(ui_components::status_pill(
                    if assessment.actor_search_available {
                        "Search ready"
                    } else {
                        "Search absent"
                    },
                    None,
                    if assessment.actor_search_available {
                        StatusTone::Ok
                    } else {
                        StatusTone::Warn
                    },
                    kit,
                )),
        );
    section = section.children(local_capability_warnings(
        &assessment.warnings,
        preferences,
        kit,
    ));
    section
}

fn advertised_features(capabilities: &Capabilities) -> String {
    if capabilities.features.is_empty() {
        "None advertised".to_owned()
    } else {
        capabilities.features.join(", ")
    }
}

fn backend_build_label(capabilities: &Capabilities) -> String {
    capabilities.build.as_ref().map_or_else(
        || "Unknown build".to_owned(),
        |build| format!("{} ({})", build.version, build.revision),
    )
}

fn local_capability_warnings(
    warnings: &[String],
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    (!warnings.is_empty()).then(|| {
        ui_components::async_status_strip(
            "local-capability-warnings",
            "Optional capabilities unavailable",
            warnings.join(" "),
            false,
            StatusTone::Warn,
            preferences,
            kit,
        )
        .role("status")
    })
}

fn assistant_settings_warning(
    state: &State,
    preferences: crate::accessibility::ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    if !state.is_local_backend() {
        return None;
    }
    state
        .local_backend
        .assistant_settings_diagnostic()
        .map(|diagnostic| {
            ui_components::async_status_strip(
                "local-assistant-settings-diagnostic",
                "Latest Assistant settings warning",
                diagnostic,
                false,
                StatusTone::Warn,
                preferences,
                kit,
            )
            .role("status")
        })
}

fn local_runtime_diagnostics(
    state: &State,
    preferences: crate::accessibility::ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    let warning = assistant_settings_warning(state, preferences, kit);
    let mut has_any = warning.is_some();
    let mut diagnostics = rune::col().gap(8.0).children(warning);
    if let Some(error) = &state.local_backend.pipe_closed_error {
        has_any = true;
        diagnostics = diagnostics.child(
            ui_components::async_status_strip(
                "local-pipe-closed-alert",
                "Embedded IPC disconnected",
                error.clone(),
                false,
                StatusTone::Err,
                preferences,
                kit,
            )
            .role("alert"),
        );
    }
    if let Some(reason_code) = &state.local_backend.pressure_paused {
        has_any = true;
        diagnostics = diagnostics.child(
            ui_components::async_status_strip(
                "local-pressure-paused-alert",
                "Embedded backend paused under resource pressure",
                format!(
                    "Reason code: {reason_code}. Active work paused safely until pressure clears."
                ),
                false,
                StatusTone::Warn,
                preferences,
                kit,
            )
            .role("alert"),
        );
    }
    if let Some(progress) = &state.local_backend.last_job_progress {
        has_any = true;
        diagnostics = diagnostics.child(
            quiet(
                format!(
                    "Local job {} [{}]: {}",
                    progress.job_id, progress.phase, progress.summary
                ),
                kit,
            )
            .key("local-job-progress"),
        );
    }
    if let Some(message) = &state.local_backend.shutdown_message {
        has_any = true;
        diagnostics = diagnostics.child(
            ui_components::async_status_strip(
                "local-shutdown-status",
                "Embedded companion lifecycle",
                message.clone(),
                state.local_backend.stopping,
                StatusTone::Neutral,
                preferences,
                kit,
            )
            .role("status"),
        );
    }
    if let Some(stderr) = &state.local_backend.stderr_excerpt {
        if !stderr.is_empty() {
            has_any = true;
            diagnostics = diagnostics.child(
                quiet(format!("Companion stderr (bounded): {stderr}"), kit)
                    .key("local-stderr-diagnostics"),
            );
        }
    }
    has_any.then_some(diagnostics)
}

fn local_setup_diagnostic(
    key: &str,
    title: &str,
    detail: impl Into<String>,
    tone: StatusTone,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    ui_components::async_status_strip(key, title, "", false, tone, preferences, kit).child(
        quiet(detail, kit)
            .key(format!("{key}-detail"))
            .w_full()
            .min_w(0.0)
            .wrap_anywhere(),
    )
}

fn local_backend_setup_card(
    state: &State,
    narrow: bool,
    compact: bool,
    preferences: crate::accessibility::ViewPreferences,
    kit: &Kit,
    pointer_ref: Option<&rune::Live<[f32; 2]>>,
    _shadow_ref: Option<&rune::Live<[f32; 2]>>,
) -> El {
    if state.nightly_without_embedded() {
        let body = rune::col()
            .padding(16.0)
            .gap(12.0)
            .child(quiet(crate::startup::EMBEDDED_UNAVAILABLE, kit).wrap())
            .child(switch_to_distributed(state, preferences, kit));
        return material::responsive_card(body, compact, preferences);
    }
    let mut body = rune::col()
        .padding(16.0)
        .gap(12.0)
        .key("local-backend-card")
        .child(ui_components::section_header(
            &icons::WORKSTATION,
            if state.connected() {
                "Embedded backend"
            } else {
                "Local connection"
            },
            Some(&state.connection.origin.text),
            Some(ui_components::status_pill(
                if state.connected() {
                    "Running"
                } else if state.connection.status == ConnectionStatus::Connecting {
                    "Starting"
                } else if state.local_backend.stopping {
                    "Stopping"
                } else {
                    "Stopped"
                },
                None,
                if state.connected() {
                    StatusTone::Ok
                } else if state.connection.status == ConnectionStatus::Connecting {
                    StatusTone::Warn
                } else {
                    StatusTone::Neutral
                },
                kit,
            )),
            None,
            kit,
        ));
    let state_dir = quiet(
        format!(
            "Private 0700 state directory: {}",
            state.local_state_dir_label()
        ),
        kit,
    )
    .key("local-state-dir");

    let (title, detail, tone) = match &state.local_backend.binary_status {
        BinaryDiscoveryStatus::Ready(path) => (
            "Companion binary verified",
            path.display().to_string(),
            StatusTone::Ok,
        ),
        BinaryDiscoveryStatus::Missing(reason) => (
            "Companion binary missing or invalid",
            reason.clone(),
            StatusTone::Err,
        ),
        BinaryDiscoveryStatus::Unknown => (
            "Companion binary resolution pending",
            "Sibling `argos-api-host`, `FLEETWORKS_LOCAL_BACKEND_BIN`, or `--local-backend-bin <PATH>` will be checked on start (PATH is never searched).".to_owned(),
            StatusTone::Neutral,
        ),
    };
    let binary_strip =
        local_setup_diagnostic("local-binary-status", title, detail, tone, preferences, kit);
    let binary_strip = if matches!(
        state.local_backend.binary_status,
        BinaryDiscoveryStatus::Missing(_)
    ) {
        binary_strip.role("alert")
    } else {
        binary_strip
    };
    let diagnostics = local_runtime_diagnostics(state, preferences, kit);

    if state.connected() {
        body = body
            .child(binary_strip)
            .child(ui_components::async_status_strip(
                "connection-status",
                "Private Unix socket verified",
                "Connected to the embedded backend",
                false,
                StatusTone::Ok,
                preferences,
                kit,
            ))
            .child(if state.registration.context.is_some() {
                ui_components::async_status_strip(
                    "workstation-registered",
                    "Registered on this workstation",
                    "",
                    false,
                    StatusTone::Ok,
                    preferences,
                    kit,
                )
            } else {
                registration_status(state, preferences, kit)
            })
            .child(state_dir)
            .children(diagnostics);
        if let Some(capabilities) = &state.connection.capabilities {
            body = body.child(local_capabilities_summary(capabilities, preferences, kit));
        }
        body = body.child(crate::readiness_cards::setup_section(
            state,
            preferences,
            kit,
        ));
        let stop_btn = ActionButton::new("Stop Embedded Backend")
            .key("stop-local-backend")
            .finish(MetalFinish::Gunmetal)
            .disabled(state.local_backend.stopping)
            .on_press(|state: &mut State| state.stop_local_backend())
            .build(kit, preferences, pointer_ref);
        let mut actions = if narrow {
            rune::col().w_full().gap(8.0)
        } else {
            rune::row().w_full().gap(8.0)
        };
        if !state.startup.active() && state.registration.context.is_some() {
            actions = actions.child(
                ActionButton::new("Done")
                    .key("gateway-setup-done")
                    .icon(&icons::SHIELD_CHECK)
                    .finish(MetalFinish::GoldCta)
                    .on_press_tx(State::finish_gateway_setup)
                    .build(kit, preferences, pointer_ref),
            );
        }
        actions = actions
            .child(stop_btn)
            .child(switch_to_distributed(state, preferences, kit));
        body = body.child(actions);
    } else {
        let connecting = state.connection.status == ConnectionStatus::Connecting;
        let saving_resources = state.resource_save_pending();
        let start_btn = ActionButton::new(if saving_resources {
            "Saving resource preferences…"
        } else {
            "Start Embedded Backend"
        })
        .key("connect-local")
        .icon(&icons::CHEVRON_RIGHT)
        .finish(MetalFinish::Fractured)
        .busy(connecting || saving_resources)
        .disabled(connecting || saving_resources)
        .on_press(|state: &mut State| state.connect_local())
        .build(kit, preferences, pointer_ref);
        let actions = if narrow {
            rune::col().w_full().gap(8.0)
        } else {
            rune::row().w_full().gap(8.0)
        }
        .flex_wrap()
        .child(start_btn)
        .children(state.shows_workstation_pack_review().then(|| {
            workstation_button(
                ActionButton::new("Review packs")
                    .key("local-review-packs")
                    .finish(MetalFinish::Gunmetal),
                preferences,
                kit,
                State::open_workstation_pack_review_from_settings,
            )
        }));
        body = body
            .child(quiet(
                "Start the bundled companion over a private local socket.",
                kit,
            ))
            .child(actions)
            .child(switch_to_distributed(state, preferences, kit).self_start())
            .child(state_dir)
            .child(binary_strip)
            .children(diagnostics);
        if let ConnectionStatus::Failed(error) = &state.connection.status {
            body = body.child(
                local_setup_diagnostic(
                    "local-connection-error",
                    "Embedded backend failed to start",
                    error.clone(),
                    StatusTone::Err,
                    preferences,
                    kit,
                )
                .role("alert"),
            );
        }
    }

    material::responsive_card(body, compact, preferences)
}

pub(crate) fn setup_gateway(state: &State, cx: &Cx<State>, kit: &Kit) -> El {
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    let size = if state.startup.active() {
        cx.layout_size("startup").or(Some([640.0, 480.0]))
    } else {
        cx.layout_size("page-content")
    };
    let body = if state.startup.distributed_origin_editing {
        distributed_origin_editor(state, kit, preferences, false)
    } else {
        setup_gateway_content(state, kit, preferences, size, false)
    };
    scroll(
        rune::col().items_center().child(body.w_full().max_w(940.0)),
        "gateway-setup-body",
    )
}

pub(crate) fn workstation_backend_dialogs(
    state: &State,
    cx: &Cx<State>,
    kit: &Kit,
    preferences: ViewPreferences,
    layers: &mut Vec<El>,
) {
    if state.startup.distributed_dialog_open() {
        let [width, height] = cx.layout_size("native-canvas").unwrap_or([1180.0, 780.0]);
        let width = (width - 32.0).clamp(0.0, 640.0);
        let switching = state.startup.distributed_switch_pending();
        let editing_origin = state.startup.distributed_origin_editing;
        let can_open = !switching
            && !editing_origin
            && !state.is_local_backend()
            && state.connected()
            && state.registration.context.is_some();
        // Keep the heading and completion action visible while the gateway form scrolls.
        let reserved_height = if can_open { 140.0 } else { 88.0 };
        let max_height = (height - reserved_height).clamp(0.0, 620.0);
        let content = if switching {
            ui_components::async_status_strip(
                "startup-switch-status",
                "Stopping the Embedded backend…",
                "Pairing will continue when the backend has stopped.",
                true,
                StatusTone::Info,
                preferences,
                kit,
            )
            .role("status")
            .focusable(true)
            .tab_index(-1)
        } else if editing_origin {
            distributed_origin_editor(state, kit, preferences, true)
        } else {
            setup_gateway_content(state, kit, preferences, Some([width, max_height]), true)
        };
        let body = rune::col()
            .w_full()
            .min_h(0.0)
            .child(scroll_contents(content, "gateway-setup-body").max_h(max_height))
            .children(can_open.then(|| {
                rune::row()
                    .w_full()
                    .padding(12.0)
                    .justify_end()
                    .child(workstation_button(
                        ActionButton::new("Open Workstation")
                            .key("gateway-setup-done")
                            .icon(&icons::WORKSTATION)
                            .finish(MetalFinish::GoldCta),
                        preferences,
                        kit,
                        State::finish_gateway_setup,
                    ))
            }));
        layers.extend(ui_components::glass_dialog(
            "distributed-connection",
            "Connect to a Distributed backend",
            width,
            body,
            false,
            State::dismiss_distributed_dialog,
            preferences,
            kit,
        ));
    }

    if state.stop_embedded_confirmation.is_some() {
        let actions = rune::row()
            .w_full()
            .gap(8.0)
            .flex_wrap()
            .justify_end()
            .child(workstation_button(
                ActionButton::new("Cancel").key(STOP_EMBEDDED_CANCEL),
                preferences,
                kit,
                State::dismiss_stop_embedded_confirmation,
            ))
            .child(workstation_button(
                ActionButton::new("Stop Embedded")
                    .key("stop-embedded-confirm")
                    .icon(&icons::POWER)
                    .finish(MetalFinish::CrimsonDanger),
                preferences,
                kit,
                State::confirm_stop_embedded,
            ));
        let body = rune::col()
            .w_full()
            .padding(16.0)
            .gap(14.0)
            .child(line(
                "This disconnects the workstation while Embedded shuts down.",
                kit,
            ))
            .child(actions);
        layers.extend(ui_components::glass_dialog(
            "stop-embedded",
            "Stop Embedded?",
            416.0,
            body,
            true,
            State::dismiss_stop_embedded_confirmation,
            preferences,
            kit,
        ));
    }
}

fn distributed_origin_editor(
    state: &State,
    kit: &Kit,
    preferences: ViewPreferences,
    in_dialog: bool,
) -> El {
    let origin = TextInput::new(&state.startup.distributed_origin)
        .label("Gateway URL")
        .placeholder("https://gateway.example.test")
        .width(None)
        .on_edit(|state: &mut State| &mut state.startup.distributed_origin)
        .on_change(|state: &mut State, _| state.startup.distributed_origin_error = None)
        .on_submit(State::change_startup_distributed_origin)
        .build(kit)
        .key("gateway-origin");
    let draft = rune::col()
        .w_full()
        .padding(14.0)
        .gap(10.0)
        .children((!in_dialog).then(|| heading("Distributed gateway", kit).role("heading")))
        .child(origin)
        .children(
            state
                .startup
                .distributed_origin_error
                .as_deref()
                .map(|error| line(error, kit).role("alert")),
        )
        .child(workstation_button(
            ActionButton::new("Continue to pairing")
                .key("gateway-change-origin")
                .finish(MetalFinish::GoldCta),
            preferences,
            kit,
            State::change_startup_distributed_origin,
        ));
    distributed_setup_surface(draft, preferences)
}

fn distributed_setup_surface(content: El, preferences: ViewPreferences) -> El {
    if preferences.matte() {
        material::glass_panel(content, preferences)
    } else {
        // Keep the native canvas visible through the form and its nested approval code panel.
        content
            .fill(theme::hex(theme::WORK_SURFACE).alpha(0.72))
            .border_gradient(
                1.0,
                theme::hex(theme::LIGHT_SURFACE_GLOW).alpha(0.08),
                theme::hex(theme::BORDER_SUBTLE).alpha(0.60),
            )
    }
}

fn switch_to_distributed(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    ActionButton::new("Pair Distributed…")
        .key("switch-remote-gateway")
        .disabled(
            state.connection.status == ConnectionStatus::Connecting || state.local_backend.stopping,
        )
        .on_press_tx(State::open_distributed_setup)
        .build(kit, preferences, None)
}

fn setup_gateway_content(
    state: &State,
    kit: &Kit,
    preferences: ViewPreferences,
    size: Option<[f32; 2]>,
    in_dialog: bool,
) -> El {
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let shadow_ref = (!preferences.matte()).then_some(&state.shadow_offset);
    let narrow = size.is_some_and(|size| size[0] < 520.0);
    // A short window also takes the compact group edge so every setup control stays reachable.
    let compact = narrow || size.is_some_and(|size| size[1] < 560.0);
    let busy = state.pairing.busy()
        || state.connection.status == ConnectionStatus::Connecting
        || state.local_backend.stopping;
    let waiting = !state.connected()
        && !state.is_local_backend()
        && matches!(state.pairing.stage, PairingStage::Waiting(_));
    let active_step = if state.is_local_backend() && state.connected() {
        if state.registration.context.is_some() {
            3
        } else {
            2
        }
    } else if state.connected() {
        2
    } else if (state.is_local_backend() && state.connection.status == ConnectionStatus::Connecting)
        || matches!(
            state.pairing.stage,
            PairingStage::Working(_) | PairingStage::Waiting(_) | PairingStage::Connected
        )
    {
        1
    } else {
        0
    };

    let heading = if waiting {
        "Pair Distributed…"
    } else {
        "Workstation setup"
    };
    let description = if waiting {
        "Pair with an operator-managed workstation gateway."
    } else if state.is_local_backend() {
        if state.connected() {
            "Embedded backend connected."
        } else {
            "Choose the backend for this workstation."
        }
    } else if cfg!(target_os = "macos") {
        "Pair once via macOS Keychain. Accepted jobs persist independently."
    } else {
        "Pair once via your system keyring or for this session. Accepted jobs persist independently."
    };
    let header = rune::col()
        .key("gateway-setup-title")
        .w_full()
        .gap(5.0)
        .child(task_heading(heading, kit).role("heading"))
        .child(quiet(description, kit));

    let mut body = rune::col()
        .gap(14.0)
        .children((!in_dialog).then_some(header))
        .children((!waiting).then(|| {
            ui_components::stage_stepper(
                "gateway-setup-stepper",
                if state.is_local_backend() {
                    &["Backend", "Connection", "Registration"]
                } else {
                    &["Origin URL", "Workstation Pair", "Gateway Ready"]
                },
                active_step,
                preferences,
                kit,
            )
        }));
    if state.connected() {
        body = body.children(crate::readiness_cards::setup_primary_issue(
            state,
            preferences,
            kit,
        ));
    }
    let backend_mode = (!waiting && !in_dialog && !state.startup.active()).then(|| {
        backend_mode_card(state, compact, busy, preferences, kit).key("gateway-backend-type-card")
    });

    if state.is_local_backend() {
        body = body.children(backend_mode).child(local_backend_setup_card(
            state,
            narrow,
            compact,
            preferences,
            kit,
            pointer_ref,
            shadow_ref,
        ));
    } else {
        let pairing_first =
            compact && !state.connected() && !matches!(state.pairing.stage, PairingStage::Idle);
        let origin = TextInput::new(&state.connection.origin)
            .label("Gateway URL")
            .placeholder("https://gateway.example.test")
            .width(None)
            .disabled(busy || state.connected())
            .on_edit(|state: &mut State| &mut state.connection.origin)
            .on_change(|state: &mut State, _| state.profile_editor_changed(true))
            .on_submit(move |state: &mut State, tx| {
                state.connect();
                reveal_compact_pairing(compact, state, tx);
            })
            .build(kit)
            .key("gateway-origin");

        let url_card = distributed_setup_surface(
            rune::col()
                .padding(if waiting && compact { 10.0 } else { 24.0 })
                .radius(20.0)
                .gap(if waiting { 5.0 } else { 10.0 })
                .child(ui_components::section_header(
                    &icons::SERVER,
                    "Gateway URL",
                    (!waiting).then_some(if cfg!(target_os = "macos") {
                        "Target API origin for keychain-bound requests"
                    } else {
                        "Target API origin for keyring-bound requests"
                    }),
                    None,
                    None,
                    kit,
                ))
                .child(if waiting {
                    line(state.connection.origin.text.clone(), kit)
                        .key("pairing-current-origin")
                        .label(format!("Gateway URL · {}", state.connection.origin.text))
                        .wrap_anywhere()
                } else {
                    origin
                }),
            preferences,
        )
        .key("gateway-url-card");
        let access = pairing_status(
            state,
            compact,
            (pairing_first && !waiting).then_some(state.connection.origin.text.as_str()),
            in_dialog,
            preferences,
            kit,
        );
        body = if waiting {
            body.child(url_card).child(access)
        } else if pairing_first {
            body.child(access).children(backend_mode).child(url_card)
        } else if compact && !state.connected() {
            body.child(url_card).children(backend_mode).child(access)
        } else {
            body.children(backend_mode).child(url_card).child(access)
        };
    }
    body
}

fn reveal_compact_pairing(compact: bool, state: &mut State, tx: &mut rune::Tx) {
    if compact {
        // Reveal on the next poll, after the pairing card moves to its compact position.
        state.reveal_control("pairing-status-card");
        tx.wake_after(Duration::ZERO);
    }
}

fn pairing_status(
    state: &State,
    compact: bool,
    gateway_origin: Option<&str>,
    in_dialog: bool,
    preferences: crate::accessibility::ViewPreferences,
    kit: &Kit,
) -> El {
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let waiting = !state.connected() && matches!(state.pairing.stage, PairingStage::Waiting(_));
    let mut body = rune::col()
        .padding(if waiting && compact { 12.0 } else { 24.0 })
        .radius(20.0)
        .gap(if waiting && compact { 7.0 } else { 12.0 })
        .key("pairing-status-card")
        .child(
            rune::col()
                .gap(4.0)
                .children((!waiting).then(|| {
                    ui_components::section_header(
                        &icons::SHIELD_CHECK,
                        "Gateway access",
                        None,
                        None,
                        None,
                        kit,
                    )
                }))
                .children(gateway_origin.map(|origin| {
                    quiet(format!("Gateway URL · {origin}"), kit).key("pairing-current-origin")
                })),
        );
    if state.connected() {
        body = body
            .child(ui_components::async_status_strip(
                "connection-status",
                "Connected to your gateway",
                "Workstation trust verified",
                false,
                StatusTone::Ok,
                preferences,
                kit,
            ))
            .child(registration_status(state, preferences, kit))
            .child(crate::readiness_cards::setup_section(
                state,
                preferences,
                kit,
            ));
        if !in_dialog && !state.startup.active() && state.registration.context.is_some() {
            body = body.child(
                ActionButton::new("Done")
                    .key("gateway-setup-done")
                    .icon(&icons::SHIELD_CHECK)
                    .finish(MetalFinish::GoldCta)
                    .on_press_tx(State::finish_gateway_setup)
                    .build(kit, preferences, pointer_ref),
            );
        }
    } else {
        body = match &state.pairing.stage {
            PairingStage::Idle => body
                .child(quiet(
                    if cfg!(target_os = "macos") {
                        "Pair this Mac once. Your gateway operator approves access, then Fleetworks saves it in macOS Keychain."
                    } else {
                        "Pair this workstation once. Your gateway operator approves access, then Fleetworks saves it in your system keyring."
                    },
                    kit,
                ))
                .child(
                    ActionButton::new("Connect")
                        .key("connect")
                        .icon(&icons::KEY)
                        .finish(MetalFinish::Fractured)
                        .busy(state.connection.status == ConnectionStatus::Connecting)
                        .disabled(
                            state.connection.status == ConnectionStatus::Connecting
                                || state.connection.origin.text.trim().is_empty(),
                        )
                        .on_press_tx(move |state: &mut State, tx| {
                            state.connect();
                            reveal_compact_pairing(compact, state, tx);
                        })
                        .build(kit, preferences, pointer_ref),
                ),
            PairingStage::Working(message) => body.child(ui_components::async_status_strip(
                "pairing-progress",
                "Pairing in progress",
                message.clone(),
                true,
                StatusTone::Accent,
                preferences,
                kit,
            )),
            PairingStage::Waiting(challenge) => {
                let request = challenge.pairing_id.clone();
                let origin = state.connection.origin.text.clone();
                let epoch = state.connection.epoch;
                let copy = ActionButton::new("Copy code")
                    .key("pairing-copy-code")
                    .finish(MetalFinish::Gunmetal)
                    .disabled(state.pairing.paused)
                    .on_press_tx(move |state: &mut State, tx| {
                        if state.connection.epoch != epoch
                            || state.pairing.paused
                            || state.connection.origin.text != origin
                        {
                            return;
                        }
                        if let PairingStage::Waiting(current) = &state.pairing.stage {
                            if current.pairing_id == request {
                                tx.copy(current.approval_code.clone());
                            }
                        }
                    })
                    .build(kit, preferences, None);
                body
                    .child(
                        ui_components::status_pill(
                            "Waiting for gateway approval",
                            Some(&icons::SHIELD_CHECK),
                            StatusTone::Warn,
                            kit,
                        )
                        .key("pairing-waiting")
                        .role("status")
                        .live_region(rune::LiveRegion::Polite)
                        .self_start(),
                    )
                    .child(
                        heading("Request approval from your operator", kit)
                            .font(rune::TextStyle {
                                size: if compact { 16.0 } else { 22.0 },
                                line_height: if compact { 20.0 } else { 28.0 },
                                ..kit.ty.body_medium
                            })
                            .role("heading"),
                    )
                    .child(quiet(
                        if crate::pairing::local_review_handoff_configured(
                            &state.connection.origin.text,
                        ) {
                            "Confirm the matching values in the local approval prompt."
                        } else {
                            "Share this approval code and gateway URL with your operator."
                        },
                        kit,
                    ))
                    .child(pairing_approval_card(
                        &challenge.approval_code,
                        &challenge.pairing_id,
                        copy,
                        preferences,
                        kit,
                    ))
                    .child(rune::row().gap(8.0).flex_wrap().child(
                        ActionButton::new("Pair again")
                            .key("pairing-restart-waiting")
                            .icon(&icons::REFRESH)
                            .finish(MetalFinish::ObsidianPill)
                            .on_press_tx(move |state: &mut State, tx| {
                                state.restart_pairing();
                                reveal_compact_pairing(compact, state, tx);
                            })
                            .build(kit, preferences, pointer_ref),
                    ).child(
                        workstation_button(
                            ActionButton::new("Cancel")
                                .key("pairing-change-origin")
                                .finish(MetalFinish::Gunmetal),
                            preferences,
                            kit,
                            move |state, tx| {
                                if in_dialog {
                                    state.dismiss_distributed_dialog(tx);
                                } else {
                                    edit_gateway_origin(state, tx);
                                }
                            },
                        ),
                    ))
            },
            PairingStage::Failed(failure) => {
                let restart = matches!(
                    failure,
                    PairingFailure::Denied
                        | PairingFailure::Expired
                        | PairingFailure::KeychainMissing
                        | PairingFailure::SessionEnded
                        | PairingFailure::Authentication
                );
                let offer_session_only = matches!(
                    failure,
                    PairingFailure::KeychainDenied
                        | PairingFailure::KeychainUnavailable
                        | PairingFailure::SessionEnded
                );
                let primary_label = if restart {
                    "Pair again"
                } else if matches!(failure, PairingFailure::KeychainDenied)
                    && cfg!(target_os = "linux")
                {
                    "Unlock keyring"
                } else {
                    "Retry"
                };
                let mut actions = rune::row().gap(8.0).child(
                    ActionButton::new(primary_label)
                        .key(if restart { "pairing-restart" } else { "connect" })
                        .icon(&icons::REFRESH)
                        .finish(MetalFinish::GoldCta)
                        .disabled(state.connection.origin.text.trim().is_empty())
                        .on_press_tx(move |state: &mut State, tx| {
                            if restart {
                                state.restart_pairing();
                            } else {
                                state.connect();
                            }
                            reveal_compact_pairing(compact, state, tx);
                        })
                        .build(kit, preferences, pointer_ref),
                );
                if offer_session_only {
                    actions = actions.child(
                        ActionButton::new("Use for this session")
                            .key("pairing-session-only")
                            .icon(&icons::KEY)
                            .finish(MetalFinish::ObsidianPill)
                            .disabled(state.connection.origin.text.trim().is_empty())
                            .on_press_tx(move |state: &mut State, tx| {
                                state.use_session_only_pairing();
                                reveal_compact_pairing(compact, state, tx);
                            })
                            .build(kit, preferences, pointer_ref),
                    );
                }
                body.child(
                    ui_components::async_status_strip(
                        "pairing-failure",
                        if restart {
                            "Pairing requires restart"
                        } else {
                            "Pairing interrupted"
                        },
                        failure.message(),
                        false,
                        StatusTone::Err,
                        preferences,
                        kit,
                    )
                    .role("alert"),
                )
                .child(actions)
            }
            PairingStage::Connected => body.child(ui_components::async_status_strip(
                "pairing-progress",
                "Verifying gateway access…",
                "Confirming workstation credentials",
                true,
                StatusTone::Ok,
                preferences,
                kit,
            )),
        };
    }
    if !waiting && (!matches!(state.pairing.stage, PairingStage::Idle) || state.connected()) {
        body = body.child(
            ActionButton::new("Change gateway URL")
                .key("pairing-change-origin")
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(edit_gateway_origin)
                .build(kit, preferences, pointer_ref),
        );
    }
    distributed_setup_surface(body, preferences)
}

fn edit_gateway_origin(state: &mut State, tx: &mut rune::Tx) {
    state.disconnect();
    // Reveal on the next poll, after the URL card returns to its edit position.
    state.reveal_control("gateway-origin");
    tx.wake_after(Duration::ZERO);
    tx.focus("gateway-origin", tx.by_keys());
}

pub(crate) fn pairing_approval_card(
    code: &str,
    request: &str,
    copy: El,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    material::glass_panel(
        rune::col()
            .w_full()
            .min_w(0.0)
            .padding(11.0)
            .gap(6.0)
            .radius(10.0)
            .child(
                rune::row()
                    .gap(6.0)
                    .center_y()
                    .child(quiet("Approval code", kit).grow(1.0).min_w(0.0))
                    .child(copy),
            )
            .child(
                rune::text(code.to_owned())
                    .key("pairing-approval-code")
                    .font(rune::TextStyle {
                        size: 17.0,
                        line_height: 22.0,
                        ..kit.ty.body_medium
                    })
                    .color(kit.c.text_base)
                    .selectable(true)
                    .wrap_anywhere(),
            )
            .child(
                quiet(format!("Request · {request}"), kit)
                    .key("pairing-request-id")
                    .wrap_anywhere(),
            ),
        preferences,
    )
}

fn registration_status(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    if !state.connected() {
        return quiet("Connect to a gateway to register this workstation.", kit);
    }
    if state.registration.context.is_some() {
        return ui_components::status_pill(
            "Workstation registered",
            Some(&icons::SHIELD_CHECK),
            StatusTone::Ok,
            kit,
        )
        .key("workstation-registered");
    }
    match &state.registration.receipt {
        Load::Pending | Load::Loading => ui_components::skeleton_text_value(
            "Registering this workstation…",
            132.0,
            StatusTone::Info,
            preferences,
        ),
        Load::Failed(error) => line(error.clone(), kit).role("alert"),
        _ => quiet(
            "Workstation registration unavailable. Permitted shared backend reads remain usable.",
            kit,
        ),
    }
}

pub(crate) const WORKSTATION_FOLDER_TOGGLE: &str = "workstation-folder-toggle";
pub(crate) const WORKSTATION_CONNECTION_TOGGLE: &str = "workstation-connection-toggle";
const CHOOSE_WORKSTATION_FOLDER: &str = "workstation-folder-choose";
pub(crate) const CONNECT_EMBEDDED: &str = "workstation-connection-embedded";
pub(crate) const DISCONNECT_DISTRIBUTED: &str = "workstation-disconnect-distributed";
pub(crate) const CONNECT_DISTRIBUTED: &str = "workstation-connection-distributed";
pub(crate) const STOP_EMBEDDED_CANCEL: &str = "stop-embedded-cancel";

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum WorkstationMenu {
    ConfirmDisconnect,
    Folder,
    Connection,
    Hover { close_at: Option<f64> },
}

impl WorkstationMenu {
    pub(crate) fn pinned(self) -> bool {
        !matches!(self, Self::Hover { .. })
    }
}

impl State {
    fn toggle_workstation_menu(&mut self, menu: WorkstationMenu, tx: &mut rune::Tx) {
        let opening = self.workstation_menu != Some(menu);
        let focus = if opening && self.nightly_without_embedded() {
            CONNECT_DISTRIBUTED
        } else if opening {
            CHOOSE_WORKSTATION_FOLDER
        } else {
            WORKSTATION_FOLDER_TOGGLE
        };
        self.workspace_areas_open = false;
        self.host_pulse_open = false;
        self.workstation_menu = opening.then_some(menu);
        tx.focus(focus, tx.by_keys() || tx.focus_visible());
    }

    pub(crate) fn dismiss_workstation_actions(&mut self, tx: &mut rune::Tx) -> bool {
        let Some(menu) = self.workstation_menu else {
            return false;
        };
        self.toggle_workstation_menu(menu, tx);
        true
    }

    fn hover_workstation_switcher(&mut self, hovered: bool, tx: &mut Tx) {
        if hovered && self.workstation_menu.is_none() {
            if !self.commands.open
                && !self.has_active_confirmation()
                && !self.settings_modal_open()
                && !self.host_pulse_open
            {
                self.workstation_menu = Some(WorkstationMenu::Hover { close_at: None });
            }
        } else {
            self.hover_workstation_menu(hovered, tx);
        }
    }

    fn hover_workstation_menu(&mut self, hovered: bool, tx: &mut Tx) {
        if let Some(WorkstationMenu::Hover { close_at }) = &mut self.workstation_menu {
            *close_at = (!hovered).then_some(self.clock + 0.18);
            if !hovered {
                tx.wake_after(std::time::Duration::from_millis(180));
            }
        }
    }

    pub(crate) fn poll_workstation_menu(&mut self, now: f64) -> bool {
        if matches!(self.workstation_menu, Some(WorkstationMenu::Hover { close_at: Some(deadline) }) if now >= deadline)
        {
            self.workstation_menu = None;
            return true;
        }
        false
    }

    fn connection_action_pending(&self) -> bool {
        self.local_backend.stopping || self.connection.status == ConnectionStatus::Connecting
    }

    fn toggle_embedded_from_status(&mut self, tx: &mut rune::Tx) {
        if self.connection_action_pending() {
            return;
        }
        if self.active_embedded_backend() {
            self.workstation_menu = Some(WorkstationMenu::Folder);
            self.request_stop_embedded_confirmation(tx);
        } else {
            if self.venture.open {
                self.return_to_workstation(tx);
            }
            self.open_workstation_setup_from(Some(WORKSTATION_FOLDER_TOGGLE), tx);
        }
    }

    pub(crate) fn restore_workstation_scroll(&self, tx: &mut rune::Tx) {
        self.workstation_status.restore_scroll(tx);
        self.workstation_activity.restore_scroll(tx);
    }

    /// Show the expanded Connect actions in an effects-disabled fixture.
    pub fn fixture_show_connection_actions(&mut self) {
        if self.fixture {
            self.fixture_select_workstation_folder();
            self.workstation_menu = Some(WorkstationMenu::Connection);
        }
    }
}

pub(crate) fn shows_workstation_status(state: &State) -> bool {
    !state.fixture_catalog
        && !state.showing_gateway_setup_page()
        && state.workspace_route() == crate::workspace_navigation::WorkspaceRoute::Today
}

fn workstation(state: &State, cx: &Cx<State>, kit: &Kit, layers: &mut Vec<El>) -> El {
    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());

    if state.connected() && state.confirm_maintenance_dialog {
        if let Some(confirmation) = &state.maintenance.confirmation {
            let width = cx
                .layout_size("page-content")
                .map(|size| (size[0] - 24.0).clamp(320.0, 520.0))
                .unwrap_or(460.0);
            Dialog::new("maintenance-confirm-dialog", "Build actor search index")
                .open(true)
                .width(width)
                .fit()
                .click_outside(true)
                .on_close(State::close_workstation_index_confirmation)
                .child(rune::col().w_full().px(16.0).pb(16.0).child(
                    crate::backend_views::maintenance_confirmation_content(
                        state,
                        confirmation,
                        false,
                        preferences,
                        kit,
                    ),
                ))
                .build(kit, layers);
        }
    }
    rune::el()
        .key("workstation-status")
        .w_full()
        .h_full()
        .child(crate::workstation_status::view(
            state,
            cx,
            preferences,
            kit,
            assistant_settings_warning(state, preferences, kit),
        ))
}

fn workstation_button(
    button: ActionButton,
    preferences: ViewPreferences,
    kit: &Kit,
    activate: impl Fn(&mut State, &mut rune::Tx) + Copy + 'static,
) -> El {
    button
        .on_press_tx(activate)
        .build(kit, preferences, None)
        .on_key(move |state: &mut State, event, tx| {
            if event.key != Key::Enter || event.mods != Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                activate(state, tx);
            }
            true
        })
}

pub(crate) fn workstation_switcher(state: &State, preferences: ViewPreferences, kit: &Kit) -> El {
    let backend = if state.is_local_backend() {
        "Embedded"
    } else {
        "Distributed"
    };
    let (health, _) = crate::readiness_cards::connect_health(state);
    let folder = state
        .selected_workspace
        .as_ref()
        .and_then(|path| path.file_name())
        .and_then(|name| name.to_str());
    let status = if state.connected()
        || (state.selected_workspace.is_some() && !state.nightly_without_embedded())
    {
        format!("{backend} · {health}")
    } else {
        "Offline".to_owned()
    };
    let expanded = state.workstation_menu.is_some();
    let mut small = kit.ty.small_medium;
    small.size = if state.is_local_backend() { 9. } else { 8. };
    small.line_height = 13.;
    let (word, ink) = if state.local_backend.stopping {
        ("Stopping", theme::hex("#ffd491"))
    } else {
        match state.connection.status {
            ConnectionStatus::Connected => ("Online", theme::hex("#69e3bc")),
            ConnectionStatus::Connecting => ("Linking", theme::hex("#ffd491")),
            ConnectionStatus::Failed(_) | ConnectionStatus::Disconnected => {
                ("Offline", kit.c.text_muted)
            }
        }
    };
    let switcher = rune::col()
        .key(WORKSTATION_FOLDER_TOGGLE)
        .role("button")
        .label("Workstation backend")
        .description(folder.map_or_else(|| status.clone(), |name| format!("{name} · {status}")))
        .expanded(expanded)
        .focusable(true)
        .focus_ring(2.0, 2.0, kit.c.border_focus)
        .size(44.0, 44.0)
        .center()
        .help(format!("Workstation · {status}"))
        .min_w(0.0)
        .radius(12.0)
        .hover(kit.c.layer_03)
        .on_hover_change(State::hover_workstation_switcher)
        .on_press_tx(|state: &mut State, tx| {
            state.toggle_workstation_menu(WorkstationMenu::Folder, tx)
        })
        .on_key(|state: &mut State, event, tx| {
            if event.mods != Mods::default()
                || !(event.key == Key::Enter
                    || matches!(&event.key, Key::Text(text) if text == " "))
            {
                return false;
            }
            if !tx.key_repeat() {
                state.toggle_workstation_menu(WorkstationMenu::Folder, tx);
            }
            true
        })
        .padding(0.)
        .child(
            rune::text(backend)
                .font(small)
                .color(kit.c.text_base)
                .a11y_hidden(),
        )
        .child(rune::text(word).font(small).color(ink).a11y_hidden());
    material::toolbar_action(switcher, preferences)
}

pub(crate) fn workstation_switcher_options(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    use rune_kit::{Button, ButtonVariant};
    state.workstation_menu.map(|_| {
        let power_label = if state.local_backend.stopping {
            "Stopping Embedded"
        } else if state.active_embedded_backend() {
            "Stop Embedded"
        } else {
            "Start Embedded"
        };
        let action = |label| Button::new(label).variant(ButtonVariant::Ghost);
        let panel = rune::col()
            .key("workstation-status-actions")
            .role("group")
            .label("Workstation actions")
            .w_full()
            .padding(4.0)
            .gap(2.0)
            .radius(8.0)
            .focus_return(WORKSTATION_FOLDER_TOGGLE)
            .on_hover_change(State::hover_workstation_menu)
            .child(
                rune::row()
                    .center_y()
                    .px(8.0)
                    .child(
                        rune::col()
                            .grow(1.0)
                            .min_w(0.0)
                            .child(line("Workstation backend", kit))
                            .child(quiet(crate::app::backend_label(state), kit)),
                    )
                    .children(
                        (!state.inbox_is_docked() || state.venture.open)
                            .then(|| crate::app::host_pulse(state, kit, preferences)),
                    ),
            );
        if state.workstation_menu == Some(WorkstationMenu::ConfirmDisconnect) {
            let panel = panel
                .child(quiet(
                    "Disconnect this session? Remote jobs can continue.",
                    kit,
                ))
                .child(
                    action("Cancel")
                        .on_press_tx(|state: &mut State, tx| {
                            state.dismiss_workstation_actions(tx);
                        })
                        .build(kit)
                        .key("cloud-cancel-disconnect"),
                )
                .child(
                    action("Disconnect")
                        .on_press_tx(|state: &mut State, tx| {
                            if state.connected()
                                && !state.is_local_backend()
                                && !state.connection_action_pending()
                            {
                                state.disconnect();
                            }
                            state.workstation_menu = None;
                            tx.focus(WORKSTATION_FOLDER_TOGGLE, tx.by_keys());
                        })
                        .build(kit)
                        .key("cloud-confirm-disconnect"),
                );
            return material::glass(panel, crate::material::GlassSurface::Overlay, preferences);
        }
        let panel = if state.nightly_without_embedded() {
            panel.child(quiet(crate::startup::EMBEDDED_UNAVAILABLE, kit).wrap())
        } else {
            panel
                .child(
                    action("Choose folder")
                        .on_press_tx(|state: &mut State, tx| {
                            if state.venture.open {
                                state.return_to_workstation(tx);
                            }
                            state.open_workstation_setup_from(Some(WORKSTATION_FOLDER_TOGGLE), tx);
                        })
                        .build(kit)
                        .key(CHOOSE_WORKSTATION_FOLDER),
                )
                .child(
                    action(power_label)
                        .disabled(state.connection_action_pending())
                        .on_press_tx(State::toggle_embedded_from_status)
                        .build(kit)
                        .key(CONNECT_EMBEDDED),
                )
        };
        let distributed = state.connected() && !state.is_local_backend();
        let panel = panel.child(
            action(if distributed {
                "Change Distributed endpoint"
            } else {
                "Connect to Distributed"
            })
            .disabled(state.connection_action_pending())
            .on_press_tx(|state: &mut State, tx| {
                state.workstation_menu = None;
                if !state.open_pairing_settings() {
                    if state.venture.open {
                        state.return_to_workstation(tx);
                    }
                    if state.startup.active() {
                        state.open_distributed_setup(tx);
                    } else {
                        state.open_distributed_dialog(tx);
                    }
                }
            })
            .build(kit)
            .key(CONNECT_DISTRIBUTED),
        );
        let panel = panel.children(distributed.then(|| {
            action("Disconnect Distributed")
                .disabled(state.connection_action_pending())
                .on_press_tx(|state: &mut State, tx| {
                    state.workstation_menu = Some(WorkstationMenu::ConfirmDisconnect);
                    tx.focus("cloud-cancel-disconnect", tx.by_keys());
                })
                .build(kit)
                .key(DISCONNECT_DISTRIBUTED)
        }));
        material::glass(panel, crate::material::GlassSurface::Overlay, preferences)
    })
}

pub(crate) fn workstation_connection_diagnostics(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let local = state.is_local_backend();
    if local && state.nightly_without_embedded() {
        return quiet(crate::startup::EMBEDDED_UNAVAILABLE, kit)
            .key("workstation-connection-details")
            .wrap();
    }
    let backend = if local { "Embedded" } else { "Distributed" };
    let transport = if local {
        "IPC"
    } else if state.connection.origin.text.starts_with("https://") {
        "HTTPS"
    } else {
        "HTTP"
    };
    let status = match state.connection.status {
        ConnectionStatus::Connected => "Connected",
        ConnectionStatus::Connecting => "Connecting",
        ConnectionStatus::Failed(_) => "Offline",
        ConnectionStatus::Disconnected => "Disconnected",
    };
    let registration = if state.connected() {
        state.registration.context.as_ref().map_or_else(
            || match state.registration.receipt {
                Load::Pending | Load::Loading => "Registering…",
                Load::Failed(_) => "Registration failed",
                _ => "Unregistered",
            },
            |context| context.registration_id.as_str(),
        )
    } else {
        "Unregistered"
    };
    let registration_value = if state.connected()
        && state.registration.context.is_none()
        && matches!(state.registration.receipt, Load::Pending | Load::Loading)
    {
        ui_components::skeleton_text_value("Registering…", 130.0, StatusTone::Info, preferences)
    } else {
        line(registration, kit).wrap_anywhere()
    };
    let transport_value = if matches!(state.connection.status, ConnectionStatus::Connecting) {
        ui_components::skeleton_text_value("Connecting…", 122.0, StatusTone::Cyan, preferences)
    } else {
        line(format!("{transport} · {status}"), kit)
    };
    let mut details = rune::col()
        .key("workstation-connection-details")
        .role("region")
        .label("Backend connection")
        .w_full()
        .gap(3.0)
        .child(diagnostic_field("Backend", backend, kit))
        .child(diagnostic_row("Transport", transport_value, kit))
        .child(
            diagnostic_row("Registration ID", registration_value, kit)
                .key("workstation-registration-id"),
        );
    if state.connected() {
        let (health, _) = crate::readiness_cards::workstation_health(state);
        let value = if matches!(state.readiness, Load::Pending | Load::Loading) {
            ui_components::skeleton_text_value(health, 116.0, StatusTone::Info, preferences)
        } else {
            line(health, kit)
        };
        details = details.child(diagnostic_row("Health", value, kit));
        if let Some(id) = state
            .connection
            .capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.deployment_id.as_deref())
            .filter(|id| !id.is_empty())
        {
            details = details.child(diagnostic_field("Deployment", id, kit));
        }
        if let Load::Failed(error) = &state.registration.receipt {
            details = details.child(line(error.as_str(), kit).role("alert"));
        }
        if state.registration.context.is_none() && state.can_register() {
            details = details.child(
                ActionButton::new("Retry registration")
                    .key("workstation-register")
                    .finish(MetalFinish::Gunmetal)
                    .on_press(State::ensure_registration)
                    .build(kit, preferences, None),
            );
        }
    }
    if let ConnectionStatus::Failed(error) = &state.connection.status {
        details = details.child(line(error.as_str(), kit).role("alert"));
    }
    details = if local {
        details.child(
            diagnostic_field("State directory", state.local_state_dir_label(), kit)
                .key("workstation-local-state-dir"),
        )
    } else {
        details.child(diagnostic_field(
            "Gateway URL",
            state.connection.origin.text.as_str(),
            kit,
        ))
    };
    rune::col()
        .key("gateway-backend-card")
        .w_full()
        .min_w(0.0)
        .padding(8.0)
        .gap(16.0)
        .child(details)
}

pub(crate) fn workstation_runtime_diagnostics(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
) -> El {
    let runtime = local_runtime_diagnostics(state, preferences, kit);
    let capabilities = state
        .connection
        .capabilities
        .as_ref()
        .filter(|_| state.connected());
    let mut body = rune::col()
        .key("workstation-runtime-card")
        .w_full()
        .min_w(0.0)
        .padding(8.0)
        .gap(16.0)
        .child(heading("Embedded runtime", kit).role("heading"));
    if let Some(capabilities) = capabilities {
        let assessment = assess_local_capabilities(capabilities);
        body = body.child(
            rune::col()
                .key("workstation-advertised-capabilities")
                .w_full()
                .gap(6.0)
                .child(heading("Advertised capabilities", kit).role("heading"))
                .child(diagnostic_field(
                    "API version",
                    capabilities.api_version.to_string(),
                    kit,
                ))
                .child(diagnostic_field(
                    "Build",
                    backend_build_label(capabilities),
                    kit,
                ))
                .child(diagnostic_field(
                    "Features",
                    advertised_features(capabilities),
                    kit,
                ))
                .children(local_capability_warnings(
                    &assessment.warnings,
                    preferences,
                    kit,
                )),
        );
    } else if runtime.is_none() {
        body = body.child(quiet(
            "No Embedded runtime diagnostics have been reported.",
            kit,
        ));
    }
    body.children(runtime)
}

fn diagnostic_field(label: &str, value: impl Into<String>, kit: &Kit) -> El {
    diagnostic_row(label, line(value, kit).wrap_anywhere(), kit)
}

fn diagnostic_row(label: &str, value: El, kit: &Kit) -> El {
    rune::row()
        .w_full()
        .min_w(0.0)
        .min_h(32.0)
        .gap(8.0)
        .px(8.0)
        .py(4.0)
        .center_y()
        .child(quiet(label, kit).w(132.0))
        .child(rune::col().grow(1.0).min_w(0.0).child(value))
}

/// Small, muted unsynced indicator for last-good data whose refresh is out of sync.
/// Distinct from the offline gateway indicator; exposes age/reason on demand via accessibility.
pub(crate) fn unsynced_glyph(key: &str, reason: impl Into<String>, kit: &Kit) -> El {
    let reason = reason.into();
    rune::row()
        .key(key.to_owned())
        .center()
        .w(20.0)
        .h(20.0)
        .radius(999.0)
        .fill(StatusTone::Warn.bg())
        .role("status")
        .label(reason)
        .child(
            rune::icon(&icons::REFRESH, 12.0)
                .color(kit.c.text_muted)
                .a11y_hidden(),
        )
}

pub(crate) fn actor_search_is_background_indexing(state: &State, check: &ReadinessCheck) -> bool {
    check.id == ReadinessCheckId::ActorSearch
        && check.state == ReadinessState::Running
        && state.readiness_check_fresh(check)
        && state.maintenance.pending_reindex.is_none()
        && active_actor_reindex(state).is_none()
        && queued_actor_reindex_id(state).is_none()
        && matches!(&state.readiness, Load::Ready(readiness) if readiness
            .checks
            .iter()
            .any(|check| check.id == ReadinessCheckId::ActorCatalog
                && check.state == ReadinessState::Ready
                && state.readiness_check_fresh(check)))
        && !actor_search_is_paused(check)
}

fn actor_search_is_paused(check: &ReadinessCheck) -> bool {
    let reason = check.reason_code.to_ascii_lowercase();
    reason.contains("pause")
        || reason.contains("paced")
        || check.explanation.to_ascii_lowercase().contains("paused")
}

pub(crate) fn active_actor_reindex(state: &State) -> Option<&crate::backend::ActivityJob> {
    let rows = match &state.backend.jobs {
        Load::Ready(jobs) => jobs.rows.as_slice(),
        _ => &[],
    };
    let selected = match &state.backend.detail {
        Load::Ready(detail) if detail.job.operation == "actor_reindex" => Some(&detail.job),
        _ => None,
    };
    let receipt_detail = state
        .maintenance
        .operation_job(MaintenanceOperation::ReindexActors)
        .and_then(|record| record.detail.as_ref())
        .map(|detail| &detail.job);
    let details = [selected, receipt_detail];
    rows.iter()
        .filter(|job| job.operation == "actor_reindex")
        .filter(|job| {
            !details
                .into_iter()
                .flatten()
                .any(|detail| detail.id == job.id && !crate::backend::job_is_active(&detail.state))
        })
        .chain(details.into_iter().flatten().filter(|detail| {
            !rows
                .iter()
                .any(|row| row.id == detail.id && !crate::backend::job_is_active(&row.state))
        }))
        .find(|job| crate::backend::job_is_active(&job.state))
}

pub(crate) fn queued_actor_reindex_id(state: &State) -> Option<&str> {
    let id = if let Some(record) = state
        .maintenance
        .operation_job(MaintenanceOperation::ReindexActors)
    {
        if record.detail.is_some() {
            return None;
        }
        record.job_id.as_str()
    } else if let Load::Ready(receipt) = &state.maintenance.receipt {
        if receipt.operation != MaintenanceOperation::ReindexActors || receipt.already_completed {
            return None;
        }
        receipt.job_id.as_str()
    } else {
        return None;
    };
    let observed = matches!(&state.backend.jobs, Load::Ready(jobs) if jobs.rows.iter().any(|job| job.id == id))
        || matches!(&state.backend.detail, Load::Ready(detail) if detail.job.id == id);
    (!observed && !id.trim().is_empty()).then_some(id)
}

fn index_state_label(state: IndexState) -> (&'static str, StatusTone) {
    match state {
        IndexState::Ready => ("Search ready", StatusTone::Ok),
        IndexState::Indexing
        | IndexState::Paused
        | IndexState::Throttled
        | IndexState::Stale
        | IndexState::Degraded => ("Index catching up", StatusTone::Warn),
        IndexState::NotBuilt | IndexState::Unavailable | IndexState::Unknown | _ => {
            ("Not built", StatusTone::Warn)
        }
    }
}

mod actors;

pub(crate) fn actors_view(
    state: &State,
    cx: &mut Cx<State>,
    kit: &Kit,
    from_collection: bool,
) -> El {
    const SECTION_MARGIN: f32 = 20.0;
    const MAX_SECTION_WIDTH: f32 = 1046.0;
    const PANE_GAP: f32 = 14.0;

    let preferences = state
        .accessibility
        .for_view(state.fixture, cx.is_reduced_motion());
    let back = from_collection.then(|| {
        ActionButton::new("Back to Studio")
            .key("search-back")
            .icon(&icons::CHEVRON_LEFT)
            .finish(MetalFinish::Gunmetal)
            .on_press_tx(State::return_from_actor_catalog)
            .build(kit, preferences, None)
    });
    let browsing = matches!(state.brain.results, Load::Idle);
    let page_width = cx.layout_size("page-content").map_or(440.0, |size| size[0]);
    let width = (page_width - 2.0 * SECTION_MARGIN).clamp(0.0, MAX_SECTION_WIDTH);
    let compact = (page_width < 810.0).then_some((width - 64.0).max(0.0));
    let graph_open =
        state.brain.showing_detail && state.brain_facet == crate::app::DossierFacet::Associations;
    let header = rune::row()
        .w_full()
        .center_y()
        .gap(8.0)
        .flex_wrap()
        .children(back)
        .child(
            rune::col()
                .grow(1.0)
                // Wrap the actions before the heading gets squeezed into a tall column.
                .min_w(if compact.is_some() { 180.0 } else { 0.0 })
                .gap(3.0)
                .child(task_heading("Actors", kit))
                .child(quiet(
                    "Search the scoped actor catalog and inspect related evidence.",
                    kit,
                )),
        )
        .children(browsing.then(|| {
            ActionButton::new("Refresh records")
                .key("actor-catalog-refresh")
                .icon(&icons::REFRESH)
                .finish(MetalFinish::Gunmetal)
                .busy(state.actor_catalog.busy && state.actor_catalog.refreshing)
                .disabled(state.actor_catalog.busy)
                .on_press_tx(State::refresh_actor_catalog)
                .build(kit, preferences, None)
        }))
        .children(state.analysis_supported().then(|| {
            crate::analysis_views::source_analyze(
                fleetworks_contracts::analysis::DatasetKey::Actors,
                "analysis-actors-analyze",
                preferences,
                kit,
            )
        }))
        .children(state.permission(Permission::MaintainBackend).then(|| {
            ActionButton::new("Actor maintenance")
                .key("actors-maintenance")
                .finish(MetalFinish::Gunmetal)
                .on_press_tx(|state: &mut State, tx| {
                    if state.connected() && state.permission(Permission::MaintainBackend) {
                        state.navigate_destination(Page::Seed, tx);
                    }
                })
                .build(kit, preferences, None)
        }));
    let mut search = TextInput::new(&state.brain.query)
        .label("Search actors")
        .placeholder("Search actors")
        .width(None)
        .height(46.0)
        .text_style(kit.ty.body)
        .leading_icon(kit.glyph.search)
        .on_edit(|state: &mut State| &mut state.brain.query)
        .on_change(|state: &mut State, tx| state.query_edited(tx))
        .on_key(|state: &mut State, event, tx| state.search_key(event, tx.key_repeat()))
        .on_submit(|state: &mut State, _| state.search_now());
    if let Load::Ready(response) = &state.brain.results {
        if response.index.state == IndexState::Ready
            && !response.truncated
            && state.brain.showing_detail
            && (!graph_open || compact.is_some())
        {
            let count = response.rows.len();
            let label = if count == 1 { "match" } else { "matches" };
            search = search.trailing(quiet(format!("{count} {label}"), kit).pr(8.0));
        }
    }
    let search = search
        .build(kit)
        .radius(11.0)
        .border(1.0, kit.c.border_muted)
        .key(crate::search_catalog::ACTOR_SEARCH);
    let records = if browsing {
        actor_catalog_records(state, preferences, kit, compact)
    } else {
        actor_search_results(state, preferences, kit, compact)
    };
    let rows = actors::loaded(state);
    let results = if !state.brain.showing_detail && !rows.is_empty() {
        rune::col()
            .gap(4.0)
            .child(quiet(format!("{} loaded", rows.len()), kit).role("status"))
            .child(
                Collapsible::new("Coverage details", state.brain.coverage_open)
                    .ghost()
                    .child(
                        rune::col()
                            .w_full()
                            .gap(8.0)
                            .children(actors::types_overview(rows, kit))
                            .child(actors::coverage(state, kit)),
                    )
                    .on_toggle(|state: &mut State| {
                        state.brain.coverage_open = !state.brain.coverage_open;
                    })
                    .build(kit),
            )
            .children(compact.is_none().then(|| actors::directory_header(kit)))
            .child(records)
    } else {
        records
    };
    let scrolled = Rc::new(Cell::new(false));
    let offset = Rc::clone(&scrolled);
    let list = scroll(
        results.key("actor-results"),
        crate::search_catalog::ACTOR_CATALOG_SCROLL,
    )
    .on_scroll_offset(move |position| offset.set(position.offset[1] > 0.0))
    .on_at_bottom(move |state: &mut State, at_bottom| {
        // A page that fits may start at the bottom. It still offers Load more.
        if browsing && at_bottom && scrolled.get() && state.actor_catalog.continue_automatically() {
            state.load_actor_catalog();
        }
    });
    let body = if compact.is_some() || !state.brain.showing_detail {
        list
    } else {
        let rail_width = (width * 0.27).clamp(220.0, 282.0);
        let pane = dossier(
            state,
            preferences,
            kit,
            (width - rail_width - PANE_GAP - 40.0).max(0.0),
            false,
        );
        let surface = |key| {
            rune::col()
                .key(key)
                .h_full()
                .min_h(0.0)
                .radius(16.0)
                .fill(kit.c.surface_base)
                .border(1.0, kit.c.border_muted)
        };
        rune::row()
            .w_full()
            .min_h(0.0)
            .grow(1.0)
            .gap(PANE_GAP)
            .child(
                surface("actor-catalog-pane")
                    .w(rail_width)
                    .child(list)
                    .children(graph_open.then(|| {
                        quiet(
                            format!("{} loaded", count_label(rows.len() as u64, "record")),
                            kit,
                        )
                        .key("actor-catalog-count")
                        .role("status")
                        .padding(16.0)
                    })),
            )
            .child(
                surface("actor-detail-pane")
                    .grow(1.0)
                    .min_w(0.0)
                    .child(scroll(rune::col().child(pane), "actor-studio-scroll")),
            )
    };
    // Carry the screen's allocated height through the centered wrapper to the scroll view.
    rune::col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(SECTION_MARGIN)
        .pt(12.0)
        .pb(SECTION_MARGIN)
        .child(
            rune::col()
                .w_full()
                .max_w(MAX_SECTION_WIDTH)
                .grow(1.0)
                .min_h(0.0)
                .self_center()
                .gap(PANE_GAP)
                .child(header)
                .child(search)
                .children(actor_seed_notice(state, preferences, kit))
                .child(body),
        )
}

pub(crate) fn actor_seed_notice(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
) -> Option<El> {
    let check = crate::startup_checks::scoped_readiness(state)?
        .checks
        .iter()
        .find(|check| check.id == ReadinessCheckId::ActorCatalog)?;
    if !state.readiness_check_fresh(check) {
        return None;
    }
    let message = match check.reason_code.as_str() {
        "database_seed_paused" => "Actor seeding is paused. Records may be incomplete.",
        "database_seed_running" => "Actor seeding is in progress. Records may be incomplete.",
        _ => return None,
    };
    Some(
        rune::row()
            .key("actor-seed-notice")
            .gap(6.0)
            .flex_wrap()
            .center_y()
            .child(quiet(message, kit).role("status").wrap())
            .child(
                ActionButton::new("View Jobs")
                    .key("actor-seed-jobs")
                    .finish(MetalFinish::Gunmetal)
                    .on_press_tx(|state: &mut State, tx| state.navigate_destination(Page::Jobs, tx))
                    .build(kit, preferences, None),
            ),
    )
}

fn actor_search_results(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
    compact: Option<f32>,
) -> El {
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let mut list = rune::col().w_full().gap(8.0);
    match &state.brain.results {
        Load::Idle => {}
        Load::Pending | Load::Loading => {
            // Debounce and the first fetch share one results-shaped skeleton: no narration, no
            // layout change when the request starts.
            list = list.child(ui_components::skeleton_actor_results(preferences, kit));
        }
        Load::Failed(error) => {
            list = list.child(
                rune::col()
                    .gap(8.0)
                    .child(line(error.clone(), kit).key("search-error").role("alert"))
                    .child(actors::browse(preferences, kit))
                    .child(
                        ActionButton::new("Retry search")
                            .key("search-retry")
                            .icon(&icons::REFRESH)
                            .finish(MetalFinish::Gunmetal)
                            .disabled(
                                !state.search_available()
                                    || state.brain.query.text.trim().is_empty(),
                            )
                            .on_press(|state: &mut State| state.search_now())
                            .build(kit, preferences, pointer_ref),
                    ),
            );
        }
        Load::Ready(response) => {
            let current = response.index.state == IndexState::Ready;
            if !current {
                let (index_label, index_tone) = index_state_label(response.index.state);
                list = list.child(
                    ui_components::status_pill(index_label, Some(&icons::ALERT), index_tone, kit)
                        .label(format!("{index_label} ({})", response.index.state))
                        .key("index-status"),
                );
            }
            if response.rows.is_empty() && current {
                list = list.child(
                    empty_workspace(
                        &icons::PERSON,
                        "No matching actors.",
                        "Try another name or clear the search.",
                        kit,
                    )
                    .key("search-empty"),
                );
            }
            for (index, hit) in response.rows.iter().enumerate() {
                list = list.child(actor_record(
                    state,
                    hit,
                    Some(index),
                    preferences,
                    kit,
                    compact,
                ));
            }
            if !current || response.rows.is_empty() {
                list = list.child(actors::browse(preferences, kit));
            }
            if response.truncated {
                list = list.child(quiet(
                    "Results are bounded. Refine the search to narrow matches.",
                    kit,
                ));
            }
        }
    }
    list
}

fn actor_record(
    state: &State,
    hit: &fleetworks_contracts::search::ActorSearchHit,
    index: Option<usize>,
    preferences: ViewPreferences,
    kit: &Kit,
    compact: Option<f32>,
) -> El {
    let expanded = state.brain.showing_detail
        && state.brain.selected_actor.as_deref() == Some(hit.actor_id.as_str());
    let selected = expanded || (index.is_some() && state.brain.highlighted == index);
    let id = hit.actor_id.clone();
    let key_id = id.clone();
    let directory = compact.is_none() && !state.brain.showing_detail;
    let split = compact.is_none() && state.brain.showing_detail;
    let tile = rune::row()
        .w_full()
        .min_h(if split { 68.0 } else { 0.0 })
        .padding(8.0)
        .gap(8.0)
        .center_y()
        .radius(9.0)
        .fill(if selected {
            StatusTone::Cyan.bg()
        } else if split {
            kit.c.layer_02
        } else {
            rune::Color::TRANSPARENT
        })
        .border(
            if split { 1.0 } else { 0.0 },
            if selected {
                StatusTone::Cyan.border()
            } else {
                kit.c.border_muted
            },
        )
        .hover(kit.c.hover)
        .child(ui_components::status_dot(
            if selected {
                StatusTone::Accent
            } else {
                StatusTone::Violet
            },
            preferences,
        ))
        .child(actors::directory_entry(hit, directory, kit))
        .child(
            rune::icon(
                if expanded {
                    &icons::CHEVRON_DOWN
                } else {
                    &icons::CHEVRON_RIGHT
                },
                14.0,
            )
            .color(kit.c.icon_muted)
            .a11y_hidden(),
        )
        .key(format!("actor-hit-{}", hit.actor_id))
        .role("button")
        .description(if hit.countries.is_empty() {
            "Countries unavailable".to_owned()
        } else {
            format!("Countries listed · {}", hit.countries.join(" · "))
        })
        .label(
            match hit
                .actor_type
                .as_deref()
                .filter(|value| !value.trim().is_empty())
            {
                Some(kind) => format!("{} · {kind} · {}", hit.label, hit.actor_id),
                None => format!("{} · {}", hit.label, hit.actor_id),
            },
        )
        .help(format!("Actor ID · {}", hit.actor_id))
        .expanded(expanded)
        .focusable(true)
        .focus_ring(2.0, 2.0, theme::hex(theme::ACCENT_HIGHLIGHT))
        .press(theme::hex(theme::SELECTION_SURFACE))
        .on_press_tx(move |state: &mut State, tx| {
            state.toggle_actor_record(id.clone(), index);
            tx.scroll_to_y("actor-studio-scroll", 0.0);
        })
        .on_key(move |state: &mut State, event, tx| {
            if event.key == rune::Key::Enter && event.mods == rune::Mods::default() {
                if !tx.key_repeat() {
                    state.toggle_actor_record(key_id.clone(), index);
                    tx.scroll_to_y("actor-studio-scroll", 0.0);
                }
                true
            } else {
                false
            }
        });
    let mut record = rune::col()
        .key(format!("actor-record-{}", hit.actor_id))
        .w_full()
        .gap(8.0)
        .child(tile);
    if let Some(width) = compact.filter(|_| expanded) {
        record = record.child(
            rune::col()
                .w_full()
                .padding(12.0)
                .radius(12.0)
                .fill(kit.c.surface_base)
                .border(1.0, kit.c.border_muted)
                .child(dossier(state, preferences, kit, width, true)),
        );
    }
    record
}

fn actor_catalog_records(
    state: &State,
    preferences: ViewPreferences,
    kit: &Kit,
    compact: Option<f32>,
) -> El {
    let catalog = &state.actor_catalog;
    let mut list = rune::col().w_full().gap(8.0);
    for hit in &catalog.rows {
        list = list.child(actor_record(state, hit, None, preferences, kit, compact));
    }
    if let Some(error) = &catalog.error {
        list = list.child(line(error, kit).role("alert"));
    } else if catalog.busy && catalog.rows.is_empty() {
        return list.child(ui_components::skeleton_actor_results(preferences, kit));
    } else if catalog.rows.is_empty() {
        return list.child(empty_workspace(
            &icons::SEED,
            "No actors in the catalog.",
            if crate::readiness_cards::can_seed_actor_catalog(state) {
                "Use Seed actors in the header to add records."
            } else {
                ""
            },
            kit,
        ));
    }
    if catalog.refreshing {
        return list;
    }
    if catalog.at_limit() && catalog.next.is_some() {
        return list.child(quiet(
            "Browse limit reached. Use Search to find a specific actor.",
            kit,
        ));
    }
    if catalog.busy || catalog.next.is_some() || catalog.error.is_some() {
        list = list.child(
            ActionButton::new(if catalog.error.is_some() {
                "Retry"
            } else {
                "Load more"
            })
            .key("actor-catalog-more")
            .finish(MetalFinish::Gunmetal)
            .busy(catalog.busy)
            .disabled(catalog.busy)
            .on_press(State::load_actor_catalog)
            .build(kit, preferences, None),
        );
    }
    list
}

fn dossier(state: &State, preferences: ViewPreferences, kit: &Kit, width: f32, inline: bool) -> El {
    let pointer_ref = (!preferences.matte()).then_some(&state.pointer_offset);
    let body = match &state.brain.dossier {
        Load::Idle => quiet("Select an actor to open their dossier.", kit).role("status"),
        Load::Pending | Load::Loading => ui_components::skeleton_dossier(preferences, kit),
        Load::Failed(error) => rune::col()
            .gap(8.0)
            .child(line(error.clone(), kit).key("dossier-error").role("alert"))
            .child(
                ActionButton::new("Retry dossier")
                    .key("dossier-retry")
                    .finish(MetalFinish::Gunmetal)
                    .on_press(|state: &mut State| {
                        state.retry_dossier();
                    })
                    .build(kit, preferences, pointer_ref),
            ),
        Load::Ready(actor) => actors::detail(state, actor, width, inline, preferences, kit),
    };
    rune::col()
        .key("actor-dossier")
        .w_full()
        .transition(crate::app::surface_transition(
            preferences.reduced_motion,
            Transition::offset(0.0, -4.0),
        ))
        // The disclosure owns the entrance. Loading and resolved content share its position.
        .instant_changes()
        .child(body.w_full())
}

#[cfg(test)]
mod tests {
    use fleetworks_contracts::pairing::PairingChallenge;
    use fleetworks_contracts::readiness::ReadinessCheckId;
    use fleetworks_contracts::readiness::ReadinessState;
    use rune::Env;
    use rune::Key;
    use rune::KeyEvent;
    use rune::Mods;
    use rune::Runtime;

    use crate::app;
    use crate::app::Intent;
    use crate::app::Load;
    use crate::app::Page;
    use crate::app::State;
    use crate::pairing::PairingFailure;
    use crate::pairing::PairingStage;

    use crate::search_catalog::ACTOR_CATALOG_TRIGGER;
    use crate::search_catalog::ACTOR_SEARCH;

    fn runtime(page: Page, setup: bool, size: (f32, f32)) -> Runtime<State> {
        let mut state = State::fixture();
        state.page = page;
        state.setup_gateway = setup;
        let mut runtime = Runtime::new(
            state,
            app::view,
            size,
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        runtime
    }

    #[test]
    fn actor_search_starts_inside_the_catalog_opened_from_the_keyboard() {
        let mut state = crate::tests::registered_fixture();
        state.page = Page::Brain;
        let mut runtime = Runtime::new(
            state,
            app::view,
            (640.0, 480.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.reduced_motion = true;
        runtime.frame(0.0);
        assert!(runtime.find(ACTOR_SEARCH).is_none());
        assert!(runtime.find(ACTOR_CATALOG_TRIGGER).is_some());
        assert!(!runtime
            .accessibility_json()
            .to_string()
            .contains("Browse by date"));

        runtime.update(|_, tx| tx.focus(ACTOR_CATALOG_TRIGGER, true));
        runtime.frame(0.02);
        assert!(runtime.elements().iter().any(|element| {
            element.key.as_deref() == Some(ACTOR_CATALOG_TRIGGER) && element.focused
        }));
        runtime.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        runtime.frame(0.02);
        assert!(runtime.state.actor_catalog_open);
        assert!(runtime.find(ACTOR_SEARCH).is_some());
        assert!(runtime.find("search-category-results").is_some());
    }

    #[test]
    fn today_discloses_activity_and_keeps_workstation_setup_reachable_at_both_sizes() {
        use crate::workspace_navigation::WorkspaceRoute;

        for size in [(1180.0, 780.0), (640.0, 480.0)] {
            let mut offline = runtime(Page::Workstation, false, size);
            offline.set_system_reduced_motion(true);
            let mut clock = 0.05;
            offline.frame(clock);
            assert_eq!(offline.state.workspace_route(), WorkspaceRoute::Today);
            let tree = offline.accessibility_json().to_string();
            assert!(tree.contains("Health · Backend offline"));
            assert!(!tree.contains("Workstation activity: registration required"));
            assert!(!tree.contains("Permitted shared backend reads"));
            assert!(offline.find("workstation-health-card").is_some());
            assert!(offline.find("today-setup").is_some());
            for key in [
                "workstation-active-work",
                "workstation-attention",
                "workstation-activity-toggle",
                "workstation-activity",
                "backend-readiness-checks",
                "gateway-backend-card",
                "workstation-services",
                "workstation-jobs-counts",
                "readiness-status-table",
                "gateway-origin",
                "gateway-token-file",
                "disconnect",
                "workspace-create",
                "dataset-upload",
                "sidebar-context-footer",
                "nav-seed",
            ] {
                assert!(
                    offline.find(key).is_none(),
                    "{key} stays out of offline Today"
                );
            }
            click_within(&mut offline, "today-setup", size, &mut clock);
            assert!(offline.state.startup.active());
            assert!(offline.state.intents.is_empty());
            offline.update(|state, tx| assert!(state.dismiss_workstation_setup(tx)));
            clock += 1.0 / 60.0;
            offline.frame(clock);
            assert!(offline.elements().iter().any(|element| {
                element.key.as_deref() == Some("today-setup")
                    && element.focused
                    && element.visible == element.rect
            }));
            let mut offline = runtime(Page::Workstation, false, size);
            offline.set_system_reduced_motion(true);
            offline.frame(0.0);
            offline.frame(clock);
            click_within(
                &mut offline,
                super::WORKSTATION_FOLDER_TOGGLE,
                size,
                &mut clock,
            );
            assert!(offline.find("workstation-folder-choose").is_some());
            assert!(offline.find("workstation-status-actions").is_some());
            assert!(
                offline.state.intents.is_empty(),
                "disclosure does not submit work"
            );

            let guarded = runtime(Page::Brain, false, size);
            assert_eq!(guarded.state.workspace_route(), WorkspaceRoute::Studio);
            assert!(guarded.find("workspace-unavailable").is_some());
            assert!(guarded.find("nav-bbk").is_none());
            assert!(guarded.find("nav-vigil").is_none());
            assert!(guarded.state.intents.is_empty());

            let mut connected = Runtime::new(
                crate::tests::registered_fixture(),
                app::view,
                size,
                Env::new(true, 1.0),
            );
            connected.set_system_reduced_motion(true);
            connected.frame(0.0);
            clock = 0.05;
            connected.frame(clock);
            for key in [
                "gateway-backend-card",
                "workstation-registration-id",
                "workstation-services",
                "workstation-jobs-counts",
                "host-resources-card",
            ] {
                assert!(connected.find(key).is_none(), "{key} stays outside Today");
            }
            assert!(connected.find("toolbar-telemetry").is_none());
            connected.update(|state, _| state.navigate(Page::Brain));
            clock += 1.0 / 60.0;
            connected.frame(clock);
            assert!(connected.find(super::WORKSTATION_FOLDER_TOGGLE).is_some());
            assert!(connected.find("nav-today").is_some());
            click_within(&mut connected, "nav-today", size, &mut clock);
            assert_eq!(connected.state.workspace_route(), WorkspaceRoute::Today);

            click_within(
                &mut connected,
                "open-workstation-settings",
                size,
                &mut clock,
            );
            assert!(connected.find("gateway-backend-card").is_some());
            let diagnostics_tree = connected.accessibility_json().to_string();
            for label in [
                "Backend connection",
                "Registration ID",
                "synthetic-registration",
                "Deployment",
                "synthetic-deployment",
                "Gateway URL",
            ] {
                assert!(
                    diagnostics_tree.contains(label),
                    "missing {label} at {size:?}"
                );
            }
            assert!(connected.find("workstation-stop-local-backend").is_none());
        }
    }

    #[test]
    fn setup_has_url_and_pairing_progress_without_credential_picker_or_pre_auth_noise() {
        let runtime = runtime(Page::Workstation, true, (1180.0, 780.0));
        let tree = runtime.accessibility_json().to_string();
        assert!(runtime.find("gateway-origin").is_some());
        assert!(runtime.find("connect").is_some());
        assert!(tree.contains("Gateway access"));
        assert!(!tree.contains("Workstation registration unavailable"));
        for key in [
            "gateway-token-file",
            "disconnect",
            "workspace-create-name",
            "profile-save",
            "registration-ensure",
        ] {
            assert!(runtime.find(key).is_none(), "unlisted setup control {key}");
        }
        assert!(runtime.state.intents.is_empty());
    }

    fn pairing_runtime(stage: PairingStage, size: (f32, f32)) -> Runtime<State> {
        let mut state = State::fixture();
        state.setup_gateway = true;
        state.pairing.fixture_enabled = true;
        state.pairing.stage = stage;
        state.connection.origin = rune::TextEdit::new("https://gateway.example.test");
        state.connection.token_file = rune::TextEdit::new("/fixture/private-token-reference");
        state.configuration.account_api_key =
            rune::TextEdit::new("synthetic-hidden-provider-secret");
        state.registration.receipt =
            crate::app::Load::Failed("synthetic pre-auth registration details".into());
        state.readiness = crate::app::Load::Failed("synthetic pre-auth readiness details".into());
        let mut runtime = Runtime::new(
            state,
            app::view,
            size,
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.reduced_motion = true;
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        runtime
    }

    #[test]
    fn distributed_setup_cards_let_the_canvas_through_with_an_opaque_fallback() {
        use crate::accessibility::FixtureAccessibility;

        let mut runtime = pairing_runtime(PairingStage::Idle, (640.0, 480.0));
        runtime.set_system_reduced_motion(true);
        runtime.frame(0.02);
        let card_keys = ["gateway-url-card", "pairing-status-card"];
        let surfaces = |runtime: &Runtime<State>| {
            let elements = runtime.elements();
            card_keys.map(|key| {
                let card = elements
                    .iter()
                    .find(|element| element.key.as_deref() == Some(key))
                    .expect("setup card");
                assert_eq!(card.opacity, 1.0);
                (card.rect, card.fill.a)
            })
        };
        let glass = surfaces(&runtime);
        assert!(
            glass.iter().all(|(_, alpha)| (0.70..=0.74).contains(alpha)),
            "Both cards should retain the readable glass tint over the canvas: {glass:?}"
        );
        let tree = runtime.accessibility_json();

        runtime.update(|state, _| {
            state.accessibility.fixture_override = Some(FixtureAccessibility {
                reduced_transparency: true,
                ..Default::default()
            });
        });
        runtime.frame(0.5);
        assert_eq!(surfaces(&runtime), glass.map(|(rect, _)| (rect, 1.0)));
        assert_eq!(runtime.accessibility_json(), tree);
    }

    fn assert_setup_visible(runtime: &Runtime<State>, key: &str) {
        let (rect, _) = runtime.presented(key).expect("production pairing element");
        let ([left, top, width, height], _) = runtime
            .presented("gateway-setup-body")
            .expect("actual setup viewport");
        assert!(
            rect[0] >= left
                && rect[0] + rect[2] <= left + width
                && rect[1] >= top
                && rect[1] + rect[3] <= top + height,
            "{key} at {rect:?} must fit in the setup viewport without scrolling",
        );
    }

    fn click(runtime: &mut Runtime<State>, key: &str, clock: &mut f64) {
        runtime.update(|_, tx| tx.scroll_into_view(key));
        *clock += 1.0 / 60.0;
        runtime.frame(*clock);
        let (x, y) = runtime
            .find(key)
            .unwrap_or_else(|| panic!("production pairing control {key}"));
        let ([left, top, width, height], _) = runtime
            .presented("gateway-setup-body")
            .expect("actual setup viewport");
        assert!(
            x >= left && x <= left + width && y >= top && y <= top + height,
            "{key} must be inside its actual scroll viewport before pointer input"
        );
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        *clock += 1.0 / 60.0;
        runtime.frame(*clock);
    }

    fn assert_pre_auth_is_private(runtime: &Runtime<State>) {
        let tree = runtime.accessibility_json().to_string();
        for private in [
            "/fixture/private-token-reference",
            "synthetic-hidden-provider-secret",
            "synthetic pre-auth registration details",
            "synthetic pre-auth readiness details",
        ] {
            assert!(!tree.contains(private), "setup must not announce {private}");
        }
        for key in [
            "gateway-token-file",
            "registration-ensure",
            "connect-id",
            "gateway-setup-done",
        ] {
            assert!(
                runtime.find(key).is_none(),
                "pre-auth control/details {key} cannot appear"
            );
        }
    }

    #[test]
    fn pairing_connect_uses_real_control_without_network_keychain_or_duplicate_start() {
        for size in [(1180.0, 780.0), (640.0, 480.0)] {
            let mut runtime = pairing_runtime(PairingStage::Idle, size);
            runtime.poll = app::spec().poll;
            assert_pre_auth_is_private(&runtime);
            assert!(runtime.state.intents.is_empty());
            let mut clock = 0.0;
            click(&mut runtime, "connect", &mut clock);
            assert!(runtime.state.intents.contains(&Intent::PairingConnect));
            assert!(
                !runtime.state.intents.contains(&Intent::Connect),
                "URL-only setup uses the pairing path"
            );
            assert!(matches!(
                runtime.state.pairing.stage,
                PairingStage::Working(_)
            ));
            assert!(runtime.find("pairing-progress").is_some());
            if size.1 == 480.0 {
                clock += 1.0 / 60.0;
                runtime.frame(clock);
                assert_setup_visible(&runtime, "pairing-progress");
                assert_setup_visible(&runtime, "pairing-current-origin");
            }
            assert!(
                runtime.find("connect").is_none(),
                "working state cannot submit another start"
            );
            assert_pre_auth_is_private(&runtime);
        }
    }

    #[test]
    fn pending_approval_is_selectable_and_change_url_fences_old_progress_before_edit() {
        let challenge = PairingChallenge {
            pairing_id: "synthetic-pairing-request-0001".into(),
            approval_code: "SYNTHETICAPPROVALCODE0001".into(),
            expires_at_ms: 1_900_000_000_000,
            poll_after_ms: 1500,
        };
        let mut runtime = pairing_runtime(PairingStage::Waiting(challenge.clone()), (640.0, 480.0));
        runtime.poll = app::spec().poll;
        assert_pre_auth_is_private(&runtime);
        let tree = runtime.accessibility_json().to_string();
        assert!(tree.contains(&challenge.approval_code) && tree.contains(&challenge.pairing_id));
        assert!(tree.contains("Gateway URL · https://gateway.example.test"));
        for key in [
            "pairing-current-origin",
            "pairing-waiting",
            "pairing-approval-code",
            "pairing-request-id",
        ] {
            assert_setup_visible(&runtime, key);
        }
        let code = runtime
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("pairing-approval-code"))
            .expect("actual approval code");
        assert_eq!(code.text.as_deref(), Some(challenge.approval_code.as_str()));
        let mut clock = 0.0;
        click(&mut runtime, "pairing-approval-code", &mut clock);
        runtime.key(KeyEvent {
            key: Key::Command('a'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        clock += 1.0 / 60.0;
        runtime.frame(clock);
        assert!(
            runtime
                .selected_text()
                .is_some_and(|text| text.contains(&challenge.approval_code)),
            "the actual approval code must be selectable for sharing"
        );
        click(&mut runtime, "pairing-copy-code", &mut clock);
        assert_eq!(
            runtime.state.pairing.stage,
            PairingStage::Waiting(challenge)
        );
        assert!(runtime.state.intents.is_empty());
        let epoch = runtime.state.connection.epoch;
        click(&mut runtime, "pairing-change-origin", &mut clock);
        assert_eq!(runtime.state.pairing.stage, PairingStage::Idle);
        assert!(
            runtime.state.connection.epoch > epoch,
            "changing destination fences old callbacks"
        );
        assert!(runtime.find("pairing-approval-code").is_none());
        clock += 1.0 / 60.0;
        runtime.frame(clock);
        assert_setup_visible(&runtime, "gateway-origin");
        assert!(runtime.elements().iter().any(|element| {
            element.focused && element.path.ends_with("gateway-origin/value/input")
        }));
        runtime.key(KeyEvent {
            key: Key::Command('a'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        runtime.paste("https://another-gateway.example.test");
        clock += 1.0 / 60.0;
        runtime.frame(clock);
        assert_eq!(
            runtime.state.connection.origin.text,
            "https://another-gateway.example.test"
        );
        assert_eq!(runtime.state.pairing.stage, PairingStage::Idle);
        assert!(
            !runtime
                .state
                .intents
                .iter()
                .any(|intent| matches!(intent, Intent::PairingConnect | Intent::PairingRestart)),
            "editing URL alone cannot send a pairing request"
        );
    }

    #[test]
    fn pending_approval_can_request_a_new_pairing_from_the_waiting_screen() {
        let challenge = PairingChallenge {
            pairing_id: "synthetic-pairing-request-0001".into(),
            approval_code: "SYNTHETICAPPROVALCODE0001".into(),
            expires_at_ms: 1_900_000_000_000,
            poll_after_ms: 1500,
        };
        let mut runtime = pairing_runtime(PairingStage::Waiting(challenge), (640.0, 480.0));
        let mut clock = 0.0;
        click(&mut runtime, "pairing-restart-waiting", &mut clock);
        assert!(runtime.state.intents.contains(&Intent::PairingRestart));
        assert!(matches!(
            runtime.state.pairing.stage,
            PairingStage::Working(_)
        ));
        assert!(runtime.find("pairing-approval-code").is_none());
    }

    #[test]
    fn actionable_pairing_failures_retry_or_request_new_approval_through_real_controls() {
        for failure in [
            PairingFailure::InvalidOrigin,
            PairingFailure::KeychainMissing,
            PairingFailure::KeychainDenied,
            PairingFailure::KeychainUnavailable,
            PairingFailure::SessionEnded,
            PairingFailure::CatalogUnavailable,
            PairingFailure::Network,
            PairingFailure::GatewayUnavailable,
            PairingFailure::Authentication,
            PairingFailure::Unsupported,
            PairingFailure::Denied,
            PairingFailure::Expired,
        ] {
            let mut runtime = pairing_runtime(PairingStage::Failed(failure), (1180.0, 780.0));
            assert_pre_auth_is_private(&runtime);
            assert!(runtime
                .accessibility_json()
                .to_string()
                .contains(failure.message()));
            let restart = matches!(
                failure,
                PairingFailure::KeychainMissing
                    | PairingFailure::SessionEnded
                    | PairingFailure::Authentication
                    | PairingFailure::Denied
                    | PairingFailure::Expired
            );
            let mut clock = 0.0;
            click(
                &mut runtime,
                if restart {
                    "pairing-restart"
                } else {
                    "connect"
                },
                &mut clock,
            );
            assert!(runtime.state.intents.contains(if restart {
                &Intent::PairingRestart
            } else {
                &Intent::PairingConnect
            }));
            assert!(matches!(
                runtime.state.pairing.stage,
                PairingStage::Working(_)
            ));
            assert_pre_auth_is_private(&runtime);
        }
    }

    #[test]
    fn pairing_can_explicitly_start_a_session_after_keyring_failure() {
        use fleetworks_workstation::native::CredentialStorage;

        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut runtime = pairing_runtime(
                PairingStage::Failed(PairingFailure::KeychainUnavailable),
                size,
            );
            assert_pre_auth_is_private(&runtime);
            if size.1 == 480.0 {
                assert_setup_visible(&runtime, "pairing-failure");
                assert_setup_visible(&runtime, "pairing-session-only");
            } else {
                assert!(runtime.find("pairing-current-origin").is_none());
            }
            assert_eq!(
                runtime.state.pairing.storage_mode,
                CredentialStorage::SystemKeyring
            );
            assert!(runtime.state.intents.is_empty());
            let mut clock = 0.0;
            click(&mut runtime, "pairing-session-only", &mut clock);
            assert_eq!(
                runtime.state.pairing.storage_mode,
                CredentialStorage::SessionOnly
            );
            assert!(runtime.state.intents.contains(&Intent::PairingSessionOnly));
            assert!(matches!(
                runtime.state.pairing.stage,
                PairingStage::Working(_)
            ));
            assert!(runtime.find("pairing-session-only").is_none());
            assert_pre_auth_is_private(&runtime);
        }
    }

    #[test]
    fn authenticated_pair_shows_registration_and_done_without_restarting_pairing() {
        let mut runtime = pairing_runtime(PairingStage::Connected, (1180.0, 780.0));
        runtime.update(|state, _| {
            state.connection.status = crate::connection::ConnectionStatus::Connected;
            let receipt = fleetworks_contracts::connect::RegistrationReceipt::new(
                "synthetic-deployment".into(),
                "synthetic-workstation".into(),
                "synthetic-registration".into(),
                None,
                1,
            );
            state.registration.context = Some(
                fleetworks_contracts::context::RegisteredContext::new(
                    receipt.clone(),
                    1,
                    1,
                    "synthetic-config".into(),
                    "synthetic-access".into(),
                )
                .expect("authenticated synthetic context"),
            );
            state.registration.receipt = crate::app::Load::Ready(receipt);
            state.readiness = crate::app::Load::Idle;
        });
        runtime.frame(1.0 / 60.0);
        assert!(runtime.find("workstation-registered").is_some());
        assert!(runtime.find("connect-id").is_none());
        let tree = runtime.accessibility_json().to_string();
        assert!(!tree.contains("Connect ID"));
        assert!(runtime.find("connect").is_none());
        let mut clock = 1.0 / 60.0;
        click(&mut runtime, "gateway-setup-done", &mut clock);
        assert!(!runtime.state.setup_gateway);
        assert!(
            runtime.state.intents.is_empty(),
            "Done only changes the displayed destination"
        );
    }

    #[test]
    fn maintained_destinations_do_not_render_retired_administration_controls() {
        for page in Page::ALL {
            let runtime = runtime(page, false, (1180.0, 780.0));
            for key in [
                "article-day",
                "article-category",
                "article-search",
                "tool-inputs",
                "dataset-choose-actors",
                "dataset-upload",
                "jobs-workspace-scope",
                "activity-tabs",
                "account-base-url",
                "workspace-create-name",
            ] {
                assert!(
                    runtime.find(key).is_none(),
                    "unlisted control {key} on {page:?}"
                );
            }
            assert!(
                runtime.state.intents.is_empty(),
                "rendering a destination cannot submit work"
            );
        }
    }

    fn click_within(runtime: &mut Runtime<State>, key: &str, size: (f32, f32), clock: &mut f64) {
        runtime.update(|_, tx| tx.scroll_into_view(key));
        *clock += 1.0 / 60.0;
        runtime.frame(*clock);
        let (x, y) = runtime
            .find(key)
            .unwrap_or_else(|| panic!("visible control {key} at {size:?}"));
        assert!(
            (0.0..size.0).contains(&x) && (0.0..size.1).contains(&y),
            "control {key} ({x}, {y}) must fit inside viewport {size:?}"
        );
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        *clock += 1.0 / 60.0;
        runtime.frame(*clock);
    }

    #[test]
    fn compact_workstation_keeps_first_action_visible_and_focused_on_refresh() {
        use crate::accessibility::FixtureAccessibility;
        use fleetworks_contracts::connect::RegistrationReceipt;
        use fleetworks_contracts::context::Permission;
        use fleetworks_contracts::readiness::ReadinessAction;
        use fleetworks_contracts::readiness::ReadinessActionId;
        use fleetworks_contracts::readiness::ReadinessCheck;
        use fleetworks_contracts::readiness::WorkstationReadiness;

        for reduced_motion in [false, true] {
            let mut initial = crate::tests::registered_fixture();
            initial.accessibility.fixture_override = Some(FixtureAccessibility {
                reduced_motion,
                ..FixtureAccessibility::default()
            });
            initial.backend.profile = Load::Ready(crate::backend::ProfileSnapshot {
                configuration_revision: 0,
                configuration_format: 1,
                accounts: Vec::new(),
                tool_credentials: Vec::new(),
                setup_required: false,
                portable_schema_version: 4,
            });
            let mut catalog = ReadinessCheck::new(
                ReadinessCheckId::ActorCatalog,
                ReadinessState::NotReady,
                "not_seeded".into(),
                "Import an actor catalog".into(),
                "2026-11-14T22:00:00Z".into(),
            );
            catalog.fresh_for_ms = 30_000;
            catalog.actions.push(ReadinessAction::new(
                ReadinessActionId::SeedActors,
                Permission::MaintainBackend,
                true,
            ));
            let context = initial
                .registration
                .context
                .as_ref()
                .expect("registered fixture");
            let mut readiness = WorkstationReadiness::new(
                "synthetic-deployment".into(),
                "2026-11-14T22:00:00Z".into(),
                vec![catalog],
            );
            readiness.registration = Some(RegistrationReceipt::new(
                context.deployment_id.clone(),
                context.workstation_id.clone(),
                context.registration_id.clone(),
                context.workstation_ip,
                context.registration_revision,
            ));
            initial.readiness = Load::Ready(readiness);
            initial.readiness_received_at = Some(0.0);
            let mut runtime = Runtime::new(
                initial,
                app::view,
                (640.0, 480.0),
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.frame(0.0);
            runtime.frame(1.0 / 60.0);
            let key = "readiness-action-actor_catalog-SeedActors";
            let elements = runtime.elements();
            let action = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .expect("compact primary actor catalog action");
            assert!(action.rect[2] > 0.0 && action.rect[3] > 0.0);
            assert_eq!(
                action.visible, action.rect,
                "the primary action must fit before scrolling"
            );
            assert!(!runtime
                .accessibility_json()
                .to_string()
                .contains("Build actor index"));

            runtime.update(|_, tx| tx.focus(key, true));
            runtime.frame(2.0 / 60.0);
            runtime.update(|state, _| {
                let Load::Ready(readiness) = &state.readiness else {
                    panic!("expected fixture readiness");
                };
                state.complete_readiness(Ok(readiness.clone()));
            });
            runtime.frame(3.0 / 60.0);
            let after = runtime
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(key))
                .expect("anchor retained after refresh");
            assert!(after.focused);
            assert_eq!(after.scrolled, action.scrolled);
            assert_eq!(after.visible, after.rect);
            assert_eq!(after.label.as_deref(), Some("Open Actors"));
            runtime.key(KeyEvent {
                key: Key::Text(" ".into()),
                mods: Mods::default(),
            });
            let mut clock = 4.0 / 60.0;
            runtime.frame(clock);
            assert_eq!(
                runtime.state.workspace_route(),
                crate::workspace_navigation::WorkspaceRoute::Actors
            );
            assert!(runtime.find("actor-seed-wizard-dialog").is_none());
            click_within(
                &mut runtime,
                crate::seed_wizard::TRIGGER,
                (640.0, 480.0),
                &mut clock,
            );
            assert!(runtime.find("actor-seed-wizard-dialog").is_some());
        }
    }

    #[test]
    fn workstation_actor_search_row_exposes_details_and_guarded_actions() {
        use fleetworks_contracts::context::Permission;
        use fleetworks_contracts::readiness::{
            ReadinessAction, ReadinessActionId, ReadinessCheck, ReadinessCheckId, ReadinessState,
            WorkstationReadiness,
        };

        let mut initial = crate::tests::registered_fixture();
        if let Some(capabilities) = &mut initial.connection.capabilities {
            let mut search = fleetworks_contracts::capabilities::SearchCapabilities::default();
            search.actors = Some(Default::default());
            capabilities.search = Some(search);
        }
        initial.backend.profile = crate::app::Load::Ready(crate::backend::ProfileSnapshot {
            configuration_revision: 0,
            configuration_format: 1,
            accounts: vec![],
            tool_credentials: vec![],
            setup_required: false,
            portable_schema_version: 4,
        });
        let receipt = fleetworks_contracts::connect::RegistrationReceipt::new(
            "synthetic-deployment".into(),
            "synthetic-node".into(),
            "synthetic-registration".into(),
            Some("192.0.2.42".parse().expect("fixture IP")),
            1,
        );
        let mut cat = ReadinessCheck::new(
            ReadinessCheckId::ActorCatalog,
            ReadinessState::Ready,
            "ready".into(),
            "Catalog ready".into(),
            "2026-11-14T22:00:00Z".into(),
        );
        cat.fresh_for_ms = 30_000;
        let mut search = ReadinessCheck::new(
            ReadinessCheckId::ActorSearch,
            ReadinessState::NotReady,
            "not_built".into(),
            "Actor search index has not been built yet.".into(),
            "2026-11-14T22:00:00Z".into(),
        );
        search.fresh_for_ms = 30_000;
        search.actions.push(ReadinessAction::new(
            ReadinessActionId::RebuildActorIndex,
            Permission::MaintainBackend,
            true,
        ));
        let mut readiness = WorkstationReadiness::new(
            "synthetic-deployment".into(),
            "2026-11-14T22:00:00Z".into(),
            vec![cat, search],
        );
        readiness.registration = Some(receipt);
        initial.readiness = crate::app::Load::Ready(readiness);
        initial.readiness_received_at = Some(0.0);

        let mut rt = Runtime::new(
            initial,
            app::view,
            (1280.0, 800.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        let mut clock = 0.0;
        rt.frame(clock);
        // Frame 1 resolves layout sizes cleanly.
        clock += 1.0 / 60.0;
        rt.frame(clock);

        const SIZE: (f32, f32) = (1280.0, 800.0);
        const BUILD: &str = "workstation-build-actor-index";
        const DETAILS: &str = "readiness-action-actor_search";
        const SEARCH: &str = "workstation-search-actors";
        let set_search = |rt: &mut Runtime<State>, value, reason: &str| {
            rt.update(|state, _| {
                let Load::Ready(readiness) = &mut state.readiness else {
                    panic!("expected readiness");
                };
                let check = readiness
                    .checks
                    .iter_mut()
                    .find(|check| check.id == ReadinessCheckId::ActorSearch)
                    .expect("actor search check");
                check.state = value;
                check.reason_code = reason.into();
            });
        };

        assert!(rt.find("actor-search-summary-card").is_none());
        click_within(&mut rt, BUILD, SIZE, &mut clock);
        assert!(rt.state.confirm_maintenance_dialog);
        assert!(rt.find("maintenance-confirm").is_some());
        assert!(rt.find("maintenance-cancel").is_some());
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        clock += 1.0 / 60.0;
        rt.frame(clock);
        assert!(!rt.state.confirm_maintenance_dialog);
        assert!(rt.state.maintenance.confirmation.is_none());

        set_search(&mut rt, ReadinessState::Running, "index_catching_up");
        clock += 1.0 / 60.0;
        rt.frame(clock);
        assert!(rt.find(BUILD).is_none());
        click_within(&mut rt, DETAILS, SIZE, &mut clock);
        assert!(rt.find("readiness-details-actor_search").is_some());
        assert!(rt
            .accessibility_json()
            .to_string()
            .contains(crate::readiness_cards::ACTOR_INDEX_CATCH_UP));

        set_search(&mut rt, ReadinessState::Ready, "index_reader_visible");
        clock += 1.0 / 60.0;
        rt.frame(clock);
        click_within(&mut rt, SEARCH, SIZE, &mut clock);
        assert_eq!(rt.state.page, Page::Brain);
    }

    #[test]
    fn responsive_shell_and_jobs_layout_adapt_at_1364x1024_1280x800_and_640x480() {
        for size in [(1364.0, 1024.0), (1280.0, 800.0), (640.0, 480.0)] {
            let mut state = crate::tests::registered_fixture();
            state.page = Page::Jobs;
            let one_job: crate::backend::ActivityJob = serde_json::from_value(serde_json::json!({
                "id": "job-long-identifier-1234567890-abcdef-987654321",
                "app": "worker",
                "operation": "actor_reindex",
                "title": "Build actor index",
                "state": "completed",
                "phase": "completed",
                "progress_done": 100,
                "progress_total": 100,
                "error_summary": "",
                "private_details_available": true,
                "activity_actions_available": false,
                "status_only": false
            }))
            .unwrap();
            state.backend.jobs = crate::app::Load::Ready(crate::backend::ActivityJobs {
                rows: vec![one_job],
                activity_scope: fleetworks_contracts::context::ActivityScope::for_workstation(
                    state.registration.context.as_ref().unwrap(),
                ),
                relation_counts_available: false,
                activity_actions_available: false,
            });
            let mut rt = Runtime::new(
                state,
                app::view,
                size,
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            rt.on_key = app::spec().on_key;
            let mut clock = 0.0;
            rt.frame(clock);
            clock += 1.0 / 60.0;
            rt.frame(clock);

            assert!(rt.find("suite-product-rail").is_some());
            assert!(rt.find("nav-today").is_some());
            assert!(rt.find("nav-jobs").is_some());
            click_within(&mut rt, "workspace-areas", size, &mut clock);
            assert!(rt.find("nav-tools").is_some());
            rt.key(KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            });
            clock += 1.0 / 60.0;
            rt.frame(clock);
            assert!(rt.find("workspace-areas-menu").is_none());
            assert!(rt.find("inbox-toggle").is_some());
            let jobs_tree = rt.accessibility_json().to_string();
            assert!(jobs_tree.contains("1 job") && !jobs_tree.contains("1 jobs"));

            // Selecting a job on compact width shows detail pane behind selection + Back button.
            if size.0 < 760.0 {
                rt.update(|s, _| {
                    s.backend.selected_job =
                        Some("job-long-identifier-1234567890-abcdef-987654321".into())
                });
                clock += 1.0 / 60.0;
                rt.frame(clock);
                assert!(rt.find("jobs-back-to-list").is_some());
                click_within(&mut rt, "jobs-back-to-list", size, &mut clock);
                assert!(rt.state.backend.selected_job.is_none());
            }
        }
    }

    #[test]
    fn setup_backend_mode_switches_between_remote_and_local_at_640x480_1280x800_and_1440x860() {
        use fleetworks_workstation::native::BackendKind;
        for size in [(640.0, 480.0), (1280.0, 800.0), (1440.0, 860.0)] {
            let mut rt = runtime(Page::Workstation, true, size);
            let mut clock = 0.0;
            rt.frame(clock);
            assert!(
                rt.find("gateway-backend-type-card").is_some(),
                "missing backend chooser at {size:?}"
            );
            let elements = rt.elements();
            for (key, label) in [
                ("backend-mode-local", "Embedded"),
                ("backend-mode-remote", "Distributed"),
            ] {
                assert!(
                    elements.iter().any(|element| {
                        element.key.as_deref() == Some(key)
                            && element.label.as_deref() == Some(label)
                    }),
                    "missing {label} backend option at {size:?}"
                );
            }
            assert!(rt.find("gateway-origin").is_some());
            assert!(rt.find("connect").is_some());
            assert!(rt.find("local-backend-card").is_none());

            click_within(&mut rt, "backend-mode-local", size, &mut clock);
            assert_eq!(rt.state.backend_kind, BackendKind::Local);
            assert!(rt.find("gateway-origin").is_none());
            assert!(rt.find("local-backend-card").is_some());
            assert!(rt.find("local-state-dir").is_some());
            assert!(rt.find("local-binary-status").is_some());
            assert!(rt.find("connect-local").is_some());
            assert!(rt.find("switch-remote-gateway").is_some());

            // Verify keyboard focus and viewport fit for local mode controls.
            rt.update(|_, tx| tx.focus("connect-local", true));
            clock += 1.0 / 60.0;
            rt.frame(clock);
            let (cx, cy) = rt.find("connect-local").expect("connect-local coordinates");
            assert!(
                (0.0..size.0).contains(&cx) && (0.0..size.1).contains(&cy),
                "connect-local ({cx}, {cy}) outside viewport {size:?}"
            );
            assert!(rt.elements().iter().any(|element| {
                element.key.as_deref() == Some("connect-local")
                    && element.focused
                    && element.visible == element.rect
            }));

            click_within(&mut rt, "switch-remote-gateway", size, &mut clock);
            assert_eq!(rt.state.backend_kind, BackendKind::Remote);
            assert!(rt.find("gateway-origin").is_some());
            assert!(rt.find("local-backend-card").is_none());
        }
    }

    #[test]
    fn embedded_startup_companion_diagnostic_wraps_inside_its_strip() {
        use crate::local_backend::BinaryDiscoveryStatus;
        use fleetworks_workstation::native::BackendKind;

        let reason = format!(
            "Companion executable was not found at /private/{}/argos-api-host. Select a verified companion before starting the embedded backend.",
            "synthetic-path".repeat(12),
        );
        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = State::fixture();
            state.fixture_show_startup_setup(BackendKind::Local);
            state.local_backend.binary_status = BinaryDiscoveryStatus::Missing(reason.clone());
            let mut runtime = Runtime::new(
                state,
                app::view,
                size,
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.frame(0.0);
            runtime.frame(1.0 / 60.0);
            let elements = runtime.elements();
            let strip = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("local-binary-status"))
                .expect("companion diagnostic");
            let detail = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("local-binary-status-detail"))
                .expect("wrapped diagnostic detail");
            assert_eq!(strip.role, "alert");
            assert_eq!(detail.text.as_deref(), Some(reason.as_str()));
            assert!(detail.rect[3] > 20.0, "diagnostic must wrap at {size:?}");
            assert!(
                detail.rect[0] >= strip.rect[0]
                    && detail.rect[0] + detail.rect[2] <= strip.rect[0] + strip.rect[2],
                "diagnostic must fit its strip at {size:?}: {:?} inside {:?}",
                detail.rect,
                strip.rect,
            );
            let start = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("connect-local"))
                .expect("Start Embedded Backend");
            assert_eq!(start.visible, start.rect, "Start must fit at {size:?}");
            assert!(
                start.rect[1] + start.rect[3] <= strip.rect[1],
                "the diagnostic must follow Start at {size:?}"
            );
        }
    }

    #[test]
    fn connected_embedded_capability_detail_fits_its_status_strip() {
        use fleetworks_workstation::native::BackendKind;

        for size in [(640.0, 480.0), (1280.0, 800.0)] {
            let mut state = crate::tests::registered_fixture();
            state.backend_kind = BackendKind::Local;
            state.connection.origin = rune::TextEdit::new("local://embedded");
            state.setup_gateway = true;
            let mut runtime = Runtime::new(
                state,
                app::view,
                size,
                Env {
                    system_dark: true,
                    scale: 1.0,
                },
            );
            runtime.frame(0.0);
            runtime.frame(1.0 / 60.0);
            let elements = runtime.elements();
            let strip = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("local-capability-warnings"))
                .expect("optional capability warnings");
            let detail = elements
                .iter()
                .find(|el| {
                    el.key.as_deref() == Some("async-status-detail")
                        && el.text.as_deref().is_some_and(|value| {
                            value
                                .starts_with("The embedded backend is not advertising NLP support.")
                        })
                })
                .expect("capability warning detail");
            assert!(
                detail.rect[0] >= strip.rect[0]
                    && detail.rect[0] + detail.rect[2] <= strip.rect[0] + strip.rect[2]
                    && detail.rect[0] + detail.rect[2] <= size.0,
                "detail must fit the strip at {size:?}: {:?} inside {:?}",
                detail.rect,
                strip.rect,
            );
            if size.0 == 640.0 {
                assert!(detail.rect[3] > 20.0, "compact detail must wrap");
            }
        }
    }

    #[test]
    fn local_connected_setup_and_status_render_capability_warnings_and_pressure_alert() {
        use fleetworks_contracts::capabilities::Capabilities;
        use fleetworks_contracts::capabilities::CONNECT_REGISTRY_FEATURE;
        use fleetworks_workstation::native::BackendKind;

        let mut base = crate::tests::registered_fixture();
        base.backend_kind = BackendKind::Local;
        base.connection.origin = rune::TextEdit::new("local://embedded");
        base.local_backend.state_dir = Some(std::path::PathBuf::from("/private/tmp/local-state"));
        base.local_backend.pressure_paused = Some("memory_pressure".into());
        let mut caps = Capabilities::default();
        caps.deployment_id = Some("local-deployment".into());
        caps.features = vec![CONNECT_REGISTRY_FEATURE.into()];
        base.connection.capabilities = Some(caps);

        // Setup Gateway view with the embedded backend connected.
        base.setup_gateway = true;
        let mut setup_rt = Runtime::new(
            base,
            app::view,
            (1280.0, 800.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        setup_rt.frame(0.0);
        assert!(setup_rt.find("local-backend-card").is_some());
        assert!(setup_rt.find("local-capabilities-card").is_some());
        assert!(setup_rt.find("local-capability-warnings").is_some());
        assert!(setup_rt.find("local-pressure-paused-alert").is_some());
        assert!(setup_rt.find("stop-local-backend").is_some());
        let setup_tree = setup_rt.accessibility_json().to_string();
        assert!(setup_tree.contains("Optional capabilities unavailable"));
        assert!(setup_tree.contains("memory_pressure"));

        // Workstation Status view with the embedded backend connected.
        setup_rt.update(|state, _| state.setup_gateway = false);
        setup_rt.frame(1.0 / 60.0);
        assert!(setup_rt.find("workstation-local-state-dir").is_none());
        let mut clock = 1.0 / 60.0;
        click_within(
            &mut setup_rt,
            "open-workstation-settings",
            (1280.0, 800.0),
            &mut clock,
        );
        assert!(setup_rt.find("gateway-backend-card").is_some());
        assert!(setup_rt.find("workstation-local-state-dir").is_some());
        assert!(setup_rt.find("workstation-stop-local-backend").is_none());
        assert!(setup_rt.find("workstation-runtime-card").is_some());
        assert!(setup_rt.find("local-pressure-paused-alert").is_some());
        assert!(setup_rt.find("local-capability-warnings").is_some());
    }
}
